//! AC-11 と AC-13: 補助コマンドが受け付けない入力（QA 所有）。期待値は設計書 §3.6、§5.3、§5.4 による。
//! 「sandbox の指定を忘れても実機に触れない」ことも、ここで確かめる。

mod acceptance_support;

use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::Path;

use acceptance_support::*;

/// 拒否され、書き込み先もサービスもそのままであること。戻り値は拒否の理由。
#[track_caller]
fn assert_rejected(sandbox: &Sandbox, input: &[u8], label: &str) -> String {
    let before = bluetooth_tree(sandbox);
    let run = run_bytes(sandbox.path(), input);
    assert_eq!(run.code, Some(1), "{label}: {}", run.stdout);
    let code = run.one("rejected")["code"].as_str().unwrap().to_owned();
    for event in ["device", "stage", "service", "done"] {
        assert!(run.named(event).is_empty(), "{label}: {event} が出た");
    }
    assert!(
        before == bluetooth_tree(sandbox),
        "{label}: 書き込み先が変わった"
    );
    assert!(
        sandbox.calls("systemctl").is_empty(),
        "{label}: サービスに触れた"
    );
    assert!(
        sandbox.calls("systemd-run").is_empty(),
        "{label}: 起動を予約した"
    );
    code
}

#[track_caller]
fn assert_request_rejected(sandbox: &Sandbox, request: &Value, label: &str) -> String {
    assert_rejected(sandbox, request.to_string().as_bytes(), label)
}

fn prepared() -> Sandbox {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    sandbox.existing(ADAPTER, CLASSIC, &old_info("BR/EDR;", None));
    sandbox
}

// T-1101
#[test]
fn malformed_addresses_are_rejected() {
    let sandbox = prepared();
    let bad = [
        "",
        "..",
        "../../etc",
        "0A:1B:2C:00:00:0",
        "0A:1B:2C:00:00:011",
        "0A:1B:2C:00:00:01:02",
        "0a:1b:2c:00:00:01",
        "0A-1B-2C-00-00-01",
        "0A1B2C000001",
        "0A:1B:2C:00:00:0G",
        "0A:1B:2C:00:00:01/..",
        "0A:1B:2C:00:00:01\n",
        " 0A:1B:2C:00:00:01",
        "0A:1B:2C:00:00:01\0",
        "/A:1B:2C:00:00:01",
        "\u{ff10}A:1B:2C:00:00:01",
    ];
    for address in bad {
        for field in ["adapter", "address"] {
            let mut device = classic(CLASSIC2, false);
            device[field] = json!(address);
            // 正しいデバイスが一緒でも、全体を拒否する
            let request = write(vec![le(LE, false), device], true);
            let label = format!("{field}={address:?}");
            let code = assert_request_rejected(&sandbox, &request, &label);
            assert!(
                ["bad_json", "bad_value"].contains(&code.as_str()),
                "{label}: {code}"
            );
        }
    }
}

