//! AC-15: サービスの停止と起動、電源、再接続、restore.sh（QA 所有）。
//! 期待値は設計書 §3.5、§3.6、§5.3、§5.4 による。待ち時間は sandbox の `time-scale` で縮む。
//! 停止や起動の対象は、すべて一時ディレクトリに置いた偽の `systemctl`。

mod acceptance_support;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use acceptance_support::*;

const STOP: &str = "stop bluetooth.service";
const RESTART: &str = "restart bluetooth.service";

fn names(run: &Run, event: &str, field: &str) -> Vec<String> {
    run.named(event)
        .iter()
        .map(|e| e[field].as_str().unwrap().to_owned())
        .collect()
}

fn existing(sandbox: &Sandbox, device: &str) -> String {
    let technologies = if device.starts_with("C0") {
        "LE;"
    } else {
        "BR/EDR;"
    };
    let info = old_info(technologies, Some(&format!("{HID};")));
    sandbox.existing(ADAPTER, device, &info);
    info
}

// T-1501
#[test]
fn service_is_stopped_before_writing_and_restarted_after() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let original = existing(&sandbox, LE);
    let info = quoted(&info_path(sandbox.path(), ADAPTER, LE));
    let at_stop = sandbox.path().join("at-stop");
    let at_restart = sandbox.path().join("at-restart");
    systemctl(
        &sandbox,
        &format!(
            "'{STOP}') cat {info} >{} ;;\n'{RESTART}') cat {info} >{} ;;",
            quoted(&at_stop),
            quoted(&at_restart)
        ),
    );
    let run = run(&sandbox, &write(vec![le(LE, true)], true));
    run.assert_done();
    assert_eq!(service_calls(&sandbox), [STOP, RESTART]);
    assert_eq!(
        names(&run, "stage", "name"),
        ["stopping", "writing", "starting"]
    );
    assert_eq!(run.one("service")["result"], "restarted");
    assert_eq!(fs::read_to_string(at_stop).unwrap(), original);
    assert_eq!(
        fs::read_to_string(at_restart).unwrap().trim_end(),
        le_info(&[HID]).trim_end()
    );
}

// T-1502
#[test]
fn write_only_does_not_touch_the_service() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let run = run(&sandbox, &write(vec![le(LE, false)], false));
    run.assert_done();
    assert!(sandbox.calls("systemctl").is_empty());
    assert!(sandbox.calls("systemd-run").is_empty());
    assert_eq!(run.one("service")["result"], "skipped");
    assert_info(&sandbox, LE, &le_info(&[]));
}

// T-1503
#[test]
fn restart_action_only_restarts() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    existing(&sandbox, LE);
    let before = bluetooth_tree(&sandbox);
    let run = run(&sandbox, &json!({"version": 1, "action": "restart"}));
    run.assert_done();
    assert_eq!(service_calls(&sandbox), [STOP, RESTART]);
    assert_eq!(run.one("service")["result"], "restarted");
    assert!(run.named("device").is_empty());
    assert!(before == bluetooth_tree(&sandbox));
}

// T-1504
#[test]
fn failed_stop_writes_nothing_but_still_starts() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    existing(&sandbox, LE);
    systemctl(&sandbox, &format!("'{STOP}') exit 1 ;;"));
    let before = bluetooth_tree(&sandbox);
    let run = run(
        &sandbox,
        &write(vec![le(LE, true), classic(CLASSIC, false)], true),
    );
    assert_eq!(run.one("service")["result"], "stop_failed");
    assert_eq!(service_calls(&sandbox), [STOP, RESTART]);
    assert!(before == bluetooth_tree(&sandbox));
}

// T-1505
#[test]
fn start_is_tried_three_times() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    systemctl(&sandbox, &format!("'{RESTART}') exit 1 ;;"));
    let run = run(&sandbox, &write(vec![le(LE, false)], true));
    assert_eq!(service_calls(&sandbox), [STOP, RESTART, RESTART, RESTART]);
    let service = run.one("service");
    assert_eq!(service["result"], "start_failed");
    assert_eq!(service["retry_scheduled"], true);
    assert!(
        guard_cancellations(&sandbox).is_empty(),
        "予約を取り消してはいけない"
    );
    // 書き込みの結果は失われない
    assert_eq!(run.device(LE)["result"], "created");
    assert_info(&sandbox, LE, &le_info(&[]));
}

