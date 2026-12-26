//! bluetooth サービスの停止と起動、電源と接続の復帰。

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use dualbooth_core::bluez::{BluezState, CONNECT_TIMEOUT, QUERY_TIMEOUT};
use dualbooth_core::command;
use dualbooth_core::protocol::{HelperEvent, PowerResult, ReconnectResult};
use dualbooth_core::{BdAddr, bluetooth_keyboards};

use crate::Layout;
use crate::store::random_hex;

pub(crate) const UNIT: &str = "bluetooth.service";
pub(crate) const SERVICE_LIMIT: Duration = Duration::from_secs(30);
pub(crate) const START_ATTEMPTS: u32 = 3;
pub(crate) const START_PAUSE: Duration = Duration::from_secs(2);
const SCHEDULE_LIMIT: Duration = Duration::from_secs(5);
const CANCEL_LIMIT: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_secs(1);
const POWER_LIMIT: Duration = Duration::from_secs(20);
/// アダプターが現れてから、BlueZ 自身が電源を入れるのを待つ時間。
const POWER_GRACE: Duration = Duration::from_secs(5);
/// デバイスのほうから接続してくるのを待つ時間。
const RECONNECT_GRACE: Duration = Duration::from_secs(5);
const APPEAR_LIMIT: Duration = Duration::from_secs(10);
const RECONNECT_ROUNDS: u32 = 3;
/// 失敗した後も、下位の接続は最長で約 4 秒残る。その間の状態では、つながったと言えない。
const RECONNECT_PAUSE: Duration = Duration::from_secs(5);
const RECONNECT_LIMIT: Duration = Duration::from_secs(120);

/// 起動の予約に渡す、`systemd-run` の引数。最後に `systemctl` のパスと引数が続く。
///
/// `AccuracySec` の既定は 1 分で、そのままでは起動がさらに遅れうる。
pub(crate) fn schedule_args(unit: &str) -> [String; 5] {
    [
        "--quiet".into(),
        "--collect".into(),
        format!("--unit={unit}"),
        "--on-active=180".into(),
        "--timer-property=AccuracySec=1s".into(),
    ]
}

fn run<S: AsRef<OsStr>>(program: &Path, args: &[S], limit: Duration) -> bool {
    let mut command = command::isolated(program);
    command.args(args);
    command::run(&mut command, limit, false).is_some_and(|f| f.status.success())
}

fn systemctl(layout: &Layout, args: &[&str], limit: Duration) -> bool {
    match &layout.tools.systemctl {
        Some(program) if layout.tools.missing_systemctl_is_ok && !program.exists() => true,
        Some(program) => run(program, args, layout.clock.command_limit(limit)),
        None => false,
    }
}

/// 止めたサービスを必ず起動するためのガード。
///
/// 途中でエラーやパニックが起きても `Drop` で起動する。SIGKILL に備えて、
/// 補助コマンドから独立した起動も予約しておく。
pub struct Guard<'a> {
    layout: &'a Layout,
    /// 予約した起動のユニット名。
    scheduled: Option<String>,
    is_armed: bool,
}

pub struct Started {
    pub ok: bool,
    /// 起動に失敗し、予約した起動が残っている。
    pub retry_scheduled: bool,
}

impl<'a> Guard<'a> {
    /// 起動を予約してから止める。2 つ目の値は、止められたか。
    pub fn stop(layout: &'a Layout) -> (Self, bool) {
        let guard = Self {
            layout,
            scheduled: schedule(layout),
            is_armed: true,
        };
        let stopped = systemctl(layout, &["stop", UNIT], SERVICE_LIMIT);
        (guard, stopped)
    }

    pub fn start(mut self) -> Started {
        self.start_now()
    }

    fn start_now(&mut self) -> Started {
        self.is_armed = false;
        for attempt in 1..=START_ATTEMPTS {
            // 止めている間に D-Bus 経由で起動されていても、新しい内容を読ませる。
            if systemctl(self.layout, &["restart", UNIT], SERVICE_LIMIT) {
                self.cancel_schedule();
                return Started {
                    ok: true,
                    retry_scheduled: false,
                };
            }
            if attempt < START_ATTEMPTS {
                self.layout.clock.sleep(START_PAUSE);
            }
        }
        Started {
            ok: false,
            retry_scheduled: self.scheduled.is_some(),
        }
    }