// T-1102
#[test]
fn unknown_fields_and_wrong_values_are_rejected() {
    let sandbox = prepared();
    let with_device = |key: &str, value: Value| {
        let mut device = le(LE, false);
        device[key] = value;
        write(vec![device], true)
    };
    let with_le = |key: &str, value: Value| {
        let mut device = le(LE, false);
        device["le"][key] = value;
        write(vec![device], true)
    };
    let mut top = write(vec![le(LE, false)], true);
    top["path"] = json!("/nonexistent/elsewhere");
    let mut action = write(vec![le(LE, false)], true);
    action["action"] = json!("delete");
    let mut no_keys = le(LE, false);
    no_keys["le"] = Value::Null;

    let cases = [
        ("最上位の未知の項目", top),
        ("未知の操作", action),
        (
            "デバイスのパス指定",
            with_device("path", json!("/nonexistent/elsewhere")),
        ),
        (
            "デバイスの未知の項目",
            with_device("services", json!([HID])),
        ),
        ("BLE の未知の項目", with_le("csrk", json!("00"))),
        ("鍵がない", write(vec![no_keys], true)),
        ("0 台", write(vec![], true)),
        ("LTK が短い", with_le("ltk", json!("0001"))),
        ("LTK が 16 進でない", with_le("ltk", json!("Z".repeat(32)))),
        ("LTK が長い", with_le("ltk", json!("0".repeat(34)))),
        ("リンクキーが短い", with_device("link_key", json!("0001"))),
        (
            "リンクキーがオブジェクト",
            with_device("link_key", json!({"key": "0".repeat(32)})),
        ),
        ("IRK が短い", with_le("irk", json!("0001"))),
        ("鍵長 0", with_le("enc_size", json!(0))),
        ("鍵長 6", with_le("enc_size", json!(6))),
        ("鍵長 17", with_le("enc_size", json!(17))),
        ("Authenticated 4", with_le("authenticated", json!(4))),
        ("アドレス種別", with_le("address_type", json!("random"))),
        ("EDIV が範囲外", with_le("ediv", json!(65536))),
        ("ERand が 10 進でない", with_le("rand", json!("0x11"))),
        (
            "ERand が範囲外",
            with_le("rand", json!("18446744073709551616")),
        ),
        (
            "static と合わないアドレス",
            write(vec![le("0A:1B:2C:00:20:01", false)], true),
        ),
    ];
    for (label, request) in cases {
        let code = assert_request_rejected(&sandbox, &request, label);
        assert!(
            ["bad_json", "bad_value"].contains(&code.as_str()),
            "{label}: {code}"
        );
    }
}

// T-1103
#[test]
fn broken_json_is_rejected_without_echoing_the_input() {
    let sandbox = prepared();
    let valid = write(vec![le(LE, false)], true).to_string();
    let half = &valid[..valid.len() / 2];
    // 解析エラーに値の断片が混ざりやすい形。出力に鍵がないことは assert_rejected の中で確かめる
    let wrong_type = valid.replace("\"enc_size\":16", &format!("\"enc_size\":\"{LTK}\""));
    assert_ne!(wrong_type, valid);
    for (label, input) in [
        ("空", ""),
        ("途中で切れた JSON", half),
        ("JSON でない", "hello"),
        ("値の型が違う", &wrong_type),
    ] {
        let code = assert_rejected(&sandbox, input.as_bytes(), label);
        assert_eq!(code, "bad_json", "{label}");
    }
}

// T-1104
#[test]
fn duplicates_and_too_many_devices_are_rejected() {
    let sandbox = prepared();
    let request = write(vec![le(LE, false), le(LE, false)], true);
    assert_eq!(
        assert_request_rejected(&sandbox, &request, "重複"),
        "duplicate"
    );
    let devices = |count: usize| {
        (0..count)
            .map(|n| {
                let address = format!("0A:1B:2C:01:{:02X}:{:02X}", n / 256, n % 256);
                classic(&address, false)
            })
            .collect::<Vec<_>>()
    };
    assert_request_rejected(&sandbox, &write(devices(257), true), "257 台");
    // 256 台は受け付ける
    let run = run(&sandbox, &write(devices(256), false));
    run.assert_done();
    let results = run.named("device");
    assert_eq!(results.len(), 256);
    assert!(results.iter().all(|e| e["result"] == "created"));
}

// T-1105
#[test]
fn input_over_one_mebibyte_is_rejected() {
    let sandbox = prepared();
    let mut input = write(vec![le(LE, false)], true).to_string();
    input += &" ".repeat(1024 * 1024 + 1 - input.len());
    let code = assert_rejected(&sandbox, input.as_bytes(), "1 MiB 超");
    assert_eq!(code, "too_large");
}

