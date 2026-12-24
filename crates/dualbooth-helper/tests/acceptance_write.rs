//! AC-7、AC-8 と、AC-12 のうち書き込みの失敗（QA 所有）。期待値は設計書 §3.3、§3.5、§3.6、§5.3 による。

mod acceptance_support;

use std::fs;
use std::path::Path;

use acceptance_support::*;

// T-701
#[test]
fn new_devices_are_created_with_private_permissions() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let run = run(
        &sandbox,
        &write(
            vec![classic(CLASSIC, false), le(LE, false), dual(LE2, false)],
            true,
        ),
    );
    run.assert_done();
    assert_info(&sandbox, CLASSIC, &classic_info(&[]));
    assert_info(&sandbox, LE, &le_info(&[]));
    assert_info(&sandbox, LE2, &dual_info(&[]));

    let adapter = sandbox.path().join("bluetooth").join(ADAPTER);
    assert_eq!(mode(&adapter), 0o700);
    for device in [CLASSIC, LE, LE2] {
        let event = run.device(device);
        assert_eq!(event["result"], "created");
        assert_eq!(event["adapter"], ADAPTER);
        assert!(event["services"].is_null(), "services は置き換えのときだけ");
        assert_eq!(mode(&adapter.join(device)), 0o700);
        assert_eq!(mode(&adapter.join(device).join("info")), 0o600);
    }
    assert!(
        run.named("restore").is_empty(),
        "置き換えがなければ restore.sh は作らない"
    );
    assert_no_leftovers(&sandbox);
}

// T-702
#[test]
fn info_uses_lf_only() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    run(&sandbox, &write(vec![le(LE, false)], true)).assert_done();
    assert!(!read_info(&sandbox, LE).contains('\r'));
}

// T-703
#[test]
fn missing_name_and_irk_are_omitted() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let mut device = le(LE, false);
    device["name"] = Value::Null;
    device["le"]["irk"] = Value::Null;
    run(&sandbox, &write(vec![device], true)).assert_done();
    let info = read_info(&sandbox, LE);
    assert!(!info.contains("Name="));
    assert!(!info.contains("[IdentityResolvingKey]"));
}

// T-704
#[test]
fn leftovers_of_an_interrupted_run_are_removed() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let adapter = sandbox.path().join("bluetooth").join(ADAPTER);
    let old = adapter.join(".dualbooth-tmp-0123abcd").join(LE);
    fs::create_dir_all(&old).unwrap();
    chmod(&adapter, 0o700);
    fs::write(old.join("info"), old_info("LE;", None)).unwrap();
    run(&sandbox, &write(vec![classic(CLASSIC, false)], true)).assert_done();
    assert_no_leftovers(&sandbox);
}

// T-705
#[test]
fn lowercase_keys_are_accepted_and_written_in_uppercase() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let mut device = dual(LE2, false);
    device["link_key"] = json!(LINK_KEY.to_ascii_lowercase());
    device["le"]["ltk"] = json!(LTK.to_ascii_lowercase());
    device["le"]["irk"] = json!(IRK.to_ascii_lowercase());
    run(&sandbox, &write(vec![device], true)).assert_done();
    assert_info(&sandbox, LE2, &dual_info(&[]));
}

// T-801, T-802
#[test]
fn replacing_keeps_only_services_and_backs_up_the_original() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let original = old_info("BR/EDR;", Some(&format!("{HID};")));
    sandbox.existing(ADAPTER, CLASSIC, &original);
    let info = info_path(sandbox.path(), ADAPTER, CLASSIC);
    let attributes = info.with_file_name("attributes");
    fs::write(&attributes, "keep me").unwrap();

    let run = run(&sandbox, &write(vec![classic(CLASSIC, true)], true));
    run.assert_done();
    // 全文の一致で、Alias、Class、Blocked、DeviceID、ConnectionParameters、元の鍵が残らないことも分かる
    assert_info(&sandbox, CLASSIC, &classic_info(&[HID]));
    assert_eq!(mode(&info), 0o600);
    assert_eq!(fs::read_to_string(&attributes).unwrap(), "keep me");

    let event = run.device(CLASSIC);
    assert_eq!(event["result"], "replaced");
    assert_eq!(event["services"], "kept");
    let backup = Path::new(event["backup"].as_str().expect("backup がない"));
    let backups = sandbox.path().join("backups");
    assert!(backup.starts_with(&backups));
    assert!(backup.ends_with(format!("{ADAPTER}/{CLASSIC}/info")));
    assert_eq!(fs::read_to_string(backup).unwrap(), original);
    assert_eq!(mode(backup), 0o600);
    let mut dir = backup.parent().unwrap();
    while dir != backups {
        assert_eq!(mode(dir), 0o700, "{}", dir.display());
        dir = dir.parent().unwrap();
    }
    assert_no_leftovers(&sandbox);
}

