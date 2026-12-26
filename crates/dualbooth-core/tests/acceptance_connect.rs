//! AC-17: 最初の接続の手順（QA 所有）。期待値は設計書 §3.11、§5.2 による。
//!
//! 一時ディレクトリに置いた偽の `busctl` だけを使い、実機の BlueZ には触れない。待ち時間は倍率で縮める。

mod acceptance_support;

use std::fs;
use std::time::{Duration, Instant};

use acceptance_support::BdAddr;
use dualbooth_core::bluez::Busctl;
use dualbooth_core::connect::{ConnectState, connect_devices};
use dualbooth_testkit::Sandbox;

const ADAPTER: &str = "0A:1B:2C:00:00:01";
/// 目印 `off-adapter` を置くと、電源の切れた状態で現れる 2 つ目のアダプター。
const OFF_ADAPTER: &str = "0A:1B:2C:00:00:02";
const A: &str = "0A:1B:2C:00:10:01";
const B: &str = "0A:1B:2C:00:10:02";
const C: &str = "C0:FF:EE:00:00:04";

const FAST: f64 = 0.01;
/// 下位の接続が残る時間と、待つ時間の前後を確かめるときの倍率。
const SLOW: f64 = 0.1;
/// 止まらない実装でも、テストは終わらせる。
const GUARD: Duration = Duration::from_secs(40);

// ---- 偽の busctl ----

const SUCCEEDS: &str = "echo forever >\"$S/$D.up\"; exit 0";
const NO_PROFILE: &str = "Call failed: No more profiles to connect to";
const KEY_MISSING: &str = "Call failed: br-connection-key-missing";
const HOST_DOWN: &str = "Call failed: Host is down";

fn fails(message: &str) -> String {
    format!("echo '{message}' >&2; exit 1")
}

/// エラーを返した後も、`Connected` が 4 秒（`SLOW` で縮めた長さ）だけ true のまま残る。
fn fails_with_lingering_link(message: &str) -> String {
    format!(
        "echo $(($(now) + 400000000)) >\"$S/$D.up\"; {}",
        fails(message)
    )
}

/// `count` 回失敗してから、`then` の動きをする。
fn fails_first(count: usize, message: &str, then: &str) -> String {
    format!(
        "echo x >>\"$S/$D.tries\"; if [ \"$(wc -l <\"$S/$D.tries\")\" -le {count} ]; then {}; fi; {then}",
        fails(message)
    )
}

fn fails_then_succeeds(count: usize, message: &str) -> String {
    fails_first(count, message, SUCCEEDS)
}

struct Fake(Sandbox);

impl Fake {
    /// `devices` はアドレスと、`Connect` が呼ばれたときの動き（sh）。
    fn new(devices: &[(&str, &str)]) -> Self {
        let sandbox = Sandbox::new();
        let state = sandbox.path().join("fake");
        fs::create_dir(&state).unwrap();
        let mut objects = String::new();
        let mut connects = String::new();
        for (address, connect) in devices {
            let name = object(address);
            objects += &OBJECT
                .replace("@NAME@", &name)
                .replace("@ADDRESS@", address);
            connects += &format!(
                "*\"/{name} org.bluez.Device1 Connect\") D={name}; echo \"start $D\" >>\"$S/log\"; \
                 trap 'echo \"end $D\" >>\"$S/log\"' EXIT\n{connect}\n;;\n"
            );
        }
        let script = SCRIPT
            .replace("@STATE@", &state.display().to_string())
            .replace("@ADAPTER@", ADAPTER)
            .replace("@OFF_ADAPTER@", OFF_ADAPTER)
            .replace("@OBJECTS@", &objects)
            .replace("@CONNECTS@", &connects);
        sandbox.script("busctl", &script);
        Self(sandbox)
    }

