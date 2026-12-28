//! dualbooth の TUI。
//!
//! 状態遷移は [`App`]、描画は [`ui`]、端末と外部とのやりとりはこのファイルと
//! `terminal`、`worker` が受け持つ。

pub mod app;
pub mod format;
pub mod terminal;
pub mod text;
pub mod theme;
pub mod ui;
pub mod worker;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use ratatui::crossterm::event as terminal_event;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

pub use crate::app::{App, Config, DeviceId, Effect, Environment, Event, ScreenId};
use crate::terminal::Screen;
pub use crate::text::{Lang, TextId, text};
pub use crate::theme::ColorMode;
pub use crate::ui::{Areas, areas, draw};
use crate::worker::Worker;
pub use dualbooth_core::elevate::Elevator;

/// 引数や環境変数の誤り。
const EXIT_USAGE: u8 = 64;
const TICK: Duration = Duration::from_millis(100);

/// 起動から終了まで。
pub fn run() -> ExitCode {
    let lang = Lang::from_locale(["LC_ALL", "LC_MESSAGES", "LANG"].map(|n| std::env::var(n).ok()));
    let sandbox = match sandbox_dir(std::env::var_os("DUALBOOTH_SANDBOX")) {
        Ok(sandbox) => sandbox,
        Err(value) => {
            let message = text(lang, TextId::ErrSandboxDir);
            eprintln!("dualbooth: {message}: {}", value.display());
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let config = Config {
        lang,
        color: ColorMode::from_no_color(std::env::var_os("NO_COLOR").as_deref()),
        sandbox: sandbox.is_some(),
    };
    let environment = Environment {
        // 応答しないマウントで起動が止まらないよう、後から別スレッドで調べる。
        drives: vec![],
        elevators: if sandbox.is_some() {
            vec![Elevator::Sandbox]
        } else {
            Elevator::available(&std::env::var("PATH").unwrap_or_default())
        },
        systemd: sandbox.is_some() || Path::new("/run/systemd/system").is_dir(),
        untrusted_helper: worker::untrusted_helper(sandbox.is_some()),
    };
    terminal::install_panic_hook();
    match event_loop(App::new(config, environment), config, sandbox) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dualbooth: {}: {error}", text(lang, TextId::ErrTerminal));
            ExitCode::FAILURE
        }
    }
}

/// 変数が設定されていれば、値が誤っていても実機では動かさない。
fn sandbox_dir(value: Option<std::ffi::OsString>) -> Result<Option<PathBuf>, PathBuf> {
    let Some(value) = value.map(PathBuf::from) else {
        return Ok(None);
    };
    match value.canonicalize() {
        Ok(dir) if dir.is_dir() => Ok(Some(dir)),
        _ => Err(value),
    }
}

fn event_loop(mut app: App, config: Config, sandbox: Option<PathBuf>) -> std::io::Result<()> {
    let is_stopping = Arc::new(AtomicBool::new(false));
    for signal in [SIGHUP, SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&is_stopping))?;
    }
    let is_interrupted = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGINT, Arc::clone(&is_interrupted))?;
    let (sender, receiver) = channel();
    let worker = Worker::new(sender, sandbox);
    worker.find_drives();
    let mut screen = Screen::open()?;
    terminal::watch(Arc::clone(&is_stopping));
    let size = screen.terminal.size()?;
    app.update(Event::Resize(size.width, size.height));

    let mut last_tick = Instant::now();
    let mut pending = Vec::new();
    while !is_stopping.load(Ordering::Relaxed) && !is_interrupted.load(Ordering::Relaxed) {
        screen.terminal.draw(|frame| draw(&app, frame))?;

        // 貼り付けや速い入力に遅れないよう、届いているものをまとめて受け取ってから描く。
        let mut timeout = TICK.saturating_sub(last_tick.elapsed());
        while terminal_event::poll(timeout)? {
            timeout = Duration::ZERO;
            match terminal_event::read()? {
                terminal_event::Event::Key(key) => pending.push(Event::Key(key)),
                terminal_event::Event::Paste(text) => pending.push(Event::Paste(text)),
                terminal_event::Event::Resize(width, height) => {
                    pending.push(Event::Resize(width, height));
                }
                _ => {}
            }
        }
        if last_tick.elapsed() >= TICK {
            last_tick = Instant::now();
            pending.push(Event::Tick);
        }
        pending.extend(receiver.try_iter());

        for event in pending.drain(..) {
            let has_exited = matches!(event, Event::HelperExited { .. });
            for effect in app.update(event) {
                match effect {
                    Effect::Load(source) => worker.load(source),
                    Effect::QueryBluez => worker.query_bluez(),
                    Effect::ReadKeyboards => worker.read_keyboards(),
                    Effect::RunHelper { elevator, request } => {
                        screen.suspended(|| {
                            announce(config.lang, elevator);
                            let stop = || is_stopping.load(Ordering::Relaxed);
                            worker.run_helper(elevator, request, &stop);
                        })?;
                        // 認証を取り消す Ctrl+C は、このアプリにも届く。終了はしない。
                        is_interrupted.store(false, Ordering::Relaxed);
                    }
                    Effect::Connect { session, device } => worker.connect(session, device),
                    Effect::StopConnecting => worker.stop_connecting(),
                    Effect::FindDrives => worker.find_drives(),
                    Effect::Quit => {
                        worker.finish();
                        return Ok(());
                    }
                }
            }
            if has_exited {
                // 昇格手段が端末に書いたものを消す。
                screen.terminal.clear()?;
            }
        }
    }
    worker.finish();
    Ok(())
}