// T-803
#[test]
fn unselected_devices_are_not_changed_by_a_single_byte() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    sandbox.existing(ADAPTER, CLASSIC, &old_info("BR/EDR;", None));
    sandbox.existing(
        ADAPTER,
        CLASSIC2,
        &old_info("BR/EDR;", Some(&format!("{HID};"))),
    );
    sandbox.existing(OTHER_ADAPTER, LE, &old_info("LE;", None));
    let settings = sandbox
        .path()
        .join("bluetooth")
        .join(ADAPTER)
        .join("settings");
    fs::write(&settings, "[General]\nAlias=pc\n").unwrap();

    let before = bluetooth_tree(&sandbox);
    run(
        &sandbox,
        &write(vec![classic(CLASSIC, true), le(LE, false)], true),
    )
    .assert_done();
    let after = bluetooth_tree(&sandbox);
    let replaced = Path::new(ADAPTER).join(CLASSIC).join("info");
    for (path, entry) in &before {
        if *path == replaced {
            assert!(after[path] != *entry);
        } else {
            assert!(
                after.get(path) == Some(entry),
                "{} が変わった",
                path.display()
            );
        }
    }
    let added: Vec<_> = after.keys().filter(|p| !before.contains_key(*p)).collect();
    assert_eq!(
        added.len(),
        2,
        "増えるのは LE のディレクトリと info だけ: {added:?}"
    );
}

/// 元の info を置き換え、`services` の結果と、書かれた info を返す。
fn replace_with(old: &[u8], device: Value) -> (String, String) {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let address = device["address"].as_str().unwrap().to_owned();
    sandbox.existing(ADAPTER, &address, "");
    fs::write(info_path(sandbox.path(), ADAPTER, &address), old).unwrap();
    let run = run(&sandbox, &write(vec![device], true));
    run.assert_done();
    let event = run.device(&address);
    assert_eq!(
        event["result"], "replaced",
        "Services の扱いにかかわらず書き込む"
    );
    (
        event["services"]
            .as_str()
            .expect("services がない")
            .to_owned(),
        read_info(&sandbox, &address).trim_end().to_owned(),
    )
}

fn uuid(n: usize) -> String {
    format!("{n:08x}-0000-1000-8000-00805f9b34fb")
}

// T-804
#[test]
fn services_are_normalised_and_limited_to_128() {
    let mixed = format!("{};{HOGP};{HID};", HID.to_uppercase());
    let (result, info) = replace_with(
        old_info("BR/EDR;", Some(&mixed)).as_bytes(),
        classic(CLASSIC, true),
    );
    assert_eq!(result, "kept");
    assert_eq!(info, classic_info(&[HID, HOGP]).trim_end());

    let uuids: Vec<String> = (0..129).map(uuid).collect();
    let refs: Vec<&str> = uuids.iter().map(String::as_str).collect();
    for (count, expected, kept) in [
        (128, "kept", &refs[..128]),
        (129, "dropped_invalid", &refs[..0]),
    ] {
        let services = format!("{};", refs[..count].join(";"));
        let (result, info) = replace_with(
            old_info("BR/EDR;", Some(&services)).as_bytes(),
            classic(CLASSIC, true),
        );
        assert_eq!(result, expected, "{count} 個");
        assert_eq!(info, classic_info(kept).trim_end(), "{count} 個");
    }
}

