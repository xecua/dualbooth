//! 補助コマンドの場所と昇格手段の検出、補助コマンドとのやりとり。

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::command::{find_program, is_executable};
use crate::protocol::{HelperEvent, Request};

pub const HELPER_NAME: &str = "dualbooth-helper";
const INSTALLED_HELPER: &str = "/usr/libexec/dualbooth/dualbooth-helper";
/// 応答 1 行の上限。
const MAX_LINE: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Elevator {
    Pkexec,
    Run0,
    Sudo,
    Doas,
    /// 昇格せずに、一時ディレクトリに対して動かす（開発とテスト用）。
    Sandbox,
}

impl Elevator {
    /// 利用者に示すコマンド名。sandbox では昇格しない。
    pub fn command_name(self) -> Option<&'static str> {
        match self {
            Self::Pkexec => Some("pkexec"),
            Self::Run0 => Some("run0"),
            Self::Sudo => Some("sudo"),
            Self::Doas => Some("doas"),
            Self::Sandbox => None,
        }
    }

    /// `search_path`（`PATH` の値）にあるものを、優先する順に返す。
    pub fn available(search_path: &str) -> Vec<Self> {
        [Self::Pkexec, Self::Run0, Self::Sudo, Self::Doas]
            .into_iter()
            .filter(|e| {
                e.command_name()
                    .is_some_and(|name| find_program(name, search_path).is_some())
            })
            .collect()
    }
}

/// 見つかった補助コマンド。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Helper {
    pub path: PathBuf,
    /// root 以外の利用者が書き換えられる場所にある。
    pub is_untrusted: bool,
}

/// `exe_dir` は、呼び出し元の実行ファイルがあるディレクトリ。
///
/// sandbox では昇格しないので、一緒にビルドしたものだけを使う。
pub fn find_helper(exe_dir: &Path, sandbox: bool) -> Option<Helper> {
    let beside = exe_dir.join(HELPER_NAME);
    let installed = (!sandbox).then(|| PathBuf::from(INSTALLED_HELPER));
    let path = installed
        .into_iter()
        .chain([beside])
        .find(|p| is_executable(p))?;
    let is_root_only = is_root_only(&path) && path.parent().is_some_and(is_root_only);
    Some(Helper {
        path,
        is_untrusted: !sandbox && !is_root_only,
    })
}

fn is_root_only(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0)
}

/// 補助コマンドを起動するコマンド。鍵は標準入力で渡すので、引数には現れない。
pub fn helper_command(
    elevator: Elevator,
    helper: &Path,
    sandbox: Option<&Path>,
    search_path: &str,
) -> Option<Command> {
    if let Some(dir) = sandbox {
        // 昇格手段の代わりの偽物があれば、それを通す。
        let elevate = dir.join("elevate");
        let mut command = if is_executable(&elevate) {
            let mut command = Command::new(elevate);
            command.arg(helper);
            command
        } else {
            Command::new(helper)
        };
        command.arg("--sandbox").arg(dir);
        return Some(command);
    }
    let program = find_program(elevator.command_name()?, search_path)?;
    let mut command = Command::new(program);
    command.arg(helper);
    Some(command)
}

/// 動作中の補助コマンド。
///
/// 標準エラーは、昇格手段が認証を求められるように端末へつないだままにする。
pub struct Session {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Session {
    pub fn spawn(mut command: Command) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take();
        let output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Self {
            child,
            input,
            output: BufReader::new(output),
        })
    }

    /// 次の応答。出力が閉じたら `None`。
    pub fn next_event(&mut self) -> Option<HelperEvent> {
        loop {
            let mut line = Vec::new();
            let read = (&mut self.output)
                .take(MAX_LINE)
                .read_until(b'\n', &mut line)
                .ok()?;
            if read == 0 {
                return None;
            }
            // 昇格手段が標準出力に書いたものなど、応答でない行は読み飛ばす。
            if let Some(event) = std::str::from_utf8(&line).ok().and_then(HelperEvent::parse) {
                return Some(event);
            }
        }
    }

    /// 要求を渡し、標準入力を閉じる。
    pub fn send(&mut self, request: &Request) -> io::Result<()> {
        match self.input.take() {
            Some(mut input) => input.write_all(&request.to_json()),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// 終了を待つ。シグナルで終わったときは、シェルと同じく 128 を足した番号を返す。
    ///
    /// 要求を渡していなければ、標準入力を閉じて知らせる。補助コマンドは何もせずに終わる。
    pub fn wait(mut self) -> Option<i32> {
        self.input = None;
        let status = self.child.wait().ok()?;
        status.code().or_else(|| status.signal().map(|s| 128 + s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ServiceResult;
    use dualbooth_testkit::Sandbox;
    use std::fs;

    #[test]
    fn elevators_are_listed_in_order_of_preference() {
        let dir = Sandbox::new();
        for name in ["doas", "sudo", "run0"] {
            dir.script(name, "exit 0");
        }
        fs::write(dir.path().join("pkexec"), "実行できない").unwrap();
        let path = format!("/nonexistent::relative:{}", dir.path().display());
        assert_eq!(
            Elevator::available(&path),
            [Elevator::Run0, Elevator::Sudo, Elevator::Doas]
        );
        assert_eq!(Elevator::available(""), []);
    }

    #[test]
    fn a_helper_beside_the_program_is_untrusted_unless_only_root_can_write() {
        let dir = Sandbox::new();
        assert_eq!(find_helper(dir.path(), true), None);
        dir.script(HELPER_NAME, "exit 0");
        let helper = find_helper(dir.path(), true).unwrap();
        assert_eq!(helper.path, dir.path().join(HELPER_NAME));
        assert!(!helper.is_untrusted, "sandbox では昇格しない");
        assert!(!is_root_only(&helper.path));
        assert!(is_root_only(Path::new("/")));
    }

    #[test]
    fn the_sandbox_never_uses_a_real_elevator() {
        let dir = Sandbox::new();
        let helper = Path::new("/x/dualbooth-helper");
        let command = |e| helper_command(e, helper, Some(dir.path()), "/usr/bin:/bin").unwrap();
        for elevator in [Elevator::Sandbox, Elevator::Sudo] {
            assert_eq!(command(elevator).get_program(), helper);
        }
        dir.script("elevate", "exec \"$@\"");
        let command = command(Elevator::Sandbox);
        assert_eq!(command.get_program(), dir.path().join("elevate"));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[0], helper);
        assert_eq!(args[1..], ["--sandbox".as_ref(), dir.path().as_os_str()]);
    }

    #[test]
    fn a_session_exchanges_one_request_for_events() {
        let dir = Sandbox::new();
        dir.script(
            "helper",
            r#"echo 'noise'
echo '{"event":"ready","version":1}'
read -r line
case "$line" in *restart*) echo '{"event":"service","result":"restarted"}' ;; esac
exit 7"#,
        );
        let mut session = Session::spawn(Command::new(dir.path().join("helper"))).unwrap();
        assert_eq!(
            session.next_event(),
            Some(HelperEvent::Ready { version: 1 })
        );
        session.send(&Request::Restart { version: 1 }).unwrap();
        assert_eq!(
            session.next_event(),
            Some(HelperEvent::Service {
                result: ServiceResult::Restarted,
                retry_scheduled: None
            })
        );
        assert_eq!(session.next_event(), None);
        assert_eq!(session.wait(), Some(7));
    }

    #[test]
    fn a_missing_helper_cannot_be_started() {
        assert!(Session::spawn(Command::new("/nonexistent/helper")).is_err());
    }
}