    fn cancel_schedule(&mut self) {
        if let Some(unit) = self.scheduled.take() {
            // 取り消せなくても、動作中のサービスへの start は何もしない。
            let timer = format!("{unit}.timer");
            systemctl(self.layout, &["stop", &timer], CANCEL_LIMIT);
        }
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        if self.is_armed {
            self.start_now();
        }
    }
}

/// 予約できなければ `None`。その場合もガードは残るので、手順は続ける。
fn schedule(layout: &Layout) -> Option<String> {
    let systemd_run = layout.tools.systemd_run.as_ref()?;
    let systemctl = layout.tools.systemctl.as_ref()?;
    let unit = format!("dualbooth-guard-{}", random_hex()?);
    let mut args: Vec<&OsStr> = Vec::new();
    let options = schedule_args(&unit);
    args.extend(options.iter().map(OsStr::new));
    args.extend([systemctl.as_os_str(), "start".as_ref(), UNIT.as_ref()]);
    run(
        systemd_run,
        &args,
        layout.clock.command_limit(SCHEDULE_LIMIT),
    )
    .then_some(unit)
}

/// 止める前の、電源と接続の状態。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// 電源が入っているアダプターと、そのオブジェクトのパス。
    pub powered: Vec<(BdAddr, String)>,
    /// 接続中のデバイス（アダプター、デバイス）。キーボードが先に並ぶ。
    pub connected: Vec<(BdAddr, BdAddr)>,
}

impl Snapshot {
    /// 調べられなければ `None`。
    pub fn take(layout: &Layout) -> Option<Self> {
        let state = query(layout)?;
        let input = std::fs::read(&layout.input_devices).unwrap_or_default();
        let keyboards: Vec<BdAddr> = bluetooth_keyboards(&String::from_utf8_lossy(&input))
            .into_iter()
            .filter_map(|k| k.address)
            .collect();
        let mut connected: Vec<(BdAddr, BdAddr)> = state
            .devices
            .iter()
            .filter(|d| d.connected)
            .map(|d| (d.adapter, d.address))
            .collect();
        connected.sort_by_key(|(_, address)| !keyboards.contains(address));
        Some(Self {
            powered: state
                .adapters
                .into_iter()
                .filter(|a| a.powered)
                .map(|a| (a.address, a.path))
                .collect(),
            connected,
        })
    }
}

fn query(layout: &Layout) -> Option<BluezState> {
    let limit = layout.clock.command_limit(QUERY_TIMEOUT);
    layout.busctl()?.state(limit)
}

/// 止める前に電源が入っていたアダプターの復帰を待つ。戻らなければ電源を入れる。
pub fn restore_power(layout: &Layout, snapshot: Option<&Snapshot>) -> PowerResult {
    let Some(snapshot) = snapshot else {
        return PowerResult::Unknown;
    };
    if snapshot.powered.is_empty() {
        return PowerResult::Ok;
    }
    let clock = &layout.clock;
    let deadline = clock.now() + POWER_LIMIT;
    let mut first_seen: BTreeMap<BdAddr, Duration> = BTreeMap::new();
    let mut turned_on = false;
    loop {
        if let Some(state) = query(layout) {
            let mut all_on = true;
            for (address, _) in &snapshot.powered {
                // 再起動で番号が変わることがあるので、アドレスで探す。
                let adapter = state.adapter(*address);
                if adapter.is_some_and(|a| a.powered) {
                    continue;
                }
                all_on = false;
                if let Some(adapter) = adapter {
                    let seen = *first_seen.entry(*address).or_insert_with(|| clock.now());
                    if clock.now() >= seen + POWER_GRACE
                        && let Some(busctl) = layout.busctl()
                    {
                        let limit = clock.command_limit(QUERY_TIMEOUT);
                        turned_on |= busctl.power_on(&adapter.path, limit);
                    }
                }
            }
            if all_on {
                return if turned_on {
                    PowerResult::TurnedOn
                } else {
                    PowerResult::Ok
                };
            }
        }
        if clock.now() >= deadline {
            return PowerResult::Timeout;
        }
        clock.sleep(POLL);
    }
}

