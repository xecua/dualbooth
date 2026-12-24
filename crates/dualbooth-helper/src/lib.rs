//! root で動く補助コマンドの本体。
//!
//! 標準入力の要求は信用せず、すべて検証してから使う。書き込み先と外部コマンドの場所は
//! 起動時に [`Layout`] で決め、要求からは受け取らない。

pub mod restore;
pub mod service;
pub mod store;

use std::cell::Cell;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dualbooth_core::bluez::Busctl;
use dualbooth_core::command::{SYSTEM_PATH, find_program};
use dualbooth_core::protocol::{
    self, HelperEvent, MAX_REQUEST_LEN, RejectCode, Request, ServiceResult, StageName,
};

use crate::service::{Guard, Snapshot};
use crate::store::{Prepared, Store, StoreError};

pub const EXIT_USAGE: i32 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// root。引数は受け付けない。
    System,
    /// 一般ユーザーだけが使える、一時ディレクトリに対する実行。
    Sandbox(PathBuf),
}

/// 引数と権限から動作を決める。`None` は使い方の誤り。
pub fn parse_mode(args: &[OsString], uid: u32, euid: u32) -> Option<Mode> {
    match args {
        [] if euid == 0 => Some(Mode::System),
        // 昇格した後に書き込み先を差し替えられないよう、root では受け付けない。
        [flag, dir] if flag == "--sandbox" && uid != 0 && euid != 0 => {
            Some(Mode::Sandbox(PathBuf::from(dir)))
        }
        _ => None,
    }
}

/// 実行する外部コマンドのパス。sandbox では `<dir>` の中のものだけを入れる。
#[derive(Debug, Clone)]
pub struct Tools {
    pub systemctl: Option<PathBuf>,
    pub systemd_run: Option<PathBuf>,
    pub busctl: Option<PathBuf>,
    /// `systemctl` のファイルがなければ、成功したことにする（sandbox だけ）。
    pub missing_systemctl_is_ok: bool,
}

/// 書き込み先と外部コマンドの場所。
#[derive(Debug)]
pub struct Layout {
    pub bluetooth: PathBuf,
    /// ロックとバックアップを置く場所。
    pub state: PathBuf,
    pub input_devices: PathBuf,
    pub tools: Tools,
    pub clock: Clock,
}

pub(crate) const BACKUPS: &str = "backups";
const LOCK: &str = "lock";

impl Layout {
    pub fn new(mode: &Mode) -> std::io::Result<Self> {
        match mode {
            Mode::System => Ok(Self {
                bluetooth: "/var/lib/bluetooth".into(),
                state: "/var/lib/dualbooth".into(),
                input_devices: "/proc/bus/input/devices".into(),
                tools: Tools {
                    systemctl: find_program("systemctl", SYSTEM_PATH),
                    systemd_run: find_program("systemd-run", SYSTEM_PATH),
                    busctl: find_program("busctl", SYSTEM_PATH),
                    missing_systemctl_is_ok: false,
                },
                clock: Clock::new(1.0),
            }),
            Mode::Sandbox(dir) => {
                let dir = dir.canonicalize()?;
                if !dir.is_dir() {
                    return Err(std::io::ErrorKind::NotADirectory.into());
                }
                let scale = std::fs::read_to_string(dir.join("time-scale"))
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .filter(|s: &f64| *s > 0.0 && *s <= 1.0);
                Ok(Self {
                    bluetooth: dir.join("bluetooth"),
                    input_devices: dir.join("input-devices"),
                    tools: Tools {
                        systemctl: Some(dir.join("systemctl")),
                        systemd_run: Some(dir.join("systemd-run")),
                        busctl: Some(dir.join("busctl")),
                        missing_systemctl_is_ok: true,
                    },
                    clock: Clock::new(scale.unwrap_or(1.0)),
                    state: dir,
                })
            }
        }
    }

    pub(crate) fn backups(&self) -> PathBuf {
        self.state.join(BACKUPS)
    }

    pub(crate) fn busctl(&self) -> Option<Busctl> {
        self.tools.busctl.clone().map(Busctl::new)
    }
}

/// 待ち時間を縮められる時計。縮めても、待った回数と時刻の関係は実物と同じになる。
#[derive(Debug)]
pub struct Clock {
    scale: f64,
    start: Instant,
    /// 縮めたことで、実際には待たなかった時間。
    skipped: Cell<Duration>,
}