// T-1106
#[test]
fn a_name_cannot_inject_lines_into_info() {
    for name in [
        "x\n[LinkKey]\nKey=00",
        "x\r\nBlocked=true",
        "x\rBlocked=true",
        "x\u{0}y",
    ] {
        let sandbox = prepared();
        let mut device = le(LE, false);
        device["name"] = json!(name);
        let run = run(&sandbox, &write(vec![device], true));
        if !run.named("rejected").is_empty() {
            assert!(!info_path(sandbox.path(), ADAPTER, LE).exists());
            continue;
        }
        let info = read_info(&sandbox, LE);
        assert!(!info.contains('\r') && !info.contains('\0'));
        let sections: Vec<_> = info.lines().filter(|l| l.starts_with('[')).collect();
        assert_eq!(
            sections,
            ["[General]", "[LongTermKey]", "[IdentityResolvingKey]"]
        );
        assert!(!info.lines().any(|line| line == "Blocked=true"));
        let names = info.lines().filter(|line| line.starts_with("Name="));
        assert_eq!(names.count(), 1);
    }
}

/// 書き込み先の一部を別の一時ディレクトリへのリンクに変え、どちらも変わらないことを確かめる。
#[track_caller]
fn assert_link_rejected(label: &str, link: impl Fn(&Path, &Path)) {
    let sandbox = prepared();
    let outside = Sandbox::new();
    outside.existing(ADAPTER, CLASSIC, &old_info("BR/EDR;", None));
    link(sandbox.path(), outside.path());
    let before = tree(outside.path());
    let request = write(vec![classic(CLASSIC, true), classic(CLASSIC2, false)], true);
    let code = assert_request_rejected(&sandbox, &request, label);
    assert_eq!(code, "unsafe_path", "{label}");
    assert!(
        before == tree(outside.path()),
        "{label}: リンク先が変わった"
    );
}

/// `inside` の中の `part` をどけて、`outside` の同じ場所へのシンボリックリンクにする。
fn redirect(inside: &Path, outside: &Path, part: &Path) {
    fs::rename(inside.join(part), inside.join("moved")).unwrap();
    symlink(outside.join(part), inside.join(part)).unwrap();
}

// T-1107
#[test]
fn links_at_every_level_are_rejected() {
    let root = Path::new("bluetooth");
    let adapter = root.join(ADAPTER);
    let device = adapter.join(CLASSIC);
    let info = device.join("info");
    assert_link_rejected("ルート", |inside, outside| {
        redirect(inside, outside, root)
    });
    assert_link_rejected("アダプター", |inside, outside| {
        redirect(inside, outside, &adapter);
    });
    assert_link_rejected("デバイス", |inside, outside| {
        redirect(inside, outside, &device);
    });
    assert_link_rejected("info", |inside, outside| {
        redirect(inside, outside, &info);
    });
    assert_link_rejected("ハードリンクの info", |inside, outside| {
        fs::rename(inside.join(&info), inside.join("moved")).unwrap();
        fs::hard_link(outside.join(&info), inside.join(&info)).unwrap();
    });
}

// T-1108
#[test]
fn root_writable_by_others_is_rejected() {
    for mode in [0o770, 0o707, 0o777] {
        let sandbox = prepared();
        chmod(&sandbox.path().join("bluetooth"), mode);
        let request = write(vec![le(LE, false)], true);
        let code = assert_request_rejected(&sandbox, &request, "権限");
        assert_eq!(code, "unsafe_path", "{mode:o}");
    }
}