// T-1506
#[test]
fn start_that_succeeds_on_the_third_try_counts_as_restarted() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let count = quoted(&sandbox.path().join("count"));
    systemctl(
        &sandbox,
        &format!("'{RESTART}') echo x >>{count}; [ \"$(wc -l <{count})\" -ge 3 ] || exit 1 ;;"),
    );
    let run = run(&sandbox, &write(vec![le(LE, false)], true));
    run.assert_done();
    assert_eq!(service_calls(&sandbox), [STOP, RESTART, RESTART, RESTART]);
    assert_eq!(run.one("service")["result"], "restarted");
}

// T-1507
#[test]
fn independent_start_is_scheduled_before_stopping_and_cancelled_on_success() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    run(&sandbox, &write(vec![le(LE, false)], true)).assert_done();

    let calls = sandbox.calls("systemd-run");
    assert_eq!(calls.len(), 1);
    for option in [
        "--quiet",
        "--collect",
        "--unit=dualbooth-guard-",
        "--on-active=180",
        "--timer-property=AccuracySec=1s",
    ] {
        assert!(calls[0].contains(option), "{option} がない: {}", calls[0]);
    }
    let fake = sandbox.path().join("systemctl");
    let start = format!("{} start bluetooth.service", fake.display());
    assert!(calls[0].trim_end().ends_with(&start), "{}", calls[0]);

    let unit = calls[0]
        .split_whitespace()
        .find_map(|arg| arg.strip_prefix("--unit="))
        .unwrap();
    let order = fs::read_to_string(sandbox.path().join("order")).unwrap();
    let position = |needle: &str| {
        order
            .lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("{needle} がない:\n{order}"))
    };
    assert!(position("systemd-run") < position(STOP));
    assert!(position(RESTART) < position(&format!("systemctl stop {unit}.timer")));
}

// T-1508
#[test]
fn procedure_continues_without_the_schedule() {
    for present in [true, false] {
        let sandbox = Sandbox::new();
        systemctl(&sandbox, &format!("'{RESTART}') exit 1 ;;"));
        if present {
            systemd_run(&sandbox, "exit 1");
        }
        let run = run(&sandbox, &write(vec![le(LE, false)], true));
        assert_eq!(run.device(LE)["result"], "created");
        assert_eq!(run.one("service")["result"], "start_failed");
        assert_eq!(run.one("service")["retry_scheduled"], false);
        assert_eq!(service_calls(&sandbox), [STOP, RESTART, RESTART, RESTART]);
    }
}

// T-1509
#[test]
fn output_of_child_commands_does_not_leak() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    systemctl(&sandbox, "*) echo NOISE; echo NOISE >&2 ;;");
    systemd_run(&sandbox, "echo NOISE; echo NOISE >&2");
    sandbox.script("busctl", "echo NOISE >&2; exit 1");
    let run = run(&sandbox, &write(vec![le(LE, false)], true));
    run.assert_done();
    assert!(!run.stdout.contains("NOISE"));
    assert_eq!(run.stderr, "");
}

// T-1510: 偽の systemctl の親は、このテストが起動した補助コマンド
#[test]
fn signals_do_not_interrupt_the_procedure() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    existing(&sandbox, LE);
    systemctl(
        &sandbox,
        &format!(
            "'{STOP}') for s in HUP INT TERM QUIT TSTP; do kill -s $s $PPID; done; sleep 0.2 ;;"
        ),
    );
    let run = run(&sandbox, &write(vec![le(LE, true)], true));
    run.assert_done();
    assert_eq!(service_calls(&sandbox), [STOP, RESTART]);
    assert_info(&sandbox, LE, &le_info(&[HID]));
}

// T-1511
#[test]
fn closing_the_reader_does_not_interrupt_the_procedure() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let mut child = spawn(sandbox.path());
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("ready"), "{line}");
    drop(reader);
    drop(child.stderr.take());
    let request = write(vec![le(LE, false)], true).to_string();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.as_bytes())
        .unwrap();
    wait(&mut child);
    assert_eq!(service_calls(&sandbox), [STOP, RESTART]);
    assert_info(&sandbox, LE, &le_info(&[]));
}

// ---- 電源と再接続 ----

fn bluez_device(address: &str, name: &str) -> FakeBluezDevice {
    FakeBluezDevice {
        adapter: ADAPTER.to_owned(),
        address: address.to_owned(),
        name: name.to_owned(),
        paired: true,
        connected: true,
    }
}

fn bluez(auto_enable: bool, connect_failures: u32) -> FakeBluez {
    FakeBluez {
        adapters: vec![(ADAPTER.to_owned(), true)],
        devices: vec![
            bluez_device(CLASSIC, "Example Headset"),
            bluez_device(LE, "Example Keyboard"),
        ],
        auto_enable,
        appear_after_polls: 3,
        connect_failures,
    }
}