/// 待ち時間を縮めても、外部コマンドの起動にはこれだけの余裕を残す。
const MIN_COMMAND_LIMIT: Duration = Duration::from_secs(3);

impl Clock {
    pub fn new(scale: f64) -> Self {
        Self {
            scale,
            start: Instant::now(),
            skipped: Cell::new(Duration::ZERO),
        }
    }

    pub fn now(&self) -> Duration {
        self.start.elapsed() + self.skipped.get()
    }

    pub fn sleep(&self, duration: Duration) {
        let scaled = self.scaled(duration);
        std::thread::sleep(scaled);
        let skipped = duration.saturating_sub(scaled);
        self.skipped.set(self.skipped.get() + skipped);
    }

    pub fn scaled(&self, duration: Duration) -> Duration {
        duration.mul_f64(self.scale)
    }

    /// 外部コマンドを待つ上限。
    pub fn command_limit(&self, duration: Duration) -> Duration {
        self.scaled(duration).max(MIN_COMMAND_LIMIT.min(duration))
    }
}

/// 応答の出力先。TUI が先に終わっても続けるため、書き込みの失敗は無視する。
pub struct Output<'a>(&'a mut dyn Write);

impl<'a> Output<'a> {
    pub fn new(writer: &'a mut dyn Write) -> Self {
        Self(writer)
    }

    pub fn emit(&mut self, event: &HelperEvent) {
        let _ = writeln!(self.0, "{}", event.to_json());
        let _ = self.0.flush();
    }

    fn stage(&mut self, name: StageName) {
        self.emit(&HelperEvent::Stage { name });
    }
}

/// `ready` を返してから要求を 1 つ読み、最後まで実行する。戻り値は終了コード。
pub fn run(layout: &Layout, input: &mut dyn Read, output: &mut Output<'_>) -> i32 {
    output.emit(&HelperEvent::Ready {
        version: protocol::VERSION,
    });
    match execute(layout, input, output) {
        Ok(()) => {
            output.emit(&HelperEvent::Done);
            0
        }
        Err(event) => {
            output.emit(&event);
            1
        }
    }
}

/// 何も書かずに終わるときは、理由の応答を `Err` で返す。
fn execute(
    layout: &Layout,
    input: &mut dyn Read,
    output: &mut Output<'_>,
) -> Result<(), HelperEvent> {
    let rejected = |code| HelperEvent::Rejected { code };
    let mut json = Vec::new();
    input
        .take(MAX_REQUEST_LEN as u64 + 1)
        .read_to_end(&mut json)
        .map_err(|_| rejected(RejectCode::BadJson))?;
    let request = Request::parse(&json).map_err(rejected)?;
    drop(json);

    let _lock = lock(&layout.state)?;
    match request {
        Request::Restart { .. } => {
            let snapshot = Snapshot::take(layout);
            output.stage(StageName::Stopping);
            let (guard, stopped) = Guard::stop(layout);
            if restart(guard, stopped, output) {
                settle(layout, snapshot.as_ref(), output);
            }
        }
        Request::Write {
            restart: should_restart,
            devices,
            ..
        } => {
            let store = Store::open(&layout.bluetooth)?;
            store.check(&devices)?;
            store.clean_leftovers();
            let prepared = store.prepare(&devices)?;

            // すべて登録済みなら、書くものがないので接続を切らない。
            let will_restart = should_restart && prepared.has_work();
            let snapshot = (will_restart || prepared.has_replacement())
                .then(|| Snapshot::take(layout))
                .flatten();
            if will_restart {
                output.stage(StageName::Stopping);
                let (guard, stopped) = Guard::stop(layout);
                let script = if stopped {
                    output.stage(StageName::Writing);
                    commit(layout, prepared, snapshot.as_ref(), output)
                } else {
                    for event in prepared.abandon() {
                        output.emit(&event);
                    }
                    None
                };
                let is_running = restart(guard, stopped, output);
                emit_restore(script, output);
                if is_running {
                    settle(layout, snapshot.as_ref(), output);
                }
            } else {
                output.stage(StageName::Writing);
                let script = commit(layout, prepared, snapshot.as_ref(), output);
                output.emit(&HelperEvent::Service {
                    result: ServiceResult::Skipped,
                    retry_scheduled: None,
                });
                emit_restore(script, output);
            }
        }
    }
    Ok(())
}