    /// 偽物の動きを変える目印。
    fn mark(&self, name: &str, content: &str) {
        fs::write(self.0.path().join("fake").join(name), content).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.path().join("fake").join(name)).unwrap_or_default()
    }

    fn is_connected_from_the_start(&self, address: &str) {
        self.mark(&format!("{}.up", object(address)), "forever\n");
    }

    /// 待っても現れないようにする。
    fn never_shows(&self, address: &str) {
        self.mark(&format!("{}.hidden", object(address)), "1000000");
    }

    fn calls(&self, method: &str) -> Vec<String> {
        let mut calls = self.0.calls("busctl");
        calls.retain(|call| call.trim_end().ends_with(&format!(" {method}")));
        calls
    }

    /// `Connect` を呼んだ順のアドレス。
    fn connected_order(&self) -> Vec<String> {
        self.calls("Connect")
            .iter()
            .map(|call| {
                let (_, rest) = call.split_once("/dev_").expect("デバイスのパス");
                rest[..17].replace('_', ":")
            })
            .collect()
    }

    fn run(&self, devices: &[&str], scale: f64) -> Log {
        self.run_until(devices, scale, &|| false)
    }

    fn run_until(&self, devices: &[&str], scale: f64, stop: &dyn Fn() -> bool) -> Log {
        run_with(Some(&self.busctl()), devices, scale, stop)
    }

    fn busctl(&self) -> Busctl {
        Busctl::new(self.0.path().join("busctl"))
    }
}

fn object(address: &str) -> String {
    format!("dev_{}", address.replace(':', "_"))
}

const OBJECT: &str = r#"
if [ ! -e "$S/@NAME@.hidden" ] || [ "$(wc -l <"$S/polls")" -ge "$(cat "$S/@NAME@.hidden")" ]; then
  if linked @NAME@; then v=true; else v=false; fi
  printf ',"/org/bluez/hci0/@NAME@":{"org.bluez.Device1":{"Address":{"type":"s","data":"@ADDRESS@"},"Alias":{"type":"s","data":"Example"},"Paired":{"type":"b","data":true},"Connected":{"type":"b","data":%s}}}' "$v"
fi
"#;

const SCRIPT: &str = r#"
PATH=/usr/bin:/bin
S='@STATE@'
now() { date +%s%N; }
linked() {
  [ -e "$S/$1.up" ] || return 1
  read -r t <"$S/$1.up"
  [ "$t" = forever ] || [ "$(now)" -lt "$t" ]
}
adapter() {
  printf ',"/org/bluez/%s":{"org.bluez.Adapter1":{"Address":{"type":"s","data":"%s"},"Powered":{"type":"b","data":%s}}}' "$1" "$2" "$3"
}
case "$*" in
*GetManagedObjects)
  echo x >>"$S/polls"
  if [ -e "$S/dead" ] && [ "$(wc -l <"$S/polls")" -le "$(cat "$S/dead")" ]; then
    echo 'Call failed: The name is not activatable' >&2
    exit 1
  fi
  printf '{"type":"a{oa{sa{sv}}}","data":[{"/org/bluez":{}'
  if [ ! -e "$S/no-adapter" ]; then
    if [ -e "$S/power-off" ]; then p=false; else p=true; fi
    adapter hci0 '@ADAPTER@' "$p"
@OBJECTS@
  fi
  if [ -e "$S/off-adapter" ]; then adapter hci1 '@OFF_ADAPTER@' false; fi
  printf '}]}\n'
  ;;
@CONNECTS@
*" org.bluez.Device1 Disconnect") exit 0 ;;
*) echo 'unexpected call' >&2; exit 1 ;;
esac
"#;

// ---- 実行と記録 ----

fn name(state: &ConnectState) -> &'static str {
    match state {
        ConnectState::Waiting => "Waiting",
        ConnectState::Connecting => "Connecting",
        ConnectState::Connected => "Connected",
        ConnectState::Ready => "Ready",
        ConnectState::Failed => "Failed",
        ConnectState::KeyRejected => "KeyRejected",
        ConnectState::PowerOff => "PowerOff",
        ConnectState::NotFound => "NotFound",
        ConnectState::Unavailable => "Unavailable",
    }
}

struct Log(Vec<(String, &'static str)>);

impl Log {
    fn of(&self, device: &str) -> Vec<&'static str> {
        self.0
            .iter()
            .filter(|(address, _)| address == device)
            .map(|(_, state)| *state)
            .collect()
    }

    #[track_caller]
    fn last(&self, device: &str) -> &'static str {
        self.of(device).last().copied().unwrap_or("（知らせなし）")
    }
}

