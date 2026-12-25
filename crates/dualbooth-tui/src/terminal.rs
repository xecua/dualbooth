//! 端末の占有と明け渡し。どの終わり方でも、端末の状態を元に戻す。

use std::fs::File;
use std::io::{self, IsTerminal, Stdout, stdin, stdout};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

/// 占有中の端末。`Drop` で元に戻す。
pub struct Screen {
    pub terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl Screen {
    pub fn open() -> io::Result<Self> {
        if let Err(error) = acquire() {
            release();
            return Err(error);
        }
        Ok(Self {
            terminal: Terminal::new(CrosstermBackend::new(stdout()))?,
        })
    }

    /// `f` の間だけ端末を明け渡す。昇格手段がパスワードを尋ねられるようにするため。
    pub fn suspended<T>(&mut self, f: impl FnOnce() -> T) -> io::Result<T> {
        release();
        let settings = stty(&["-g"]);
        let value = f();
        // 昇格手段が入力の表示を止めたまま終わっても、その状態を引き継がない。
        if let Some(settings) = settings {
            stty(&[settings.trim()]);
        }
        acquire()?;
        self.terminal.clear()?;
        Ok(value)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        release();
    }
}

/// 端末の切断で終わったときの終了コード。シェルが SIGHUP で終わったものを示す値と同じ。
const EXIT_HANGUP: i32 = 129;
const WATCH_INTERVAL: Duration = Duration::from_millis(200);
/// 終了の合図から、イベントループが自分で終わるのを待つ回数。
const STOP_GRACE: u32 = 10;

/// 端末が閉じられるか、終了の合図の後もイベントループが終わらなければ、プロセスを終える。
///
/// 端末が消えると crossterm の `poll` は戻らなくなるので、イベントループの中では気付けない。
/// 補助コマンドは別のセッションで動いているので、この終了には影響されない。
pub fn watch(is_stopping: Arc<AtomicBool>) {
    // crossterm と同じ端末を見る。閉じられた端末は、開いたままでも端末と判定されなくなる。
    let tty = File::open("/dev/tty").ok();
    let is_open = move || {
        let has_stdin = stdin().is_terminal();
        has_stdin || tty.as_ref().is_some_and(IsTerminal::is_terminal)
    };
    if !is_open() {
        return;
    }
    thread::spawn(move || {
        let mut stopping = 0;
        while is_open() && stopping < STOP_GRACE {
            thread::sleep(WATCH_INTERVAL);
            stopping += u32::from(is_stopping.load(Ordering::Relaxed));
        }
        // 端末への書き込みも止まりうるので、戻し終わるのを待たない。
        thread::spawn(release);
        thread::sleep(WATCH_INTERVAL);
        std::process::exit(EXIT_HANGUP);
    });
}

/// 端末の設定を読み書きする。使えなければ何もしない。
fn stty(args: &[&str]) -> Option<String> {
    let output = Command::new("stty")
        .args(args)
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())?
}

fn acquire() -> io::Result<()> {
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen, EnableBracketedPaste)
}

/// 途中で失敗しても、戻せるものはすべて戻す。
fn release() {
    let _ = execute!(stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show);
    let _ = disable_raw_mode();
}

/// パニックのメッセージが読めるよう、表示する前に端末を戻す。
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // 別スレッドのパニックは受け取った側が処理するので、画面を乱さない。
        if std::thread::current().name() == Some("main") {
            release();
            default(info);
        }
    }));
}