/// Enter（28）、A（30）、Space（57）を持つ Bluetooth キーボード
const KEYBOARD_INPUT: &str = "\
I: Bus=0005 Vendor=1234 Product=5678 Version=0001
N: Name=\"Example Keyboard\"
P: Phys=0a:1b:2c:00:00:01
S: Sysfs=/devices/virtual/misc/uhid/0005:1234:5678.0001/input/input10
U: Uniq=c0:ff:ee:00:00:04
H: Handlers=sysrq kbd leds event10
B: PROP=0
B: EV=120013
B: KEY=1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe
B: MSC=10
B: LED=1f

";

fn powered_calls(sandbox: &Sandbox) -> usize {
    sandbox
        .calls("busctl")
        .iter()
        .filter(|call| call.contains("set-property") && call.contains("Powered"))
        .count()
}

fn connect_calls(sandbox: &Sandbox) -> usize {
    sandbox
        .calls("busctl")
        .iter()
        .filter(|call| call.contains("Connect") && !call.contains("GetManagedObjects"))
        .count()
}

// T-1512
#[test]
fn devices_are_reconnected_after_they_appear_keyboard_first() {
    let sandbox = Sandbox::new();
    sandbox.bluez(&bluez(true, 1));
    fs::write(sandbox.path().join("input-devices"), KEYBOARD_INPUT).unwrap();
    // 書き込みの対象は 1 台だけ。接続中だったほかのデバイスもつなぎ直す
    let run = run(&sandbox, &write(vec![classic(CLASSIC2, false)], true));
    run.assert_done();
    assert_eq!(run.one("power")["result"], "ok");
    assert_eq!(powered_calls(&sandbox), 0);
    let addresses = names(&run, "reconnect", "address");
    assert_eq!(
        addresses.first().map(String::as_str),
        Some(LE),
        "キーボードが先"
    );
    for device in [LE, CLASSIC] {
        let last = run
            .named("reconnect")
            .into_iter()
            .rfind(|e| e["address"] == device)
            .unwrap_or_else(|| panic!("{device} の再接続がない"));
        assert_eq!(last["result"], "connected");
    }
    assert!(connect_calls(&sandbox) >= 2);
}

// T-1513
#[test]
fn power_is_restored_when_it_does_not_come_back() {
    let sandbox = Sandbox::new();
    sandbox.bluez(&bluez(false, 0));
    let run = run(&sandbox, &write(vec![classic(CLASSIC2, false)], true));
    run.assert_done();
    assert_eq!(run.one("power")["result"], "turned_on");
    assert!(powered_calls(&sandbox) >= 1);
}

// T-1514
#[test]
fn adapters_that_were_off_stay_off() {
    let sandbox = Sandbox::new();
    let mut state = bluez(false, 0);
    state.adapters[0].1 = false;
    state.devices.clear();
    sandbox.bluez(&state);
    run(&sandbox, &write(vec![classic(CLASSIC2, false)], true)).assert_done();
    assert_eq!(powered_calls(&sandbox), 0);
}

// T-1515
#[test]
fn reconnecting_gives_up_after_three_rounds() {
    let sandbox = Sandbox::new();
    let mut state = bluez(true, u32::MAX);
    state.devices.remove(0);
    sandbox.bluez(&state);
    let run = run(&sandbox, &write(vec![classic(CLASSIC2, false)], true));
    run.assert_done();
    let last = run.named("reconnect").pop().expect("再接続の結果がない");
    assert_eq!(last["result"], "failed");
    assert_eq!(connect_calls(&sandbox), 3);
    assert_eq!(run.one("service")["result"], "restarted");
}

/// `Connect` は必ず失敗する。`up` には、`Connected` がいつまで true かが入る。
const LINGERING_BUSCTL: &str = r#"
PATH=/usr/bin:/bin
UP=@UP@
now() { date +%s%N; }
case "$*" in
*GetManagedObjects)
  read -r t <"$UP"
  if [ "$t" = forever ] || [ "$(now)" -lt "$t" ]; then v=true; else v=false; fi
  printf '{"type":"a{oa{sa{sv}}}","data":[{"/org/bluez":{}'
  printf ',"/org/bluez/hci0":{"org.bluez.Adapter1":{"Address":{"type":"s","data":"@ADAPTER@"},"Powered":{"type":"b","data":true}}}'
  printf ',"/org/bluez/hci0/@OBJECT@":{"org.bluez.Device1":{"Address":{"type":"s","data":"@ADDRESS@"},"Alias":{"type":"s","data":"Example Keyboard"},"Paired":{"type":"b","data":true},"Connected":{"type":"b","data":%s}}}' "$v"
  printf '}]}\n'
  ;;
