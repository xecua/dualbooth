//! 端末の占有と明け渡し。どの終わり方でも、端末の状態を元に戻す。

use std::io::{self, Stdout, stdout};
use std::process::{Command, Stdio};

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
