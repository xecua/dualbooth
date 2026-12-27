//! 時間のかかる処理。別のスレッドで行い、結果を [`Event`] で返す。

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use dualbooth_core::bluez::{Busctl, QUERY_TIMEOUT};
use dualbooth_core::command::{SYSTEM_PATH, find_program};
use dualbooth_core::elevate::{Elevator, Session, find_helper, helper_command};
use dualbooth_core::protocol::{self, HelperEvent, Request};
use dualbooth_core::{
    LoadError, Source, bluetooth_keyboards, connect_devices, load, mounted_windows_drives,
    query_bluez, windows_drives_in,
};

use crate::app::{DeviceId, Event};

pub struct Worker {
    events: Sender<Event>,
    loads: Sender<Source>,
    drive_searches: Sender<()>,
    connector: Connector,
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
            connector: Connector::new(events.clone(), sandbox.clone()),
            events: events.clone(),
            loads,
            drive_searches: spawn_drive_finder(events, sandbox.clone()),
            sandbox,
        }
    }

    pub fn connect(&self, session: u32, devices: Vec<DeviceId>) {
        self.connector.start(session, devices);
    }

    /// 後始末を待たずに戻る。
    pub fn stop_connecting(&self) {
        self.connector.stop();
    }

    /// アプリを終える前に、最初の接続をやめる。後始末は少しだけ待つ。
    pub fn finish(&self) {
        self.connector.stop();
        self.connector.wait_until_idle(Duration::from_secs(1));
    }

    pub fn load(&self, source: Source) {
        let _ = self.loads.send(source);
    }

    /// C ドライブの候補を調べ直す。たまっている依頼は 1 回にまとめる。
    pub fn find_drives(&self) {
        let _ = self.drive_searches.send(());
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

/// C ドライブの候補を調べるスレッド。
///
/// 応答しないマウントがあっても、画面や読み込みを止めないよう、ほかの処理と分ける。
/// sandbox では、`<dir>/mountinfo` がなくても実機のドライブを調べない。
fn spawn_drive_finder(events: Sender<Event>, sandbox: Option<PathBuf>) -> Sender<()> {
    let (searches, requests) = channel::<()>();
    thread::spawn(move || {
        while requests.recv().is_ok() {
            while requests.try_recv().is_ok() {}
            let drives = match &sandbox {
                Some(dir) => windows_drives_in(&dir.join("mountinfo")),
                None => mounted_windows_drives(),
            };
            if events.send(Event::Drives(drives)).is_err() {
                break;
            }
        }
    });
    searches
}

/// 最初の接続を行うスレッド。
///
/// BlueZ への操作が重ならないよう、1 つのスレッドで順に行う。やめた直後に始め直しても、
/// 前の後始末が終わってから始まる。
struct Connector {
    jobs: Sender<(u32, Vec<DeviceId>)>,
    /// 続けてよい `session`。0 なら、どれも続けない。
    wanted: Arc<AtomicU32>,
    /// 接続している間は、スレッドが持ち続ける。
    is_busy: Arc<Mutex<()>>,
}

impl Connector {
    /// sandbox では、偽物がなくても実機の `busctl` を使わない。
    fn new(events: Sender<Event>, sandbox: Option<PathBuf>) -> Self {
        let (jobs, requests) = channel::<(u32, Vec<DeviceId>)>();
        let wanted = Arc::new(AtomicU32::new(0));
        let is_busy = Arc::new(Mutex::new(()));
        let (current, busy) = (Arc::clone(&wanted), Arc::clone(&is_busy));
        thread::spawn(move || {
            for (session, devices) in requests {
                let _guard = busy.lock();
                let is_cancelled = || current.load(Ordering::Relaxed) != session;
                let (busctl, time_scale) = connection_tools(sandbox.as_deref());
                let mut report = |device, state| {
                    let _ = events.send(Event::Connect {
                        session,
                        device,
                        state,
                    });
                };
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    connect_devices(
                        busctl.as_ref(),
                        &devices,
                        time_scale,
                        &is_cancelled,
                        &mut report,
                    );
                }));
                let _ = events.send(Event::ConnectFinished { session });
            }
        });
        Self {
            jobs,
            wanted,
            is_busy,
        }
    }

    fn start(&self, session: u32, devices: Vec<DeviceId>) {
        self.wanted.store(session, Ordering::Relaxed);
        let _ = self.jobs.send((session, devices));
    }

    fn stop(&self) {
        self.wanted.store(0, Ordering::Relaxed);
    }

    fn wait_until_idle(&self, limit: Duration) {
        const INTERVAL: Duration = Duration::from_millis(20);
        let mut waited = Duration::ZERO;
        while self.is_busy.try_lock().is_err() && waited < limit {
            thread::sleep(INTERVAL);
            waited += INTERVAL;
        }
    }
}