// T-1109
#[test]
fn wrong_arguments_stop_before_reading_input() {
    let sandbox = prepared();
    let dir = sandbox.path().as_os_str();
    let missing = sandbox.path().join("missing");
    let file = sandbox.path().join("file");
    fs::write(&file, "").unwrap();
    let before = tree(sandbox.path());
    let option = OsStr::new("--sandbox");
    let cases: Vec<Vec<&OsStr>> = vec![
        vec![], // sandbox の指定を忘れた場合
        vec![option],
        vec![option, dir, OsStr::new("extra")],
        vec![option, OsStr::new("")],
        vec![option, missing.as_os_str()],
        vec![option, file.as_os_str()],
        vec![dir],
        vec![OsStr::new("--help")],
        vec![OsStr::new("--root"), dir],
    ];
    let request = write(vec![le(LE, false)], true).to_string();
    for args in cases {
        // 環境変数で補助コマンドの書き込み先は変えられない
        let child = command(&args)
            .env("DUALBOOTH_SANDBOX", dir)
            .spawn()
            .unwrap();
        let run = finish(child, request.as_bytes());
        assert_eq!(run.code, Some(64), "{args:?}");
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
    }
    assert!(!missing.exists(), "ディレクトリを自動で作らない");
    assert!(before == tree(sandbox.path()));
}

// T-1110
#[test]
fn sandbox_without_fakes_never_reaches_real_commands() {
    let sandbox = Sandbox::new();
    // PATH から探す実装なら、ここに記録が残る。絶対パスでの起動は、下の power の結果で見分ける
    let decoy = Sandbox::new();
    let commands = [
        "systemctl",
        "systemd-run",
        "busctl",
        "pkexec",
        "run0",
        "sudo",
        "doas",
    ];
    for name in commands {
        decoy.script(name, "exit 0");
    }
    let child = command(&[OsStr::new("--sandbox"), sandbox.path().as_os_str()])
        .env("PATH", decoy.path())
        .spawn()
        .unwrap();
    let request = write(vec![le(LE, false)], true).to_string();
    let run = finish(child, request.as_bytes());
    run.assert_done();
    for name in commands {
        assert!(decoy.calls(name).is_empty(), "{name} が呼ばれた");
    }
    // 偽の systemctl がなければ成功扱い、busctl がなければ「不明」
    assert_eq!(run.one("service")["result"], "restarted");
    assert_eq!(run.one("power")["result"], "unknown");
    assert!(run.named("reconnect").is_empty());
}

// T-1111
#[test]
fn second_instance_reports_busy() {
    let sandbox = prepared();
    let lock = File::create(sandbox.path().join("lock")).unwrap();
    lock.lock().unwrap();
    let before = bluetooth_tree(&sandbox);
    let request = write(vec![le(LE, false)], true);
    let busy = run(&sandbox, &request);
    assert_eq!(busy.code, Some(1));
    busy.one("busy");
    assert!(busy.named("device").is_empty());
    assert!(before == bluetooth_tree(&sandbox));
    assert!(sandbox.calls("systemctl").is_empty());
    // 前の処理が終われば実行できる
    lock.unlock().unwrap();
    run(&sandbox, &request).assert_done();
}

// T-1112
#[test]
fn first_response_is_ready_with_the_version() {
    let sandbox = prepared();
    let run = run(&sandbox, &write(vec![le(LE, false)], true));
    assert_eq!(run.events[0], json!({"event": "ready", "version": 1}));
}

// T-1301
#[test]
fn keys_appear_only_in_info_files_and_backups() {
    let sandbox = Sandbox::new();
    let seen = sandbox.path().join("seen");
    quiet_services(&sandbox);
    systemctl(
        &sandbox,
        &format!(
            "*) cat /proc/$PPID/cmdline /proc/$PPID/environ >>{} ;;",
            quoted(&seen)
        ),
    );
    sandbox.existing(ADAPTER, CLASSIC, &old_info("BR/EDR;", None));
    run(
        &sandbox,
        &write(vec![classic(CLASSIC, true), dual(LE, false)], true),
    )
    .assert_done();
    let recorded = fs::read(&seen).unwrap();
    assert!(String::from_utf8_lossy(&recorded).contains("--sandbox"));
    for (path, (_, content)) in tree(sandbox.path()) {
        if path.file_name() != Some(OsStr::new("info")) {
            assert_no_secrets(
                &path.display().to_string(),
                &String::from_utf8_lossy(&content),
            );
        }
    }
}