*" Connect")
  echo @AFTER_CONNECT@ >"$UP"
  echo 'Call failed: Host is down' >&2
  exit 1
  ;;
*) exit 1 ;;
esac
"#;

/// 接続中だった 1 台が、再起動の後の `Connect` にすべて失敗する。戻り値は、その 1 台の再接続の経過。
fn reconnections_with_lingering_link(after_connect: &str) -> (Sandbox, Vec<String>) {
    let sandbox = Sandbox::new();
    // 下位の接続が残る 4 秒と、待つ 5 秒を区別できる倍率
    fs::write(sandbox.path().join("time-scale"), "0.1").unwrap();
    quiet_services(&sandbox);
    let up = sandbox.path().join("up");
    fs::write(&up, "forever\n").unwrap();
    let up = quoted(&up);
    systemctl(&sandbox, &format!("'{RESTART}') echo 0 >{up} ;;"));
    let script = LINGERING_BUSCTL
        .replace("@UP@", &up)
        .replace("@ADAPTER@", ADAPTER)
        .replace("@OBJECT@", &format!("dev_{}", LE.replace(':', "_")))
        .replace("@ADDRESS@", LE)
        .replace("@AFTER_CONNECT@", after_connect);
    sandbox.script("busctl", &script);
    let run = run(&sandbox, &write(vec![classic(CLASSIC2, false)], true));
    run.assert_done();
    assert_eq!(run.one("service")["result"], "restarted");
    assert!(names(&run, "reconnect", "address").iter().all(|a| a == LE));
    let results = names(&run, "reconnect", "result");
    (sandbox, results)
}

// T-1527: 失敗した Connect の後も、下位の接続は約 4 秒残る（設計書 §3.5 の 10）
#[test]
fn a_link_that_lingers_after_a_failure_is_not_a_reconnection() {
    let (sandbox, results) = reconnections_with_lingering_link("$(($(now) + 400000000))");
    assert!(!results.iter().any(|r| r == "connected"), "{results:?}");
    assert_eq!(results.last().map(String::as_str), Some("failed"));
    assert_eq!(connect_calls(&sandbox), 3);

    // 待った後もつながっていれば、接続できたとする
    let (_, results) = reconnections_with_lingering_link("forever");
    assert_eq!(results.last().map(String::as_str), Some("connected"));
}

// T-1516
#[test]
fn bluez_that_never_returns_does_not_block_the_end() {
    let sandbox = Sandbox::new();
    let mut state = bluez(true, 0);
    state.appear_after_polls = u32::MAX;
    sandbox.bluez(&state);
    let run = run(&sandbox, &write(vec![classic(CLASSIC2, false)], true));
    run.assert_done();
    assert_eq!(run.one("power")["result"], "timeout");
    assert_eq!(connect_calls(&sandbox), 0, "現れる前に Connect を呼ばない");
}

// ---- restore.sh ----

