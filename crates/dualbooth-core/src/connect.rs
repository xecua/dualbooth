//! 書き込んだデバイスへの最初の接続。
//!
//! 対応サービスの一覧がないデバイスは、BlueZ が自分から接続しないので、一度 `Connect` を呼ぶ。

use std::cell::Cell;
use std::thread;
use std::time::{Duration, Instant};

use crate::bluez::{BluezState, Busctl, CONNECT_TIMEOUT, ConnectError, QUERY_TIMEOUT};
use crate::model::BdAddr;

/// デバイス 1 台の、最初の接続の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectState {
    /// 順番待ち。
    Waiting,
    /// `Connect` を呼んでいる。
    Connecting,
    /// 済み。
    Connected,
    /// 済み。PC から始める接続がなく、以後はデバイス側から接続する。
    Ready,
    /// 応答がない（電源が入っていないなど。BLE では鍵が合わない場合も含みうる）。
    Failed,
    /// 鍵が受け付けられない。
    KeyRejected,
    /// アダプターの電源が切れている。
    PowerOff,
    /// アダプターかデバイスが BlueZ に現れない。
    NotFound,
    /// `busctl` がないか、BlueZ が応答しない。
    Unavailable,
}

impl ConnectState {
    /// 済んでいて、もう試さなくてよいか。
    pub fn is_done(self) -> bool {
        matches!(self, Self::Connected | Self::Ready)
    }
}

/// （アダプター, デバイス）
type DeviceId = (BdAddr, BdAddr);

const POLL: Duration = Duration::from_secs(1);
/// BlueZ が応答するか、アダプターとデバイスが現れるまで待つ時間。
const APPEAR_LIMIT: Duration = Duration::from_secs(10);
/// 失敗した後も、下位の接続は最長で約 4 秒残る。その間の状態では、つながったと言えない。
const SETTLE: Duration = Duration::from_secs(5);
const ROUND_PAUSE: Duration = Duration::from_secs(3);
/// これを過ぎたら、新しい巡回を始めない。
const ROUNDS_LIMIT: Duration = Duration::from_secs(120);

/// 全台が済むか、時間を過ぎるか、やめる指示があるまで戻らない。
///
/// 1 台ずつ順に試す。`report` は、始めを `Waiting` として、状態が変わるたびに呼ぶ。
/// `time_scale` は待ち時間の倍率。
pub fn connect_devices(
    busctl: Option<&Busctl>,
    devices: &[DeviceId],
    time_scale: f64,
    is_cancelled: &dyn Fn() -> bool,
    report: &mut dyn FnMut(DeviceId, ConnectState),
) {
    let mut progress = Progress {
        devices: devices
            .iter()
            .map(|&d| (d, ConnectState::Waiting))
            .collect(),
        report,
    };
    let Some(busctl) = busctl.filter(|b| b.program().exists()) else {
        progress.set_all(ConnectState::Unavailable);
        return;
    };
    let mut session = Session {
        busctl,
        waits: Waits::new(time_scale, is_cancelled),
        missing_adapters: Vec::new(),
    };
    if session.wait_for_state(|_| true).is_none() {
        if !is_cancelled() {
            progress.set_all(ConnectState::Unavailable);
        }
        return;
    }

    let begin = session.waits.now();
    let mut targets: Vec<usize> = (0..devices.len()).collect();
    loop {
        for &index in &targets {
            if is_cancelled() {
                break;
            }
            progress.set(index, ConnectState::Connecting);
            // やめたときは、順番待ちに戻す。
            let state = session.connect(devices[index]);
            progress.set(index, state.unwrap_or(ConnectState::Waiting));
        }
        targets.retain(|&i| progress.devices[i].1 == ConnectState::Failed);
        let has_time = |waits: &Waits<'_>| waits.now() < begin + ROUNDS_LIMIT;
        if targets.is_empty() || !session.waits.sleep(ROUND_PAUSE) || !has_time(&session.waits) {
            break;
        }
    }
    if is_cancelled() {
        // 結果が確定したものは、繰り返しても変わらないので残す。
        for index in 0..devices.len() {
            let state = progress.devices[index].1;
            if matches!(state, ConnectState::Connecting | ConnectState::Failed) {
                progress.set(index, ConnectState::Waiting);
            }
        }
    }
}