/// 止める前に接続していたデバイスのうち、自分から戻らないものに接続する。
pub fn reconnect(layout: &Layout, snapshot: &Snapshot, emit: &mut dyn FnMut(HelperEvent)) {
    let clock = &layout.clock;
    let deadline = clock.now() + RECONNECT_LIMIT;
    let mut pending = snapshot.connected.clone();
    let mut report = |address, result| emit(HelperEvent::Reconnect { address, result });

    let grace = clock.now() + RECONNECT_GRACE;
    while !pending.is_empty() {
        drop_connected(layout, &mut pending, &mut report);
        if pending.is_empty() || clock.now() >= grace {
            break;
        }
        clock.sleep(POLL);
    }

    for &(_, address) in &pending {
        report(address, ReconnectResult::Trying);
    }
    let mut seen: Vec<(BdAddr, BdAddr)> = Vec::new();
    for round in 1..=RECONNECT_ROUNDS {
        for device in pending.clone() {
            if clock.now() >= deadline {
                break;
            }
            // 2 巡目からは、待たずに今の状態だけを見る。
            let wait = if round == 1 {
                APPEAR_LIMIT
            } else {
                Duration::ZERO
            };
            let Some(state) = wait_for_device(layout, device, (clock.now() + wait).min(deadline))
            else {
                continue;
            };
            if !seen.contains(&device) {
                seen.push(device);
            }
            let (adapter, address) = device;
            let left = deadline.saturating_sub(clock.now()).min(CONNECT_TIMEOUT);
            let is_connected = state.device(adapter, address).is_some_and(|d| {
                d.connected
                    || layout
                        .busctl()
                        .is_some_and(|b| b.connect(&d.path, clock.command_limit(left)))
            });
            if is_connected {
                report(address, ReconnectResult::Connected);
                pending.retain(|&p| p != device);
            }
        }
        if pending.is_empty() || clock.now() >= deadline {
            break;
        }
        if round < RECONNECT_ROUNDS {
            clock.sleep(RECONNECT_PAUSE);
        }
    }
    if !pending.is_empty() {
        clock.sleep(RECONNECT_PAUSE);
    }
    drop_connected(layout, &mut pending, &mut report);
    for device in pending {
        let result = if seen.contains(&device) {
            ReconnectResult::Failed
        } else {
            ReconnectResult::NotFound
        };
        report(device.1, result);
    }
}

fn drop_connected(
    layout: &Layout,
    pending: &mut Vec<(BdAddr, BdAddr)>,
    report: &mut dyn FnMut(BdAddr, ReconnectResult),
) {
    if pending.is_empty() {
        return;
    }
    let Some(state) = query(layout) else { return };
    pending.retain(|&(adapter, address)| {
        let is_connected = state.device(adapter, address).is_some_and(|d| d.connected);
        if is_connected {
            report(address, ReconnectResult::Connected);
        }
        !is_connected
    });
}