// T-805
#[test]
fn invalid_services_are_dropped_but_keys_are_written() {
    let with = |services: String| old_info("BR/EDR;", Some(&services)).into_bytes();
    let mut not_utf8 = with(format!("{HID};"));
    not_utf8.extend(b"# \xff\xfe\n");
    let mut too_long = with(format!("{HID};"));
    too_long.extend(format!("#{}\n", "x".repeat(64 * 1024)).bytes());
    let cases = [
        (
            "16 進でない",
            with(format!("{};{HID};", HID.replacen('0', "g", 1))),
        ),
        ("短い形式", with(format!("{HID};1124;"))),
        ("余分な項目", with(format!("{HID};x=y;"))),
        ("UTF-8 でない", not_utf8),
        ("64 KiB 超", too_long),
    ];
    for (label, old) in cases {
        let (result, info) = replace_with(&old, classic(CLASSIC, true));
        assert_eq!(result, "dropped_invalid", "{label}");
        assert_eq!(info, classic_info(&[]).trim_end(), "{label}");
    }
}

// T-806
#[test]
fn services_depend_on_the_change_of_technologies() {
    let hid = format!("{HID};");
    // 同じ方式、増える方式は引き継ぐ
    let (result, info) = replace_with(old_info("LE;", Some(&hid)).as_bytes(), le(LE, true));
    assert_eq!(result, "kept");
    assert_eq!(info, le_info(&[HID]).trim_end());
    for technologies in ["BR/EDR;", "LE;", "BR/EDR;LE;"] {
        let old = old_info(technologies, Some(&hid));
        let (result, info) = replace_with(old.as_bytes(), dual(LE2, true));
        assert_eq!(result, "kept", "{technologies}");
        assert_eq!(info, dual_info(&[HID]).trim_end());
    }
    // 減る方式、分からない方式は引き継がない
    for technologies in ["BR/EDR;", "BR/EDR;LE;", ""] {
        let old = old_info(technologies, Some(&hid));
        let (result, info) = replace_with(old.as_bytes(), le(LE, true));
        assert_eq!(result, "dropped_kind", "{technologies}");
        assert_eq!(info, le_info(&[]).trim_end());
    }
    let (result, _) = replace_with(old_info("LE;", None).as_bytes(), le(LE, true));
    assert_eq!(result, "none");
}

// T-807
#[test]
fn services_written_while_stopping_are_carried_over() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    sandbox.existing(ADAPTER, LE, &old_info("LE;", None));
    let rewritten = old_info("LE;", Some(&format!("{HOGP};")));
    let source = sandbox.path().join("rewritten");
    fs::write(&source, &rewritten).unwrap();
    systemctl(
        &sandbox,
        &format!(
            "'stop bluetooth.service') cat {} >{} ;;",
            quoted(&source),
            quoted(&info_path(sandbox.path(), ADAPTER, LE))
        ),
    );
    let run = run(&sandbox, &write(vec![le(LE, true)], true));
    run.assert_done();
    let event = run.device(LE);
    assert_eq!(event["services"], "kept");
    assert_info(&sandbox, LE, &le_info(&[HOGP]));
    assert_eq!(
        fs::read_to_string(event["backup"].as_str().unwrap()).unwrap(),
        rewritten,
        "バックアップは停止後の内容"
    );
}

// T-808
#[test]
fn unexpected_existing_device_is_left_alone() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let original = old_info("LE;", None);
    sandbox.existing(ADAPTER, LE, &original);
    let run = run(
        &sandbox,
        &write(vec![le(LE, false), classic(CLASSIC, false)], true),
    );
    run.assert_done();
    assert_eq!(run.device(LE)["result"], "already_exists");
    assert_eq!(read_info(&sandbox, LE), original);
    assert_eq!(run.device(CLASSIC)["result"], "created");
    assert_info(&sandbox, CLASSIC, &classic_info(&[]));
}

// T-809
#[test]
fn replace_of_an_unregistered_device_creates_it() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let run = run(&sandbox, &write(vec![le(LE, true)], true));
    run.assert_done();
    assert_eq!(run.device(LE)["result"], "created");
    assert_info(&sandbox, LE, &le_info(&[]));
}

// T-810
#[test]
fn backups_of_the_same_second_do_not_overwrite_each_other() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let original = old_info("LE;", None);
    sandbox.existing(ADAPTER, LE, &original);
    let paths: Vec<String> = (0..3)
        .map(|_| {
            let run = run(&sandbox, &write(vec![le(LE, true)], false));
            run.assert_done();
            run.device(LE)["backup"].as_str().unwrap().to_owned()
        })
        .collect();
    assert!(paths[0] != paths[1] && paths[1] != paths[2] && paths[0] != paths[2]);
    assert_eq!(fs::read_to_string(&paths[0]).unwrap(), original);
}