fn lock(state: &Path) -> Result<store::Lock, HelperEvent> {
    match store::lock(state, LOCK) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err(HelperEvent::Busy),
        Err(error) => Err(error.into()),
    }
}

/// 準備した内容を書き、結果を返す。戻り値は、置き換えがあったときの `restore.sh` のパス。
fn commit(
    layout: &Layout,
    prepared: Prepared<'_>,
    snapshot: Option<&Snapshot>,
    output: &mut Output<'_>,
) -> Option<String> {
    prepared.commit(layout, snapshot, &mut |event| output.emit(&event))
}

fn emit_restore(script: Option<String>, output: &mut Output<'_>) {
    if let Some(script) = script {
        output.emit(&HelperEvent::Restore { script });
    }
}

/// サービスを起動し、結果を返す。戻り値は、サービスが動いているか。
fn restart(guard: Guard<'_>, stopped: bool, output: &mut Output<'_>) -> bool {
    output.stage(StageName::Starting);
    let started = guard.start();
    output.emit(&HelperEvent::Service {
        result: match (started.ok, stopped) {
            (true, true) => ServiceResult::Restarted,
            (true, false) => ServiceResult::StopFailed,
            (false, _) => ServiceResult::StartFailed,
        },
        retry_scheduled: (!started.ok).then_some(started.retry_scheduled),
    });
    started.ok
}

/// 電源と接続を、止める前の状態に戻す。
fn settle(layout: &Layout, snapshot: Option<&Snapshot>, output: &mut Output<'_>) {
    let result = service::restore_power(layout, snapshot);
    output.emit(&HelperEvent::Power { result });
    if let Some(snapshot) = snapshot {
        service::reconnect(layout, snapshot, &mut |event| output.emit(&event));
    }
}

impl From<StoreError> for HelperEvent {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Unsafe => Self::Rejected {
                code: RejectCode::UnsafePath,
            },
            StoreError::Failed(code) => Self::PrepareFailed { code },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dualbooth_testkit::Sandbox;

    fn args(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn root_accepts_no_arguments() {
        assert_eq!(parse_mode(&[], 0, 0), Some(Mode::System));
        assert_eq!(parse_mode(&args(&["--sandbox", "/x"]), 0, 0), None);
        assert_eq!(parse_mode(&args(&["--help"]), 0, 0), None);
        // setuid で実効 UID だけが 0 の場合も、差し替えを認めない。
        assert_eq!(parse_mode(&args(&["--sandbox", "/x"]), 1000, 0), None);
        assert_eq!(parse_mode(&args(&["--sandbox", "/x"]), 0, 1000), None);
    }

    #[test]
    fn a_normal_user_must_name_a_sandbox() {
        let parse = |a: &[&str]| parse_mode(&args(a), 1000, 1000);
        assert_eq!(
            parse(&["--sandbox", "/x"]),
            Some(Mode::Sandbox("/x".into()))
        );
        for bad in [
            &[][..],
            &["--sandbox"],
            &["--sandbox", "/x", "/y"],
            &["--sandbox=/x"],
            &["/x"],
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_sandbox_layout_stays_inside_the_directory() {
        let dir = Sandbox::new();
        let layout = Layout::new(&Mode::Sandbox(dir.path().to_owned())).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let tools = &layout.tools;
        let paths = [&tools.systemctl, &tools.systemd_run, &tools.busctl]
            .into_iter()
            .map(|p| p.as_ref().unwrap())
            .chain([&layout.bluetooth, &layout.state, &layout.input_devices]);
        for path in paths {
            assert!(path.starts_with(&root), "{path:?}");
        }
        for bad in ["", "/nonexistent/x", "/proc/self/status"] {
            assert!(Layout::new(&Mode::Sandbox(bad.into())).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_scaled_clock_still_advances_by_the_nominal_time() {
        let clock = Clock::new(0.001);
        let before = Instant::now();
        clock.sleep(Duration::from_secs(20));
        assert!(before.elapsed() < Duration::from_secs(10));
        assert!(clock.now() >= Duration::from_secs(20));
        assert_eq!(
            clock.command_limit(Duration::from_secs(30)),
            MIN_COMMAND_LIMIT
        );
        let real = Clock::new(1.0);
        assert_eq!(
            real.command_limit(Duration::from_secs(30)),
            Duration::from_secs(30)
        );
    }
}