fn address(text: &str) -> BdAddr {
    match text.parse() {
        Ok(address) => address,
        Err(_) => panic!("アドレスでない: {text}"),
    }
}

#[track_caller]
fn run_with(busctl: Option<&Busctl>, devices: &[&str], scale: f64, stop: &dyn Fn() -> bool) -> Log {
    let devices: Vec<_> = devices.iter().map(|device| (ADAPTER, *device)).collect();
    run_ids(busctl, &devices, scale, stop)
}

/// `devices` は（アダプター、デバイス）。
#[track_caller]
fn run_ids(
    busctl: Option<&Busctl>,
    devices: &[(&str, &str)],
    scale: f64,
    stop: &dyn Fn() -> bool,
) -> Log {
    let ids: Vec<_> = devices
        .iter()
        .map(|(adapter, device)| (address(adapter), address(device)))
        .collect();
    let mut log = Vec::new();
    let start = Instant::now();
    connect_devices(
        busctl,
        &ids,
        scale,
        &|| stop() || start.elapsed() > GUARD,
        &mut |(adapter, device), state| {
            let id = (adapter.to_string(), device.to_string());
            assert!(
                devices.contains(&(id.0.as_str(), id.1.as_str())),
                "渡していないデバイス: {id:?}"
            );
            log.push((id.1, name(&state)));
        },
    );
    assert!(start.elapsed() < GUARD, "終わらない: {log:?}");
    Log(log)
}

// ---- 1 台ずつの結果 ----

// T-1701
#[test]
fn a_device_that_answers_is_connected() {
    let fake = Fake::new(&[(A, SUCCEEDS)]);
    let log = fake.run(&[A], FAST);
    let states = log.of(A);
    assert_eq!(states.last(), Some(&"Connected"));
    assert!(states.contains(&"Connecting"), "{states:?}");
    assert_eq!(
        fake.calls("Connect"),
        [format!(
            "--system --auto-start=no --timeout=25 call org.bluez /org/bluez/hci0/{} \
             org.bluez.Device1 Connect",
            object(A)
        )]
    );
    assert!(fake.calls("Disconnect").is_empty());
}

// T-1702
#[test]
fn a_device_turned_on_later_is_connected_by_a_later_round() {
    let fake = Fake::new(&[(A, &fails_then_succeeds(2, HOST_DOWN))]);
    let log = fake.run(&[A], FAST);
    assert_eq!(log.last(A), "Connected");
    assert!(log.of(A).contains(&"Failed"));
    assert_eq!(fake.connected_order().len(), 3);
}

// T-1703: 5 秒待って確かめ、3 秒おきに試すので、120 秒では最大でも 16 回
#[test]
fn a_device_that_never_answers_is_given_up_after_two_minutes() {
    let fake = Fake::new(&[(A, &fails(HOST_DOWN))]);
    let log = fake.run(&[A], FAST);
    assert_eq!(log.last(A), "Failed");
    let tries = fake.connected_order().len();
    assert!((2..=16).contains(&tries), "{tries} 回");
}

// T-1704: エラーの直後は Connected が true。文で決めるので、接続できたと誤らない
#[test]
fn no_more_profiles_means_ready_even_while_the_link_lingers() {
    let fake = Fake::new(&[(A, &fails_with_lingering_link(NO_PROFILE))]);
    let log = fake.run(&[A], SLOW);
    assert_eq!(log.last(A), "Ready");
    assert!(!log.of(A).contains(&"Connected"), "{:?}", log.of(A));
    assert_eq!(fake.connected_order().len(), 1, "済んだら繰り返さない");
}

// T-1705
#[test]
fn a_missing_key_is_told_apart_even_while_the_link_lingers() {
    let fake = Fake::new(&[(A, &fails_with_lingering_link(KEY_MISSING))]);
    let log = fake.run(&[A], SLOW);
    assert_eq!(log.last(A), "KeyRejected");
    assert!(!log.of(A).contains(&"Connected"), "{:?}", log.of(A));
    assert_eq!(fake.connected_order().len(), 1, "繰り返すのは Failed だけ");
}