/// 2 台を置き換え、1 台を新しく作る。戻り値は（元の内容、restore.sh）。
fn replaced(sandbox: &Sandbox, restart: bool) -> ([(&'static str, String); 2], PathBuf) {
    let originals = [
        (CLASSIC, existing(sandbox, CLASSIC)),
        (LE, existing(sandbox, LE)),
    ];
    let devices = vec![
        classic(CLASSIC, true),
        le(LE, true),
        classic(CLASSIC2, false),
    ];
    let run = run(sandbox, &write(devices, restart));
    run.assert_done();
    (originals, restore_script(&run))
}

// T-1517
#[test]
fn restore_script_brings_back_the_original_info() {
    for restart in [true, false] {
        let sandbox = Sandbox::new();
        sandbox.bluez(&bluez(false, 0));
        systemd_run(&sandbox, "exit 0");
        let (originals, script) = replaced(&sandbox, restart);
        assert_eq!(mode(&script), 0o700);
        let seen = service_calls(&sandbox).len();
        let powered = powered_calls(&sandbox);
        let (code, output) = run_restore(sandbox.path(), &script);
        assert_eq!(code, Some(0), "{output}");
        for (device, original) in &originals {
            assert_eq!(&read_info(&sandbox, device), original);
            assert_eq!(mode(&info_path(sandbox.path(), ADAPTER, device)), 0o600);
        }
        // 新しく作ったデバイスは消さない
        assert_info(&sandbox, CLASSIC2, &classic_info(&[]));
        assert_eq!(service_calls(&sandbox)[seen..], [STOP, RESTART]);
        assert!(
            powered_calls(&sandbox) > powered,
            "電源を戻す（restart={restart}）"
        );
        assert_no_leftovers(&sandbox);
    }
}

fn services_without_bluez(sandbox: &Sandbox) {
    quiet_services(sandbox);
    sandbox.script("busctl", "exit 1");
}

// T-1518
#[test]
fn restore_script_skips_a_device_whose_backup_is_missing() {
    let sandbox = Sandbox::new();
    services_without_bluez(&sandbox);
    let (originals, script) = replaced(&sandbox, true);
    let backup = script
        .parent()
        .unwrap()
        .join(ADAPTER)
        .join(CLASSIC)
        .join("info");
    fs::remove_file(&backup).unwrap();
    let current = read_info(&sandbox, CLASSIC);
    let seen = service_calls(&sandbox).len();
    let (code, output) = run_restore(sandbox.path(), &script);
    assert_eq!(code, Some(1));
    assert!(!output.trim().is_empty(), "戻せなかったことを伝える");
    assert_eq!(read_info(&sandbox, CLASSIC), current);
    assert_eq!(read_info(&sandbox, LE), originals[1].1);
    assert_eq!(service_calls(&sandbox)[seen..], [STOP, RESTART]);
    assert_no_leftovers(&sandbox);
}

// T-1519
#[test]
fn restore_script_changes_nothing_when_the_service_does_not_stop() {
    let sandbox = Sandbox::new();
    services_without_bluez(&sandbox);
    let (_, script) = replaced(&sandbox, true);
    systemctl(&sandbox, &format!("'{STOP}') exit 1 ;;"));
    let before = bluetooth_tree(&sandbox);
    let (code, _) = run_restore(sandbox.path(), &script);
    assert_eq!(code, Some(1));
    assert!(before == bluetooth_tree(&sandbox));
    assert_eq!(
        service_calls(&sandbox).last().map(String::as_str),
        Some(RESTART)
    );
}

// T-1520
#[test]
fn restore_script_retries_the_start_three_times() {
    let sandbox = Sandbox::new();
    services_without_bluez(&sandbox);
    let (originals, script) = replaced(&sandbox, true);
    // 偽物を置き換えると記録が消えるかもしれないので、別のファイルで数える
    let count = sandbox.path().join("restarts");
    systemctl(
        &sandbox,
        &format!("'{RESTART}') echo x >>{}; exit 1 ;;", quoted(&count)),
    );
    let (code, _) = run_restore(sandbox.path(), &script);
    assert_eq!(code, Some(1));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 3);
    assert_eq!(read_info(&sandbox, LE), originals[1].1, "info は戻っている");
}

/// 名前に空白と引用符を含む sandbox を、`Sandbox` の一時ディレクトリの中に手で作る。
///
/// 偽物を `fs::write` で作ると、書き込み用に開いた fd が並行するテストの fork に引き継がれ、
/// 「Text file busy」で起動できないことがある。別のプロセスが書く `Sandbox::script` で作って移す。
fn manual_sandbox(parent: &Sandbox, root: &Path) {
    fs::create_dir(root).unwrap();
    fs::create_dir(root.join("bluetooth")).unwrap();
    chmod(&root.join("bluetooth"), 0o700);
    fs::write(root.join("time-scale"), "0.01").unwrap();
    for (name, body) in [
        ("systemctl", "exit 0"),
        ("systemd-run", "exit 0"),
        ("busctl", "exit 1"),
    ] {
        parent.script(name, body);
        fs::rename(parent.path().join(name), root.join(name)).unwrap();
    }
}

// T-1521
#[test]
fn restore_script_quotes_spaces_and_apostrophes() {
    let parent = Sandbox::new();
    let root = parent.path().join("it's a 'test'");
    manual_sandbox(&parent, &root);
    let info = info_path(&root, ADAPTER, LE);
    let device = info.parent().unwrap();
    fs::create_dir_all(device).unwrap();
    chmod(device.parent().unwrap(), 0o700);
    chmod(device, 0o700);
    let original = old_info("LE;", None);
    fs::write(&info, &original).unwrap();
    chmod(&info, 0o600);

    let run = run_in(&root, &write(vec![le(LE, true)], true));
    run.assert_done();
    assert_ne!(fs::read_to_string(&info).unwrap(), original);
    let script = restore_script(&run);
    let (code, output) = run_restore(&root, &script);
    assert_eq!(code, Some(0), "{output}");
    assert_eq!(fs::read_to_string(&info).unwrap(), original);
}