/// 今の状態。変わったときだけ知らせる。
struct Progress<'a> {
    devices: Vec<(DeviceId, ConnectState)>,
    report: &'a mut dyn FnMut(DeviceId, ConnectState),
}

impl Progress<'_> {
    fn set(&mut self, index: usize, state: ConnectState) {
        let (device, current) = &mut self.devices[index];
        if *current != state {
            *current = state;
            (self.report)(*device, state);
        }
    }

    fn set_all(&mut self, state: ConnectState) {
        for index in 0..self.devices.len() {
            self.set(index, state);
        }
    }
}

struct Session<'a> {
    busctl: &'a Busctl,
    waits: Waits<'a>,
    /// 待っても現れなかったアダプター。ほかのデバイスのために待ち直さない。
    missing_adapters: Vec<BdAddr>,
}

impl Session<'_> {
    fn query(&self) -> Option<BluezState> {
        self.busctl.state(self.waits.command_limit(QUERY_TIMEOUT))
    }

    /// 条件に合う状態になるまで待つ。合わないままなら、最後に応答した状態を返す。
    ///
    /// 応答がないか、やめる指示があれば `None`。
    fn wait_for_state(&self, is_expected: impl Fn(&BluezState) -> bool) -> Option<BluezState> {
        let deadline = self.waits.now() + APPEAR_LIMIT;
        loop {
            let state = self.query();
            if state.as_ref().is_some_and(&is_expected) || self.waits.now() >= deadline {
                return state;
            }
            if !self.waits.sleep(POLL) {
                return None;
            }
        }
    }

    /// 1 台に接続する。やめる指示があれば `None`。
    fn connect(&mut self, (adapter, address): DeviceId) -> Option<ConnectState> {
        let is_missing = self.missing_adapters.contains(&adapter);
        let state = self.wait_for_state(|state| match state.adapter(adapter) {
            Some(found) => !found.powered || state.device(adapter, address).is_some(),
            None => is_missing,
        });
        if (self.waits.is_cancelled)() {
            return None;
        }
        let Some(state) = state else {
            return Some(ConnectState::Unavailable);
        };
        match state.adapter(adapter) {
            None => {
                self.missing_adapters.push(adapter);
                return Some(ConnectState::NotFound);
            }
            // 利用者が切っている場合があるので、勝手に入れない。
            Some(found) if !found.powered => return Some(ConnectState::PowerOff),
            Some(_) => {}
        }
        // つながっていると見えても、前の試みの下位の接続が残っているだけかもしれない。
        // サービスまでつながっていれば Connect はすぐ成功するので、必ず呼んで確かめる。
        let Some(device) = state.device(adapter, address) else {
            return Some(ConnectState::NotFound);
        };
        let limit = self.waits.command_limit(CONNECT_TIMEOUT);
        let result = self
            .busctl
            .try_connect(&device.path, limit, self.waits.is_cancelled);
        match result {
            Ok(()) => Some(ConnectState::Connected),
            // このエラーが返る時点では下位の接続が残っているので、Connected は見ない。
            Err(ConnectError::NoMoreProfiles) => Some(ConnectState::Ready),
            Err(ConnectError::KeyMissing) => Some(ConnectState::KeyRejected),
            Err(ConnectError::Cancelled) => {
                self.undo_connect((adapter, address));
                None
            }
            Err(error) => {
                if error == ConnectError::TimedOut {
                    self.waits.skip_rest(CONNECT_TIMEOUT, limit);
                }
                if !self.waits.sleep(SETTLE) {
                    return None;
                }
                Some(if self.is_connected((adapter, address)) == Some(true) {
                    ConnectState::Connected
                } else {
                    ConnectState::Failed
                })
            }
        }
    }

    /// 調べられなければ `None`。
    fn is_connected(&self, (adapter, address): DeviceId) -> Option<bool> {
        Some(self.query()?.device(adapter, address)?.connected)
    }

    /// 途中でやめた `Connect` を、BlueZ 側でも取り消す。
    ///
    /// つながったものを切らないよう、つながっていないと分かったときだけ行う。
    fn undo_connect(&self, (adapter, address): DeviceId) {
        let state = self.query();
        let device = state.as_ref().and_then(|s| s.device(adapter, address));
        if let Some(device) = device.filter(|d| !d.connected) {
            let limit = self.waits.command_limit(QUERY_TIMEOUT);
            self.busctl.disconnect(&device.path, limit);
        }
    }
}