/// デバイスが現れたときの状態。`until` までに現れなければ `None`。
fn wait_for_device(
    layout: &Layout,
    (adapter, address): (BdAddr, BdAddr),
    until: Duration,
) -> Option<BluezState> {
    loop {
        if let Some(state) = query(layout)
            && state.device(adapter, address).is_some()
        {
            return Some(state);
        }
        if layout.clock.now() >= until {
            return None;
        }
        layout.clock.sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;
    use dualbooth_testkit::{FakeBluez, FakeBluezDevice, Sandbox};

    const ADAPTER: &str = "0A:1B:2C:00:00:01";
    const MOUSE: &str = "0A:1B:2C:00:00:02";
    const KEYBOARD: &str = "C0:FF:EE:00:00:04";

    fn layout(sandbox: &Sandbox) -> Layout {
        Layout::new(&Mode::Sandbox(sandbox.path().to_owned())).unwrap()
    }

    fn bluez(auto_enable: bool, connect_failures: u32) -> FakeBluez {
        let device = |address: &str| FakeBluezDevice {
            adapter: ADAPTER.into(),
            address: address.into(),
            name: address.into(),
            paired: true,
            connected: true,
        };
        FakeBluez {
            adapters: vec![(ADAPTER.into(), true)],
            devices: vec![device(MOUSE), device(KEYBOARD)],
            auto_enable,
            appear_after_polls: 3,
            connect_failures,
        }
    }

    #[test]
    fn a_panic_still_restarts_the_service() {
        let sandbox = Sandbox::new();
        sandbox.script("systemctl", "exit 0");
        sandbox.script("systemd-run", "exit 0");
        let layout = layout(&sandbox);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (_guard, stopped) = Guard::stop(&layout);
            assert!(stopped);
            panic!("途中で失敗");
        }));
        assert!(result.is_err());
        let calls = sandbox.calls("systemctl");
        assert_eq!(
            calls[..2],
            [format!("stop {UNIT}"), format!("restart {UNIT}")]
        );
        assert!(calls[2].starts_with("stop dualbooth-guard-") && calls[2].ends_with(".timer"));
        let scheduled = &sandbox.calls("systemd-run")[0];
        assert!(scheduled.contains(" --on-active=180 --timer-property=AccuracySec=1s "));
        assert!(scheduled.ends_with(&format!("/systemctl start {UNIT}")));
    }

    #[test]
    fn a_failed_start_is_tried_three_times_and_keeps_the_schedule() {
        for (schedule, expected) in [
            (Some("exit 0"), true),
            (Some("exit 1"), false),
            (None, false),
        ] {
            let sandbox = Sandbox::new();
            sandbox.script("systemctl", "[ \"$1\" = stop ]");
            if let Some(body) = schedule {
                sandbox.script("systemd-run", body);
            }
            let layout = layout(&sandbox);
            let (guard, stopped) = Guard::stop(&layout);
            let started = guard.start();
            assert!(stopped && !started.ok);
            assert_eq!(started.retry_scheduled, expected);
            let restart = format!("restart {UNIT}");
            assert_eq!(
                sandbox.calls("systemctl"),
                [
                    format!("stop {UNIT}"),
                    restart.clone(),
                    restart.clone(),
                    restart
                ]
            );
        }
    }

    fn events(layout: &Layout, snapshot: &Snapshot) -> Vec<(String, ReconnectResult)> {
        let mut events = Vec::new();
        reconnect(layout, snapshot, &mut |event| {
            if let HelperEvent::Reconnect { address, result } = event {
                events.push((address.to_string(), result));
            }
        });
        events
    }

    #[test]
    fn power_and_connections_come_back_keyboard_first() {
        use ReconnectResult::{Connected, Trying};
        for (auto_enable, power) in [(true, PowerResult::Ok), (false, PowerResult::TurnedOn)] {
            let sandbox = Sandbox::new();
            sandbox.bluez(&bluez(auto_enable, 1));
            let input = format!(
                "I: Bus=0005\nU: Uniq={}\nB: KEY=fffffffffffffffe\n",
                KEYBOARD.to_lowercase()
            );
            std::fs::write(sandbox.path().join("input-devices"), input).unwrap();
            let layout = layout(&sandbox);
            let snapshot = Snapshot::take(&layout).unwrap();
            assert_eq!(snapshot.connected[0].1.to_string(), KEYBOARD);
            let (guard, _) = Guard::stop(&layout);
            assert!(guard.start().ok);
            assert_eq!(restore_power(&layout, Some(&snapshot)), power);
            assert_eq!(
                events(&layout, &snapshot),
                [
                    (KEYBOARD.to_owned(), Trying),
                    (MOUSE.to_owned(), Trying),
                    (MOUSE.to_owned(), Connected),
                    (KEYBOARD.to_owned(), Connected),
                ],
                "キーボードを先に試し、失敗したら次の巡で試し直す"
            );
        }
    }

    #[test]
    fn devices_that_do_not_return_are_reported() {
        let sandbox = Sandbox::new();
        sandbox.bluez(&bluez(true, 100));
        let layout = layout(&sandbox);
        let mut snapshot = Snapshot::take(&layout).unwrap();
        let missing: BdAddr = "0A:1B:2C:00:00:77".parse().unwrap();
        snapshot.connected = vec![snapshot.connected[0], (snapshot.powered[0].0, missing)];
        let (guard, _) = Guard::stop(&layout);
        guard.start();
        restore_power(&layout, Some(&snapshot));
        let events = events(&layout, &snapshot);
        assert_eq!(
            events[2..],
            [
                (MOUSE.to_owned(), ReconnectResult::Failed),
                (missing.to_string(), ReconnectResult::NotFound)
            ]
        );
        let connects = sandbox.calls("busctl");
        let connects = connects.iter().filter(|c| c.ends_with(" Connect"));
        assert_eq!(connects.count(), 3);
    }

    #[test]
    fn power_reports_what_it_could_not_confirm() {
        let sandbox = Sandbox::new();
        let layout = layout(&sandbox);
        assert_eq!(Snapshot::take(&layout), None);
        assert_eq!(restore_power(&layout, None), PowerResult::Unknown);
        let powered_off = Snapshot::default();
        assert_eq!(restore_power(&layout, Some(&powered_off)), PowerResult::Ok);
        let unreachable = Snapshot {
            powered: vec![(ADAPTER.parse().unwrap(), "/org/bluez/hci0".into())],
            connected: vec![],
        };
        assert_eq!(
            restore_power(&layout, Some(&unreachable)),
            PowerResult::Timeout
        );
    }
}