/// 最初の接続に使う `busctl` と、待ち時間の倍率。
fn connection_tools(sandbox: Option<&Path>) -> (Option<Busctl>, f64) {
    let Some(dir) = sandbox else {
        return (find_program("busctl", SYSTEM_PATH).map(Busctl::new), 1.0);
    };
    let scale = std::fs::read_to_string(dir.join("time-scale"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|s: &f64| *s > 0.0 && *s <= 1.0);
    (Some(Busctl::new(dir.join("busctl"))), scale.unwrap_or(1.0))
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
    use dualbooth_core::ConnectState;
    use dualbooth_testkit::{
        FakeBluez, FakeBluezDevice, FakeRegistry, HiveFiles, Sandbox, windows_drive,
    };

    const ADAPTER: &str = "0A:1B:2C:00:00:01";
    const DEVICE: &str = "0A:1B:2C:00:00:02";

    fn device() -> DeviceId {
        (ADAPTER.parse().unwrap(), DEVICE.parse().unwrap())
    }

    /// `ConnectFinished` までの応答。
    fn events_until_finished(events: &Receiver<Event>) -> Vec<(u32, Option<ConnectState>)> {
        let mut seen = Vec::new();
        loop {
            match events.recv_timeout(Duration::from_secs(20)).unwrap() {
                Event::Connect { session, state, .. } => seen.push((session, Some(state))),
                Event::ConnectFinished { session } => {
                    seen.push((session, None));
                    return seen;
                }
                event => panic!("{event:?}"),
            }
        }
    }

    #[test]
    fn the_sandbox_uses_only_its_own_busctl() {
        let sandbox = Sandbox::new();
        let (busctl, scale) = connection_tools(Some(sandbox.path()));
        let expected = sandbox.path().join("busctl");
        assert_eq!(busctl.unwrap().program(), expected, "偽物がなくても同じ");
        assert!((scale - 0.01).abs() < f64::EPSILON);

        // 偽物がなければ、実機のものを探さずにあきらめる。
        let (sender, events) = channel();
        let connector = Connector::new(sender, Some(sandbox.path().to_owned()));
        connector.start(1, vec![device()]);
        assert_eq!(
            events_until_finished(&events),
            [(1, Some(ConnectState::Unavailable)), (1, None)]
        );
    }

    #[test]
    fn a_new_session_starts_after_the_previous_cleanup() {
        let sandbox = Sandbox::new();
        sandbox.bluez(&FakeBluez {
            adapters: vec![(ADAPTER.into(), true)],
            devices: vec![FakeBluezDevice {
                adapter: ADAPTER.into(),
                address: DEVICE.into(),
                paired: true,
                ..FakeBluezDevice::default()
            }],
            appear_after_polls: 1,
            ..FakeBluez::default()
        });
        // 1 回目の Connect だけが、応答しない。
        let fake = sandbox.path().join("busctl");
        std::fs::rename(&fake, sandbox.path().join("answer")).unwrap();
        let dir = sandbox.path().display();
        sandbox.script(
            "busctl",
            &format!(
                "case \"$*\" in *' Connect') if [ ! -e {dir}/hung ]; then : > {dir}/hung; \
                 exec sleep 20; fi ;; esac\nexec {dir}/answer \"$@\""
            ),
        );
        let (sender, events) = channel();
        let connector = Connector::new(sender, Some(sandbox.path().to_owned()));
        connector.start(1, vec![device()]);
        while !sandbox.path().join("hung").exists() {
            thread::sleep(Duration::from_millis(5));
        }
        connector.stop();
        connector.start(2, vec![device()]);
        let first = events_until_finished(&events);
        assert_eq!(first.last(), Some(&(1, None)));
        assert_eq!(first[first.len() - 2], (1, Some(ConnectState::Waiting)));
        assert_eq!(
            events_until_finished(&events),
            [
                (2, Some(ConnectState::Connecting)),
                (2, Some(ConnectState::Connected)),
                (2, None)
            ]
        );
        let calls = sandbox.calls("busctl");
        // answer も同じ記録に書くので、続いた分は 1 つに数える。
        let mut methods: Vec<&str> = calls
            .iter()
            .filter_map(|c| c.split(' ').next_back())
            .filter(|m| *m != "GetManagedObjects")
            .collect();
        methods.dedup();
        assert_eq!(methods, ["Connect", "Disconnect", "Connect"]);
        connector.wait_until_idle(Duration::from_secs(5));
        assert!(connector.is_busy.try_lock().is_ok());
    }

    /// SYSTEM ハイブのあるドライブを `name` に作り、その mountinfo の行を返す。
    fn mounted_drive(sandbox: &Sandbox, name: &str) -> (PathBuf, String) {
        let path = sandbox.path().join(name);
        let files = HiveFiles {
            primary: FakeRegistry::typical().hive(),
            log1: None,
            log2: None,
        };
        windows_drive(&path, &files, false, None);
        let line = format!("40 29 8:3 / {} ro - ntfs3 /dev/x ro\n", path.display());
        (path, line)
    }

    fn next_drives(events: &Receiver<Event>) -> Vec<PathBuf> {
        match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::Drives(drives) => drives,
            event => panic!("{event:?}"),
        }
    }

    #[test]
    fn the_sandbox_finds_only_its_own_drives() {
        let sandbox = Sandbox::new();
        let (sender, events) = channel();
        let worker = Worker::new(sender, Some(sandbox.path().to_owned()));
        worker.find_drives();
        assert_eq!(next_drives(&events), [] as [PathBuf; 0], "mountinfo がない");
        let mountinfo = sandbox.path().join("mountinfo");
        let (a, line_a) = mounted_drive(&sandbox, "a");
        let (b, line_b) = mounted_drive(&sandbox, "b");
        for (content, expected) in [
            (line_a.clone() + &line_b, vec![a, b.clone()]),
            (line_b, vec![b]),
            (String::new(), vec![]),
        ] {
            std::fs::write(&mountinfo, content).unwrap();
            worker.find_drives();
            assert_eq!(next_drives(&events), expected);
        }
    }

    /// 応答しないマウントを、開いたまま内容が届かない名前付きパイプで再現する。
    #[test]
    fn a_hung_drive_does_not_stop_reading_and_requests_are_merged() {
        let sandbox = Sandbox::new();
        let mountinfo = sandbox.path().join("mountinfo");
        let made = std::process::Command::new("mkfifo")
            .arg(&mountinfo)
            .status();
        assert!(made.unwrap().success());
        let (a, line_a) = mounted_drive(&sandbox, "a");
        let (b, line_b) = mounted_drive(&sandbox, "b");
        let (sender, events) = channel();
        let worker = Worker::new(sender, Some(sandbox.path().to_owned()));
        worker.find_drives();
        // 読み手が開くまで待つ。
        let mut pipe = std::fs::OpenOptions::new()
            .write(true)
            .open(&mountinfo)
            .unwrap();
        for _ in 0..3 {
            worker.find_drives();
        }
        worker.load(Source::WindowsDrive(a.clone()));
        let event = events.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(matches!(event, Event::Loaded(Ok(_))), "{event:?}");

        let next = sandbox.path().join("next");
        std::fs::write(&next, line_b).unwrap();
        std::fs::rename(&next, &mountinfo).unwrap();
        io::Write::write_all(&mut pipe, line_a.as_bytes()).unwrap();
        drop(pipe);
        assert_eq!(next_drives(&events), [a]);
        assert_eq!(next_drives(&events), [b], "待っていた分は 1 回にまとめる");
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
    }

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