/// 縮められる待ち時間と、やめる指示。縮めても、待った回数と時刻の関係は実物と同じになる。
struct Waits<'a> {
    scale: f64,
    start: Instant,
    /// 縮めたことで、実際には待たなかった時間。
    skipped: Cell<Duration>,
    is_cancelled: &'a dyn Fn() -> bool,
}

/// 待ち時間を縮めても、外部コマンドの起動にはこれだけの余裕を残す。
const MIN_COMMAND_LIMIT: Duration = Duration::from_secs(3);
/// 待っている間も、やめる指示にこの間隔で応じる。
const CANCEL_INTERVAL: Duration = Duration::from_millis(50);

impl<'a> Waits<'a> {
    fn new(scale: f64, is_cancelled: &'a dyn Fn() -> bool) -> Self {
        let is_valid = scale.is_finite() && scale >= 0.0;
        Self {
            scale: if is_valid { scale } else { 1.0 },
            start: Instant::now(),
            skipped: Cell::new(Duration::ZERO),
            is_cancelled,
        }
    }

    fn now(&self) -> Duration {
        self.start.elapsed() + self.skipped.get()
    }

    /// やめる指示があれば、途中で `false` を返す。
    fn sleep(&self, duration: Duration) -> bool {
        let scaled = duration.mul_f64(self.scale);
        let end = Instant::now() + scaled;
        while !(self.is_cancelled)() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.skip_rest(duration, scaled);
                return true;
            }
            thread::sleep(left.min(CANCEL_INTERVAL));
        }
        false
    }

    /// `waited` だけ待ったことを、`nominal` だけ待ったことにする。
    fn skip_rest(&self, nominal: Duration, waited: Duration) {
        let skipped = nominal.saturating_sub(waited);
        self.skipped.set(self.skipped.get() + skipped);
    }

    fn command_limit(&self, duration: Duration) -> Duration {
        duration
            .mul_f64(self.scale)
            .max(MIN_COMMAND_LIMIT.min(duration))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dualbooth_testkit::{FakeBluez, FakeBluezDevice, Sandbox};
    use std::cell::RefCell;

    const ADAPTER: &str = "0A:1B:2C:00:00:01";
    const A: &str = "0A:1B:2C:00:00:02";
    const B: &str = "C0:FF:EE:00:00:04";

    fn id(address: &str) -> DeviceId {
        (ADAPTER.parse().unwrap(), address.parse().unwrap())
    }

    fn bluez(connect_failures: u32) -> FakeBluez {
        let device = |address: &str| FakeBluezDevice {
            adapter: ADAPTER.into(),
            address: address.into(),
            name: address.into(),
            paired: true,
            connected: false,
        };
        FakeBluez {
            adapters: vec![(ADAPTER.into(), true)],
            devices: vec![device(A), device(B)],
            auto_enable: true,
            appear_after_polls: 1,
            connect_failures,
        }
    }

    /// 状態の変化を、アドレスとともに並べる。
    fn run(sandbox: &Sandbox, devices: &[&str]) -> Vec<(String, ConnectState)> {
        run_until(sandbox, devices, &|_| false)
    }

    /// `should_stop` に、偽の busctl が受け取った引数を渡し、真になったらやめる。
    fn run_until(
        sandbox: &Sandbox,
        devices: &[&str],
        should_stop: &dyn Fn(&[String]) -> bool,
    ) -> Vec<(String, ConnectState)> {
        let busctl = Busctl::new(sandbox.path().join("busctl"));
        let devices: Vec<DeviceId> = devices.iter().map(|d| id(d)).collect();
        let states = RefCell::new(Vec::new());
        connect_devices(
            Some(&busctl),
            &devices,
            0.01,
            &|| should_stop(&sandbox.calls("busctl")),
            &mut |device, state| states.borrow_mut().push((device.1.to_string(), state)),
        );
        states.into_inner()
    }

    fn calls(sandbox: &Sandbox, method: &str) -> Vec<String> {
        let mut calls = sandbox.calls("busctl");
        calls.retain(|c| c.ends_with(&format!(" {method}")));
        calls
    }

    use ConnectState::*;

    fn expect(states: &[(&str, ConnectState)]) -> Vec<(String, ConnectState)> {
        states.iter().map(|&(d, s)| (d.to_owned(), s)).collect()
    }

    /// 状態を 1 つの応答で返す busctl。`connect` は `Connect` を受けたときの sh。
    ///
    /// `connected` は、`$n` 回目の問い合わせで返す `Connected` を決める sh の条件。
    fn scripted(connected: &str, connect: &str) -> Sandbox {
        let sandbox = Sandbox::new();
        let count = sandbox.path().join("queries");
        let count = count.display();
        sandbox.script(
            "busctl",
            &format!(
                r#"case "$*" in
*GetManagedObjects)
  n=0; [ ! -e '{count}' ] || read -r n < '{count}'
  n=$((n + 1)); echo "$n" > '{count}'
  if {connected}; then c=true; else c=false; fi
  printf '{{"type":"x","data":[{{"/org/bluez/hci0":{{"org.bluez.Adapter1":{{"Address":{{"type":"s","data":"{ADAPTER}"}},"Powered":{{"type":"b","data":true}}}}}},"/org/bluez/hci0/dev_0A_1B_2C_00_00_02":{{"org.bluez.Device1":{{"Address":{{"type":"s","data":"{A}"}},"Paired":{{"type":"b","data":true}},"Connected":{{"type":"b","data":%s}}}}}}}}]}}' "$c" ;;
*" Connect") {connect} ;;
esac"#
            ),
        );
        sandbox
    }

    #[test]
    fn devices_are_tried_in_order_and_failures_are_repeated() {
        let sandbox = Sandbox::new();
        sandbox.bluez(&bluez(1));
        assert_eq!(
            run(&sandbox, &[A, B]),
            expect(&[
                (A, Connecting),
                (A, Failed),
                (B, Connecting),
                (B, Connected),
                (A, Connecting),
                (A, Connected),
            ])
        );
        let connects = calls(&sandbox, "Connect");
        assert_eq!(
            connects[0],
            "--system --auto-start=no --timeout=25 call org.bluez \
             /org/bluez/hci0/dev_0A_1B_2C_00_00_02 org.bluez.Device1 Connect"
        );
        assert_eq!(calls(&sandbox, "Disconnect").len(), 0);
    }

    #[test]
    fn rounds_end_after_the_time_limit() {
        let sandbox = Sandbox::new();
        sandbox.bluez(&bluez(1000));
        let states = run(&sandbox, &[A]);
        assert_eq!(states.last().unwrap().1, Failed);
        // 1 回につき、失敗の後の 5 秒と巡回の間の 3 秒。
        let count = calls(&sandbox, "Connect").len();
        assert!((10..=16).contains(&count), "{count}");
    }

    #[test]
    fn the_error_text_decides_before_the_connected_flag() {
        for (message, expected) in [
            ("No more profiles to connect to", Ready),
            ("br-connection-key-missing", KeyRejected),
        ] {
            // 失敗した直後は、下位の接続が残っていて Connected に見える。
            let connect = format!("echo 'Call failed: {message}' >&2; exit 1");
            let sandbox = scripted("true", &connect);
            assert_eq!(
                run(&sandbox, &[A]),
                expect(&[(A, Connecting), (A, expected)])
            );
            assert_eq!(calls(&sandbox, "Connect").len(), 1, "済みと見せかけない");
        }
    }

    #[test]
    fn a_lingering_link_is_not_a_connection() {
        // Connect の失敗の後、5 秒たつと切れている。1 巡で止めるため、2 回目は成功させる。
        let again = "if [ -e \"$0.again\" ]; then exit 0; fi; : > \"$0.again\"; exit 1";
        let sandbox = scripted("[ \"$n\" -le 2 ]", again);
        assert_eq!(
            run(&sandbox, &[A]),
            expect(&[
                (A, Connecting),
                (A, Failed),
                (A, Connecting),
                (A, Connected)
            ])
        );
        // 切れなければ、つながっている。
        let sandbox = scripted("true", "exit 1");
        assert_eq!(
            run(&sandbox, &[A]),
            expect(&[(A, Connecting), (A, Connected)])
        );
    }

    #[test]
    fn what_bluez_does_not_show_is_reported() {
        let sandbox = Sandbox::new();
        sandbox.bluez(&bluez(0));
        assert_eq!(
            run(&sandbox, &["0A:1B:2C:00:00:77"]),
            expect(&[
                ("0A:1B:2C:00:00:77", Connecting),
                ("0A:1B:2C:00:00:77", NotFound)
            ])
        );
        let other: BdAddr = "0A:1B:2C:00:00:99".parse().unwrap();
        let busctl = Busctl::new(sandbox.path().join("busctl"));
        let mut last = Vec::new();
        connect_devices(
            Some(&busctl),
            &[(other, id(A).1), (other, id(B).1)],
            0.01,
            &|| false,
            &mut |_, state| last.push(state),
        );
        assert_eq!(last, [Connecting, NotFound, Connecting, NotFound]);

        let mut off = bluez(0);
        off.adapters[0].1 = false;
        let sandbox = Sandbox::new();
        sandbox.bluez(&off);
        assert_eq!(
            run(&sandbox, &[A]),
            expect(&[(A, Connecting), (A, PowerOff)])
        );
        assert!(!sandbox.calls("busctl").iter().any(|c| c.contains("set-")));
    }

    #[test]
    fn without_an_answer_nothing_is_available() {
        let unavailable = expect(&[(A, Unavailable), (B, Unavailable)]);
        let sandbox = Sandbox::new();
        assert_eq!(run(&sandbox, &[A, B]), unavailable, "busctl がない");
        sandbox.script("busctl", "exit 1");
        assert_eq!(run(&sandbox, &[A, B]), unavailable, "応答しない");
        assert!(calls(&sandbox, "GetManagedObjects").len() >= 5);
        let mut states = Vec::new();
        connect_devices(None, &[id(A)], 0.01, &|| false, &mut |_, s| states.push(s));
        assert_eq!(states, [Unavailable]);
    }

    fn has_connect(calls: &[String]) -> bool {
        calls.iter().any(|c| c.ends_with(" Connect"))
    }

    #[test]
    fn stopping_cancels_only_what_is_not_connected() {
        for (connected, disconnects) in [("false", 1), ("true", 0)] {
            let sandbox = scripted(connected, "sleep 20");
            let started = Instant::now();
            let states = run_until(&sandbox, &[A], &has_connect);
            assert!(started.elapsed() < Duration::from_secs(10));
            assert_eq!(states, expect(&[(A, Connecting), (A, Waiting)]));
            assert_eq!(calls(&sandbox, "Disconnect").len(), disconnects);
        }
        // 状態を調べられなければ、何もしない。
        let sandbox = scripted("[ \"$n\" -le 2 ] || exit 1", "sleep 20");
        run_until(&sandbox, &[A], &has_connect);
        assert_eq!(calls(&sandbox, "Disconnect").len(), 0);
    }

    #[test]
    fn stopping_keeps_what_is_done_and_leaves_the_rest_waiting() {
        let sandbox = Sandbox::new();
        sandbox.bluez(&bluez(0));
        let states = run_until(&sandbox, &[A, B], &|calls| {
            calls.iter().filter(|c| c.ends_with(" Connect")).count() == 1
                && calls
                    .last()
                    .is_some_and(|c| c.ends_with("GetManagedObjects"))
        });
        assert_eq!(states[..2], expect(&[(A, Connecting), (A, Connected)]));
        assert_eq!(states.last(), expect(&[(B, Waiting)]).last());
    }

    /// 結果が確定したものは、次に試すまで残す。
    #[test]
    fn stopping_keeps_results_that_would_not_be_repeated() {
        const MISSING: &str = "0A:1B:2C:00:00:77";
        let connects = |calls: &[String]| calls.iter().filter(|c| c.ends_with(" Connect")).count();

        let rejected = "echo 'Call failed: br-connection-key-missing' >&2; exit 1";
        let states = run_until(&scripted("false", rejected), &[A, MISSING], &|calls| {
            let is_asking = calls.last().is_some_and(|c| !c.ends_with(" Connect"));
            connects(calls) == 1 && is_asking
        });
        assert_eq!(
            states,
            expect(&[
                (A, Connecting),
                (A, KeyRejected),
                (MISSING, Connecting),
                (MISSING, Waiting),
            ])
        );

        let states = run_until(&scripted("false", "exit 1"), &[MISSING, A], &|calls| {
            connects(calls) == 2
        });
        assert_eq!(
            states,
            expect(&[
                (MISSING, Connecting),
                (MISSING, NotFound),
                (A, Connecting),
                (A, Failed),
                (A, Connecting),
                (A, Waiting),
            ])
        );
    }
}