// T-1706
#[test]
fn other_failures_are_decided_after_the_link_has_settled() {
    // 1 回目の後だけリンクが残り、2 回目は応答する。待たずに調べると 1 回目で「接続できた」になる
    let connect = format!(
        "echo x >>\"$S/$D.tries\"; if [ \"$(wc -l <\"$S/$D.tries\")\" -le 1 ]; then {}; fi; {SUCCEEDS}",
        fails_with_lingering_link(HOST_DOWN)
    );
    let fake = Fake::new(&[(A, &connect)]);
    let log = fake.run(&[A], SLOW);
    let states = log.of(A);
    let failed = states.iter().position(|state| *state == "Failed");
    let connected = states.iter().position(|state| *state == "Connected");
    assert!(failed.is_some() && failed < connected, "{states:?}");
    assert_eq!(fake.connected_order().len(), 2);

    // 待った後もつながっていれば、接続できたとする
    let connect = format!("echo forever >\"$S/$D.up\"; {}", fails(HOST_DOWN));
    let fake = Fake::new(&[(A, &connect)]);
    let log = fake.run(&[A], SLOW);
    assert_eq!(log.last(A), "Connected");
    assert!(!log.of(A).contains(&"Failed"));
    assert_eq!(fake.connected_order().len(), 1);
}

// T-1707: 始めたときの Connected は、前の試みのリンクが残っているだけかもしれない
#[test]
fn a_link_that_exists_from_the_start_is_not_taken_as_connected() {
    for (connect, expected) in [
        (SUCCEEDS.to_owned(), "Connected"),
        (fails(NO_PROFILE), "Ready"),
        (fails_with_lingering_link(KEY_MISSING), "KeyRejected"),
    ] {
        let fake = Fake::new(&[(A, &connect)]);
        fake.is_connected_from_the_start(A);
        let log = fake.run(&[A], SLOW);
        assert_eq!(log.last(A), expected);
        assert_eq!(fake.connected_order().len(), 1, "{expected}");
    }
}

// ---- 接続を試せない場合 ----

// T-1708
#[test]
fn devices_that_bluez_does_not_show_are_not_found() {
    let fake = Fake::new(&[(A, SUCCEEDS)]);
    fake.mark("no-adapter", "");
    assert_eq!(fake.run(&[A], FAST).last(A), "NotFound");
    assert!(fake.calls("Connect").is_empty());

    let fake = Fake::new(&[(A, SUCCEEDS)]);
    fake.never_shows(A);
    assert_eq!(fake.run(&[A], FAST).last(A), "NotFound");
    assert!(fake.calls("Connect").is_empty());
}

// T-1709
#[test]
fn a_device_that_appears_within_the_wait_is_connected() {
    let fake = Fake::new(&[(A, SUCCEEDS)]);
    fake.mark(&format!("{}.hidden", object(A)), "3");
    assert_eq!(fake.run(&[A], SLOW).last(A), "Connected");
}

// T-1710
#[test]
fn an_adapter_without_power_is_left_as_it_is() {
    let fake = Fake::new(&[(A, SUCCEEDS)]);
    fake.mark("power-off", "");
    assert_eq!(fake.run(&[A], FAST).last(A), "PowerOff");
    assert!(fake.calls("Connect").is_empty());
    let calls = fake.0.calls("busctl");
    assert!(
        !calls.iter().any(|call| call.contains("set-property")),
        "利用者が切った電源を勝手に入れない"
    );
}

// T-1711
#[test]
fn without_an_answer_from_bluez_every_device_is_unavailable() {
    let log = run_with(None, &[A, C], FAST, &|| false);
    assert_eq!((log.last(A), log.last(C)), ("Unavailable", "Unavailable"));

    let sandbox = Sandbox::new();
    let missing = Busctl::new(sandbox.path().join("busctl"));
    let log = run_with(Some(&missing), &[A, C], FAST, &|| false);
    assert_eq!((log.last(A), log.last(C)), ("Unavailable", "Unavailable"));

    let fake = Fake::new(&[(A, SUCCEEDS), (C, SUCCEEDS)]);
    fake.mark("dead", "1000000");
    let log = fake.run(&[A, C], FAST);
    assert_eq!((log.last(A), log.last(C)), ("Unavailable", "Unavailable"));
    assert!(fake.calls("Connect").is_empty());
}

