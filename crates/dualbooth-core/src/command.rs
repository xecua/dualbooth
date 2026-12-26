//! 外部コマンドを、入出力をつながずに時間の上限を付けて実行する。

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// 標準出力の上限。
const MAX_OUTPUT: u64 = 16 * 1024 * 1024;

/// システムのコマンドを探す場所。呼び出し元の `PATH` には頼らない。
pub const SYSTEM_PATH: &str = "/usr/bin:/bin:/run/current-system/sw/bin";

/// `search_path`（`:` 区切り）の中で最初に見つかった、実行できるファイル。
pub fn find_program(name: &str, search_path: &str) -> Option<PathBuf> {
    search_path
        .split(':')
        .filter(|dir| dir.starts_with('/'))
        .map(|dir| Path::new(dir).join(name))
        .find(|path| is_executable(path))
}

pub(crate) fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// 環境変数を引き継がず、別のプロセスグループで動くコマンド。
pub fn isolated(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", SYSTEM_PATH)
        .process_group(0);
    command
}

/// 上限までに終わったコマンドの結果。
pub struct Finished {
    pub status: ExitStatus,
    /// `capture` を付けたときだけ中身がある。
    pub stdout: Vec<u8>,
}

/// 起動できないか、`timeout` までに終わらなければ `None`。終わらないものは止める。
///
/// 標準入力と標準エラーは捨てる。`capture` を付けたときだけ、標準出力を読む。
pub fn run(command: &mut Command, timeout: Duration, capture: bool) -> Option<Finished> {
    let deadline = Instant::now() + timeout;
    command.stdin(Stdio::null()).stderr(Stdio::null());
    command.stdout(if capture {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = command.spawn().ok()?;

    // 孫プロセスがパイプを持ち続けても待たされないよう、別のスレッドで読む。
    let output = child.stdout.take().map(|stdout| {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = stdout.take(MAX_OUTPUT).read_to_end(&mut bytes);
            let _ = sender.send(result.map(|_| bytes));
        });
        receiver
    });

    let mut pause = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let stdout = match output {
        None => Vec::new(),
        Some(receiver) => {
            let left = deadline.saturating_duration_since(Instant::now());
            let left = left.max(Duration::from_millis(100));
            receiver.recv_timeout(left).ok()?.ok()?
        }
    };
    Some(Finished { status, stdout })
}

/// 標準エラーの上限。
const MAX_MESSAGE: u64 = 64 * 1024;

/// [`run_until`] の終わり方。
pub enum Ended {
    Finished {
        status: ExitStatus,
        stderr: Vec<u8>,
    },
    /// 起動できない。
    NotStarted,
    TimedOut,
    /// やめる指示があった。
    Cancelled,
}

/// 標準エラーを読み、途中でもやめられる実行。終わらないものと、やめたものは止める。
///
/// 標準入力と標準出力は捨てる。
pub fn run_until(
    command: &mut Command,
    timeout: Duration,
    is_cancelled: &dyn Fn() -> bool,
) -> Ended {
    let deadline = Instant::now() + timeout;
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let Ok(mut child) = command.stderr(Stdio::piped()).spawn() else {
        return Ended::NotStarted;
    };
    let (sender, receiver) = mpsc::channel();
    if let Some(stderr) = child.stderr.take() {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.take(MAX_MESSAGE).read_to_end(&mut bytes);
            let _ = sender.send(bytes);
        });
    }
    let mut pause = Duration::from_millis(1);
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // 孫プロセスがパイプを持ち続けても、待たされないようにする。
                let stderr = receiver.recv_timeout(Duration::from_millis(500));
                return Ended::Finished {
                    status,
                    stderr: stderr.unwrap_or_default(),
                };
            }
            Ok(None) if is_cancelled() => break Ended::Cancelled,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            _ => break Ended::TimedOut,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_the_status_and_the_output() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo out; echo err >&2; exit 3"]);
        let finished = run(&mut command, Duration::from_secs(10), true).unwrap();
        assert_eq!(finished.status.code(), Some(3));
        assert_eq!(finished.stdout, b"out\n");
    }

    #[test]
    fn reads_the_error_text_and_stops_on_request() {
        let shell = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            command
        };
        let long = Duration::from_secs(20);
        let ended = run_until(&mut shell("echo out; echo err >&2; exit 3"), long, &|| {
            false
        });
        let Ended::Finished { status, stderr } = ended else {
            panic!("終わっていない");
        };
        assert_eq!((status.code(), &stderr[..]), (Some(3), &b"err\n"[..]));

        let started = Instant::now();
        let is_cancelled = || started.elapsed() > Duration::from_millis(50);
        let ended = run_until(&mut shell("sleep 30"), long, &is_cancelled);
        assert!(matches!(ended, Ended::Cancelled));
        let short = Duration::from_millis(50);
        let ended = run_until(&mut shell("sleep 30"), short, &|| false);
        assert!(matches!(ended, Ended::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(10));
        let mut missing = Command::new("/nonexistent/program");
        let ended = run_until(&mut missing, long, &|| false);
        assert!(matches!(ended, Ended::NotStarted));
    }

    #[test]
    fn gives_up_at_the_time_limit() {
        let started = Instant::now();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30"]);
        assert!(run(&mut command, Duration::from_millis(100), true).is_none());
        assert!(started.elapsed() < Duration::from_secs(10));
        let mut missing = Command::new("/nonexistent/program");
        assert!(run(&mut missing, Duration::from_secs(1), false).is_none());
    }
}
