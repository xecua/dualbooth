//! 時間のかかる処理。別のスレッドで行い、結果を [`Event`] で返す。

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use dualbooth_core::bluez::{Busctl, QUERY_TIMEOUT};
use dualbooth_core::elevate::{Elevator, Session, find_helper, helper_command};
use dualbooth_core::protocol::{self, HelperEvent, Request};
use dualbooth_core::{LoadError, Source, bluetooth_keyboards, load, query_bluez};

use crate::app::Event;

pub struct Worker {
    events: Sender<Event>,
    loads: Sender<Source>,
    sandbox: Option<PathBuf>,
}

impl Worker {
    /// `sandbox` があれば、実機の BlueZ や入力機器を調べない。
    pub fn new(events: Sender<Event>, sandbox: Option<PathBuf>) -> Self {
        // 結果が頼んだ順に返るよう、読み込みは 1 つのスレッドで順に行う。
        let (loads, requests) = channel::<Source>();
        let loaded = events.clone();
        thread::spawn(move || {
            for source in requests {
                let source = expand_home(source, std::env::var_os("HOME").map(PathBuf::from));
                let result = catch_unwind(AssertUnwindSafe(|| load(&source)));
                let event = Event::Loaded(result.unwrap_or(Err(LoadError::Corrupt)));
                if loaded.send(event).is_err() {
                    break;
                }
            }
        });
        Self {
            events,
            loads,
            sandbox,
        }
    }

    pub fn load(&self, source: Source) {
        let _ = self.loads.send(source);
    }

    pub fn query_bluez(&self) {
        let events = self.events.clone();
        let sandbox = self.sandbox.clone();
        thread::spawn(move || {
            let state = match sandbox {
                Some(dir) => Busctl::new(dir.join("busctl")).state(QUERY_TIMEOUT),
                None => query_bluez(),
            };
            let _ = events.send(Event::Bluez(state));
        });
    }

    pub fn read_keyboards(&self) {
        let path = match &self.sandbox {
            Some(dir) => dir.join("input-devices"),
            None => PathBuf::from("/proc/bus/input/devices"),
        };
        let content = std::fs::read(path).unwrap_or_default();
        let keyboards = bluetooth_keyboards(&String::from_utf8_lossy(&content));
        let _ = self.events.send(Event::Keyboards(keyboards));
    }

    /// 補助コマンドを起動し、最初の応答（認証の結果）まで待つ。
    ///
    /// 端末を明け渡している間に呼ぶ。続きの応答は、別のスレッドから送る。
    /// `is_stopping` が真を返したら、待つのをやめる。
    pub fn run_helper(&self, elevator: Elevator, request: Request, is_stopping: &dyn Fn() -> bool) {
        let session = self.spawn_helper(elevator);
        let Ok(session) = session else {
            let _ = self.events.send(Event::HelperExited {
                code: None,
                ready_seen: false,
                done_seen: false,
            });
            return;
        };
        let events = self.events.clone();
        let (first, has_answered) = channel();
        thread::spawn(move || relay(session, &request, &events, &first));
        wait_for(&has_answered, is_stopping);
    }

    fn spawn_helper(&self, elevator: Elevator) -> io::Result<Session> {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let exe = std::env::current_exe()?;
        let dir = exe.parent().ok_or_else(missing)?;
        let helper = find_helper(dir, self.sandbox.is_some()).ok_or_else(missing)?;
        let command = helper_command(
            elevator,
            &helper.path,
            self.sandbox.as_deref(),
            &std::env::var("PATH").unwrap_or_default(),
        );
        Session::spawn(command.ok_or_else(missing)?)
    }
}

/// 応答を画面へ渡す。最初の応答か終了で `first` に知らせる。
fn relay(mut session: Session, request: &Request, events: &Sender<Event>, first: &Sender<()>) {
    let mut ready_seen = false;
    let mut done_seen = false;
    while let Some(event) = session.next_event() {
        match event {
            HelperEvent::Ready { version } => {
                ready_seen = true;
                // 版が違えば鍵を渡さない。画面側も同じ条件でエラーにする。
                if version != protocol::VERSION || session.send(request).is_err() {
                    let _ = events.send(Event::Helper(event));
                    break;
                }
            }
            HelperEvent::Done => done_seen = true,
            _ => {}
        }
        // TUI が終わっていても、補助コマンドの出力は最後まで読む。
        let _ = events.send(Event::Helper(event));
        let _ = first.send(());
    }
    let code = session.wait();
    let _ = events.send(Event::HelperExited {
        // 起動はできているので、「起動できなかった」と区別できる値にする。
        code: Some(code.unwrap_or(1)),
        ready_seen,
        done_seen,
    });
    let _ = first.send(());
}

fn wait_for(answer: &Receiver<()>, is_stopping: &dyn Fn() -> bool) {
    while !is_stopping() {
        match answer.recv_timeout(Duration::from_millis(100)) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// `~/` で始まる場所を、ホームディレクトリからの場所として扱う。
fn expand_home(source: Source, home: Option<PathBuf>) -> Source {
    let expand = |path: PathBuf| match (&home, path.strip_prefix("~")) {
        (Some(home), Ok(rest)) => home.join(rest),
        _ => path,
    };
    match source {
        Source::WindowsDrive(path) => Source::WindowsDrive(expand(path)),
        Source::SystemHive(path) => Source::SystemHive(expand(path)),
        Source::RegFile(path) => Source::RegFile(expand(path)),
    }
}

/// 昇格して実行する補助コマンドが、root 以外に書き換えられる場所にあれば、そのパス。
pub fn untrusted_helper(is_sandbox: bool) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let helper = find_helper(exe.parent().unwrap_or(Path::new("/")), is_sandbox)?;
    helper.is_untrusted.then_some(helper.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_leading_tilde_is_expanded() {
        let expand = |path: &str| {
            expand_home(Source::RegFile(path.into()), Some("/home/me".into()))
                .path()
                .to_owned()
        };
        assert_eq!(expand("~/a b.reg"), Path::new("/home/me/a b.reg"));
        assert_eq!(expand("/x/~/a.reg"), Path::new("/x/~/a.reg"));
        assert_eq!(expand("~user/a.reg"), Path::new("~user/a.reg"));
        let kept = expand_home(Source::RegFile("~/a".into()), None);
        assert_eq!(kept.path(), Path::new("~/a"));
    }
}