// T-1712: 10 秒のうちに応答すれば続ける
#[test]
fn bluez_that_answers_a_little_later_is_used() {
    let fake = Fake::new(&[(A, SUCCEEDS)]);
    fake.mark("dead", "2");
    assert_eq!(fake.run(&[A], SLOW).last(A), "Connected");
}

// ---- 複数のデバイス ----

// T-1713
#[test]
fn devices_are_tried_one_by_one_and_only_failures_are_repeated() {
    let slow_success = format!("sleep 0.05; {SUCCEEDS}");
    let fake = Fake::new(&[
        (A, &fails_then_succeeds(1, HOST_DOWN)),
        (B, &slow_success),
        (C, &fails(NO_PROFILE)),
    ]);
    let log = fake.run(&[A, B, C], FAST);
    assert_eq!(
        (log.last(A), log.last(B), log.last(C)),
        ("Connected", "Connected", "Ready")
    );
    assert_eq!(fake.connected_order(), [A, B, C, A]);
    // 前の Connect が終わってから次を始める
    let events = fake.read("log");
    let events: Vec<&str> = events.lines().collect();
    for pair in events.chunks(2) {
        assert!(
            pair[0].starts_with("start ") && pair[1] == pair[0].replace("start", "end"),
            "同時に試している: {events:?}"
        );
    }
}

// ---- 途中でやめる ----

/// 応答しない `Connect`。`busctl` が止められたかを、プロセスの番号で調べられるようにする。
const HANGS: &str = "echo $$ >\"$S/pid\"; exec sleep 60";

fn is_running(pid: &str) -> bool {
    fs::read_to_string(format!("/proc/{}/cmdline", pid.trim()))
        .is_ok_and(|line| line.starts_with("sleep"))
}

/// A の接続中にやめる。`before_hang` は、止まる直前の偽物の動き。
fn cancel_while_connecting(before_hang: &str) -> (Fake, Log) {
    let connect = format!("{before_hang}\n{HANGS}");
    let fake = Fake::new(&[(C, SUCCEEDS), (A, &connect), (B, SUCCEEDS)]);
    let start = Instant::now();
    let log = fake.run_until(&[C, A, B], FAST, &|| !fake.read("pid").is_empty());
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "やめるのに時間がかかりすぎる"
    );
    let pid = fake.read("pid");
    assert!(!pid.is_empty() && !is_running(&pid), "busctl が残っている");
    assert_eq!(log.last(C), "Connected", "済んだものは戻さない");
    // まだ試していないデバイスは始めから Waiting なので、知らせがなくてもよい（設計書 §5.2）
    assert!(log.of(B).iter().all(|state| *state == "Waiting"));
    assert_eq!(fake.connected_order(), [C, A], "やめた後は次を試さない");
    (fake, log)
}

// T-1714
#[test]
fn stopping_cancels_the_attempt_that_is_not_connected_yet() {
    let (fake, log) = cancel_while_connecting("");
    assert_eq!(log.last(A), "Waiting");
    assert_eq!(
        fake.calls("Disconnect"),
        [format!(
            "--system --auto-start=no --timeout=5 call org.bluez /org/bluez/hci0/{} \
             org.bluez.Device1 Disconnect",
            object(A)
        )]
    );
}

// T-1715: つながって見えても、下位の接続が残っているだけかもしれないので、済みにはしない
#[test]
fn stopping_never_cuts_a_device_that_is_connected_or_unknown() {
    let (fake, log) = cancel_while_connecting("echo forever >\"$S/$D.up\"");
    assert!(
        fake.calls("Disconnect").is_empty(),
        "つながったものを切った"
    );
    assert_eq!(log.last(A), "Waiting");
    assert!(!log.of(A).contains(&"Connected"), "{:?}", log.of(A));

    let (fake, log) = cancel_while_connecting("echo 1000000 >\"$S/dead\"");
    assert!(
        fake.calls("Disconnect").is_empty(),
        "状態が分からないのに切った"
    );
    assert_eq!(log.last(A), "Waiting");
}