// T-1204
#[test]
fn one_failure_leaves_that_info_intact_and_others_continue() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let original = old_info("BR/EDR;", None);
    sandbox.existing(ADAPTER, CLASSIC, &original);
    sandbox.existing(ADAPTER, CLASSIC2, &original);
    let info = info_path(sandbox.path(), ADAPTER, CLASSIC);
    let dir = info.parent().unwrap();
    // 準備が済んだ後、停止の間に置き換えられなくなる
    systemctl(
        &sandbox,
        &format!("'stop bluetooth.service') chmod 0500 {} ;;", quoted(dir)),
    );
    let run = run(
        &sandbox,
        &write(vec![classic(CLASSIC, true), classic(CLASSIC2, true)], true),
    );
    chmod(dir, 0o700);
    run.assert_done();
    assert_eq!(run.device(CLASSIC)["result"], "failed");
    assert_eq!(read_info(&sandbox, CLASSIC), original);
    assert_eq!(run.device(CLASSIC2)["result"], "replaced");
    assert_info(&sandbox, CLASSIC2, &classic_info(&[]));
    assert_eq!(run.one("service")["result"], "restarted");
    assert_no_leftovers(&sandbox);
}

// T-1205
#[test]
fn device_that_appears_while_stopping_is_not_overwritten() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let source = sandbox.path().join("appeared");
    let appeared = old_info("LE;", None);
    fs::write(&source, &appeared).unwrap();
    let info = info_path(sandbox.path(), ADAPTER, LE);
    systemctl(
        &sandbox,
        &format!(
            "'stop bluetooth.service') mkdir -m 0700 {} && cat {} >{} ;;",
            quoted(info.parent().unwrap()),
            quoted(&source),
            quoted(&info)
        ),
    );
    let run = run(&sandbox, &write(vec![le(LE, false)], true));
    let result = run.device(LE)["result"].as_str().unwrap();
    assert!(["already_exists", "failed"].contains(&result), "{result}");
    assert_eq!(read_info(&sandbox, LE), appeared);
    assert_eq!(run.one("service")["result"], "restarted");
    assert_no_leftovers(&sandbox);
}

// T-1206
#[test]
fn failed_preparation_touches_neither_files_nor_service() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    sandbox.existing(ADAPTER, CLASSIC, &old_info("BR/EDR;", None));
    let adapter = sandbox.path().join("bluetooth").join(ADAPTER);
    chmod(&adapter, 0o500);
    let before = bluetooth_tree(&sandbox);
    let run = run(
        &sandbox,
        &write(vec![classic(CLASSIC, true), le(LE, false)], true),
    );
    let after = bluetooth_tree(&sandbox);
    chmod(&adapter, 0o700);
    assert_eq!(run.code, Some(1));
    let code = run.one("prepare_failed")["code"].as_str().unwrap();
    assert!(["io", "no_space", "read_only"].contains(&code), "{code}");
    assert!(run.named("device").is_empty() && run.named("done").is_empty());
    assert!(before == after, "書き込み先が変わった");
    assert!(sandbox.calls("systemctl").is_empty());
}

// T-1207
#[test]
fn device_without_a_backup_is_not_replaced() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    let original = old_info("BR/EDR;", None);
    sandbox.existing(ADAPTER, CLASSIC, &original);
    // バックアップ先のディレクトリを作れなくする
    fs::write(sandbox.path().join("backups"), "").unwrap();
    let run = run(
        &sandbox,
        &write(vec![classic(CLASSIC, true), le(LE, false)], true),
    );
    run.assert_done();
    assert_eq!(run.device(CLASSIC)["result"], "failed");
    assert_eq!(read_info(&sandbox, CLASSIC), original);
    assert_eq!(run.device(LE)["result"], "created");
    assert_eq!(run.one("service")["result"], "restarted");
    assert_no_leftovers(&sandbox);
}

// T-1208
#[test]
fn adapter_directory_is_not_left_empty_when_nothing_was_written() {
    let sandbox = Sandbox::new();
    quiet_services(&sandbox);
    systemctl(&sandbox, "'stop bluetooth.service') exit 1 ;;");
    let run = run(&sandbox, &write(vec![le(LE, false)], true));
    assert_eq!(run.one("service")["result"], "stop_failed");
    assert!(!sandbox.path().join("bluetooth").join(ADAPTER).exists());
}
