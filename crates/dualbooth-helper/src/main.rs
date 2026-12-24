//! root で動く補助コマンド。引数は受け付けず、標準入力から要求を 1 つ読む。

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use dualbooth_helper::{EXIT_USAGE, Layout, Output, parse_mode, run};
use rustix::fs::{Mode as FileMode, OFlags};
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};

fn main() -> ExitCode {
    clear_environment();
    rustix::process::umask(FileMode::from_raw_mode(0o077));

    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let uid = rustix::process::getuid().as_raw();
    let euid = rustix::process::geteuid().as_raw();
    let layout = parse_mode(&args, uid, euid).and_then(|mode| Layout::new(&mode).ok());
    let Some(layout) = layout else {
        eprintln!(
            "dualbooth-helper: dualbooth から起動してください / this program is started by dualbooth"
        );
        return exit_code(EXIT_USAGE);
    };

    // 端末を閉じられても、サービスの起動まで進める。
    // 既にプロセスグループの先頭なら setsid は失敗するが、差し支えない。
    let _ = rustix::process::setsid();
    for signal in [SIGHUP, SIGINT, SIGTERM, SIGQUIT, SIGTSTP] {
        // 無視ではなく受け取るだけにする。無視の設定は子プロセスに引き継がれるため。
        let _ = signal_hook::flag::register(signal, Arc::new(AtomicBool::new(false)));
    }
    // 認証が済んだら、TUI の画面を乱さないよう標準エラーを捨てる。
    if let Ok(null) = rustix::fs::open("/dev/null", OFlags::WRONLY, FileMode::empty()) {
        let _ = rustix::stdio::dup2_stderr(null);
    }

    let mut stdout = std::io::stdout();
    let code = run(
        &layout,
        &mut std::io::stdin().lock(),
        &mut Output::new(&mut stdout),
    );
    exit_code(code)
}

fn exit_code(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// 呼び出し元の環境変数に影響されないよう、すべて消す。
#[allow(unsafe_code)]
fn clear_environment() {
    let names: Vec<_> = std::env::vars_os().map(|(name, _)| name).collect();
    for name in names {
        // SAFETY: main の最初に呼ぶので、ほかのスレッドはまだない。
        unsafe { std::env::remove_var(name) };
    }
}