fn announce(lang: Lang, elevator: Elevator) {
    if let Some(name) = elevator.command_name() {
        println!("{}", format::fill(lang, TextId::AuthPrompt, &[name]));
        let _ = std::io::stdout().flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD_DIR: &str = "DUALBOOTH_TEST_CHILD_DIR";

    /// 下のテストが擬似端末の中で起動する、イベントループだけの子プロセス。
    #[test]
    fn event_loop_in_a_terminal() {
        let Some(dir) = std::env::var_os(CHILD_DIR).map(PathBuf::from) else {
            return;
        };
        std::fs::write(dir.join("pid"), std::process::id().to_string()).unwrap();
        let config = Config {
            lang: Lang::En,
            color: ColorMode::None,
            sandbox: true,
        };
        let env = Environment {
            drives: vec![],
            elevators: vec![],
            systemd: true,
            untrusted_helper: None,
        };
        event_loop(App::new(config, env), config, Some(dir)).unwrap();
    }

    /// 条件を満たすまで待つ。満たさなければ `false`。
    fn wait_until(limit: Duration, condition: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        while !condition() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// テストが途中で失敗しても、擬似端末を残さない。
    struct Terminal(std::process::Child);

    impl Drop for Terminal {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// `has_signal` が偽なら、別のセッションで動かし、端末を閉じたときの SIGHUP が
    /// 届かないようにする。
    fn closing_the_terminal_ends_the_process(has_signal: bool) {
        let dir = dualbooth_testkit::Sandbox::new();
        let exe = std::env::current_exe().unwrap();
        let quote = |s: &str| format::shell_path(s);
        let session = if has_signal { "" } else { "setsid --wait " };
        let command = format!(
            "stty cols 80 rows 24; exec {session}{} --exact --nocapture tests::event_loop_in_a_terminal",
            quote(exe.to_str().unwrap())
        );
        // 擬似端末は util-linux の script に作らせる。止めると、端末を閉じたのと同じになる。
        let terminal = std::process::Command::new("script")
            .args(["--quiet", "--command", &command, "/dev/null"])
            .env(CHILD_DIR, dir.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("util-linux の script が必要");
        let mut terminal = Terminal(terminal);
        let mut output = terminal.0.stdout.take().unwrap();
        // 読まないと出力が詰まるので、読み続けながら最初の画面が出るのを待つ。
        let (sender, drawn) = channel();
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = std::io::Read::read(&mut output, &mut buffer) {
                seen.extend_from_slice(&buffer[..count]);
                if String::from_utf8_lossy(&seen).contains("dualbooth") {
                    let _ = sender.send(());
                }
            }
        });
        drawn
            .recv_timeout(Duration::from_secs(20))
            .expect("画面が出ない");
        let pid = std::fs::read_to_string(dir.path().join("pid")).unwrap();
        let process = Path::new("/proc").join(pid);
        assert!(process.exists());

        drop(terminal);
        let has_ended = || {
            // 親が先に消えて回収を待っているだけのものは、終わったとみなす。
            std::fs::read_to_string(process.join("stat")).map_or(true, |stat| stat.contains(") Z "))
        };
        assert!(wait_until(Duration::from_secs(10), has_ended));
    }

    #[test]
    fn closing_the_terminal_ends_the_process_with_a_signal() {
        closing_the_terminal_ends_the_process(true);
    }

    #[test]
    fn closing_the_terminal_ends_the_process_without_a_signal() {
        closing_the_terminal_ends_the_process(false);
    }

    #[test]
    fn a_wrong_sandbox_never_means_the_real_machine() {
        let dir = dualbooth_testkit::Sandbox::new();
        assert_eq!(sandbox_dir(None), Ok(None));
        assert_eq!(
            sandbox_dir(Some(dir.path().into())),
            Ok(Some(dir.path().canonicalize().unwrap()))
        );
        let file = dir.path().join("time-scale");
        for bad in [Path::new(""), Path::new("/nonexistent/x"), &file] {
            assert_eq!(sandbox_dir(Some(bad.into())), Err(bad.to_owned()));
        }
    }
}