// T-1716
#[test]
fn stopping_before_the_start_connects_nothing() {
    let fake = Fake::new(&[(A, SUCCEEDS)]);
    let log = fake.run_until(&[A], FAST, &|| true);
    assert!(fake.calls("Connect").is_empty());
    assert!(fake.calls("Disconnect").is_empty());
    assert!(log.of(A).iter().all(|state| *state == "Waiting"));
}

// T-1718: 結果が確定したものは、次に試すまで残す（設計書 §3.11 の手順 4）
#[test]
fn stopping_keeps_what_is_settled_and_returns_only_the_rest_to_waiting() {
    let [
        rejected,
        unanswered,
        hidden,
        powerless,
        failed,
        hanging,
        untried,
    ] = [
        "0A:1B:2C:00:10:11",
        "0A:1B:2C:00:10:12",
        "0A:1B:2C:00:10:13",
        "0A:1B:2C:00:10:14",
        "0A:1B:2C:00:10:15",
        "0A:1B:2C:00:10:16",
        "0A:1B:2C:00:10:17",
    ];
    // 1 台目の後、BlueZ が 14 回答えない。2 台目は 10 秒（1 秒おきに約 11 回）で諦め、
    // 3 台目の待ち時間のうちに答えるようになる
    let goes_silent = format!(
        "echo $(($(wc -l <\"$S/polls\") + 14)) >\"$S/dead\"; {}",
        fails(KEY_MISSING)
    );
    let fake = Fake::new(&[
        (rejected, &goes_silent),
        (unanswered, SUCCEEDS),
        (hidden, SUCCEEDS),
        (failed, &fails(HOST_DOWN)),
        (hanging, HANGS),
        (untried, SUCCEEDS),
    ]);
    fake.never_shows(hidden);
    fake.mark("off-adapter", "");
    let devices = [
        (ADAPTER, rejected),
        (ADAPTER, unanswered),
        (ADAPTER, hidden),
        (OFF_ADAPTER, powerless),
        (ADAPTER, failed),
        (ADAPTER, hanging),
        (ADAPTER, untried),
    ];
    let stop = || !fake.read("pid").is_empty();
    let log = run_ids(Some(&fake.busctl()), &devices, FAST, &stop);

    for (device, settled) in [
        (rejected, "KeyRejected"),
        (unanswered, "Unavailable"),
        (hidden, "NotFound"),
        (powerless, "PowerOff"),
    ] {
        assert_eq!(log.last(device), settled, "{:?}", log.of(device));
    }
    assert!(log.of(failed).contains(&"Failed"));
    assert_eq!(log.last(failed), "Waiting");
    assert_eq!(log.last(hanging), "Waiting");
    assert!(log.of(untried).iter().all(|state| *state == "Waiting"));
    assert_eq!(fake.connected_order(), [rejected, failed, hanging]);
}

// T-1719: 2 巡目でやめても同じ
#[test]
fn stopping_in_a_later_round_keeps_the_rejected_key() {
    let fake = Fake::new(&[
        (A, &fails(KEY_MISSING)),
        (B, &fails_first(1, HOST_DOWN, HANGS)),
    ]);
    let log = fake.run_until(&[A, B], FAST, &|| !fake.read("pid").is_empty());
    assert_eq!(log.last(A), "KeyRejected", "{:?}", log.of(A));
    assert_eq!(log.last(B), "Waiting");
    assert_eq!(fake.connected_order(), [A, B, B]);
}

// T-1717
#[test]
fn only_connected_and_ready_are_done() {
    for (state, expected) in [
        (ConnectState::Waiting, false),
        (ConnectState::Connecting, false),
        (ConnectState::Connected, true),
        (ConnectState::Ready, true),
        (ConnectState::Failed, false),
        (ConnectState::KeyRejected, false),
        (ConnectState::PowerOff, false),
        (ConnectState::NotFound, false),
        (ConnectState::Unavailable, false),
    ] {
        let label = name(&state);
        assert_eq!(state.is_done(), expected, "{label}");
    }
}
