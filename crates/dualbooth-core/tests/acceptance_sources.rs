//! AC-1〜4 と、AC-12 のうち読み込みの失敗（QA 所有）。期待値は brief.md と設計書 §3.4、§5.1 による。

mod acceptance_support;

use std::fs;
use std::path::Path;

use acceptance_support::*;
use dualbooth_testkit::windows_drive;
use dualbooth_testkit::{ControlSetName, Encoding, FakeRegistry, HiveFiles, RegScope, Sandbox};

fn clean(registry: &FakeRegistry) -> HiveFiles {
    HiveFiles {
        primary: registry.hive(),
        log1: None,
        log2: None,
    }
}

fn hive_rows(registry: &FakeRegistry) -> Vec<Row> {
    let dir = Sandbox::new();
    let path = dir.path().join("SYSTEM.hiv");
    fs::write(&path, registry.hive()).unwrap();
    rows(&load_ok(&Source::SystemHive(path)))
}

fn load_reg(dir: &Path, bytes: &[u8]) -> Loaded {
    let path = dir.join("bt.reg");
    fs::write(&path, bytes).unwrap();
    load_ok(&Source::RegFile(path))
}

/// 定義したデバイスが過不足なく、正しい種別で出ること。
fn assert_lists_everything(registry: &FakeRegistry, rows: &[Row]) {
    let mut expected = Vec::new();
    for adapter in &registry.adapters {
        for (address, _) in &adapter.classic {
            expected.push((colon(adapter.address), colon(address), "Classic"));
        }
        for le in &adapter.le {
            expected.push((colon(adapter.address), colon(le.address), "Le"));
        }
    }
    expected.sort();
    let mut actual: Vec<_> = rows
        .iter()
        .map(|row| (row.adapter.clone(), row.device.clone(), row.kind))
        .collect();
    actual.sort();
    assert_eq!(actual, expected);
}

// T-101, T-102
#[test]
fn drive_is_read_regardless_of_letter_case() {
    let registry = FakeRegistry::typical();
    for upper_case in [false, true] {
        let dir = Sandbox::new();
        windows_drive(dir.path(), &clean(&registry), upper_case, None);
        let loaded = load_ok(&Source::WindowsDrive(dir.path().to_path_buf()));
        assert_lists_everything(&registry, &rows(&loaded));
        assert_eq!(rows(&loaded), hive_rows(&registry));
        assert!(stale_names(&loaded).is_empty());
    }
}

// T-102
#[test]
fn drive_is_read_with_mixed_letter_case() {
    let registry = FakeRegistry::typical();
    let dir = Sandbox::new();
    let config = dir.path().join("windows/System32/Config");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("System"), registry.hive()).unwrap();
    let loaded = load_ok(&Source::WindowsDrive(dir.path().to_path_buf()));
    assert_eq!(rows(&loaded), hive_rows(&registry));
}

// T-103
#[test]
fn drive_errors_are_distinguished() {
    let dir = Sandbox::new();
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    assert_eq!(load_err(&Source::WindowsDrive(empty)), "NotAWindowsDrive");
    assert_eq!(
        load_err(&Source::WindowsDrive(dir.path().join("missing"))),
        "NotFound"
    );
}

// T-201
#[test]
fn hive_file_lists_every_device() {
    for registry in [FakeRegistry::typical(), FakeRegistry::many()] {
        let rows = hive_rows(&registry);
        assert_lists_everything(&registry, &rows);
    }
}

// T-202
#[test]
fn devices_are_grouped_by_adapter_in_address_order() {
    let rows = hive_rows(&FakeRegistry::many());
    let adapters: Vec<_> = rows.iter().map(|row| row.adapter.clone()).collect();
    let mut sorted = adapters.clone();
    sorted.sort();
    assert_eq!(adapters, sorted);
    sorted.dedup();
    assert_eq!(sorted.len(), 2);
    assert_eq!(rows.len(), 50);
}

// T-203
#[test]
fn values_that_are_not_devices_are_ignored() {
    let mut registry = FakeRegistry::typical();
    let expected = hive_rows(&registry);
    registry.adapters[0]
        .extra
        .push(("MasterIRK".to_owned(), vec![0x5a; 16]));
    registry.adapters[0]
        .extra
        .push(("0a1b2c0000zz".to_owned(), vec![0x5a; 16]));
    assert_eq!(hive_rows(&registry), expected);
}

// T-204
#[test]
fn hive_uses_the_control_set_that_select_points_to() {
    let expected = hive_rows(&FakeRegistry::typical());
    let mut registry = FakeRegistry::typical();
    registry.control_set = 2;
    assert_eq!(hive_rows(&registry), expected);
}

// T-205
#[test]
fn same_address_in_both_kinds_is_one_device() {
    let rows = hive_rows(&FakeRegistry::dual());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, "Dual");
}

// T-301
#[test]
fn reg_file_is_read_for_every_scope_encoding_and_control_set() {
    let registry = FakeRegistry::typical();
    let full = hive_rows(&registry);
    let dir = Sandbox::new();
    for encoding in [
        || Encoding::Utf16LeBom,
        || Encoding::Utf8,
        || Encoding::Utf8Bom,
    ] {
        for root in [|| ControlSetName::Current, || ControlSetName::Numbered] {
            for scope in [|| RegScope::System, || RegScope::Parameters] {
                let loaded = load_reg(dir.path(), &registry.reg(scope(), encoding(), root()));
                assert_eq!(rows(&loaded), full);
                assert!(stale_names(&loaded).is_empty());
            }
            for scope in [|| RegScope::Keys, || RegScope::Adapter(0)] {
                let loaded = load_reg(dir.path(), &registry.reg(scope(), encoding(), root()));
                assert!(rows(&loaded).iter().all(|row| row.name.is_none()));
                let nameless: Vec<Row> = full
                    .iter()
                    .cloned()
                    .map(|mut row| {
                        row.name = None;
                        row.info = row.info.map(|info| {
                            info.lines()
                                .filter(|line| !line.starts_with("Name="))
                                .map(|line| format!("{line}\n"))
                                .collect()
                        });
                        row
                    })
                    .collect();
                assert_eq!(rows_without_names(&loaded), nameless);
            }
        }
    }
}

// T-302
#[test]
fn reg_file_of_one_adapter_contains_only_that_adapter() {
    let registry = FakeRegistry::many();
    let dir = Sandbox::new();
    let reg = registry.reg(
        RegScope::Adapter(1),
        Encoding::Utf16LeBom,
        ControlSetName::Current,
    );
    let loaded = load_reg(dir.path(), &reg);
    assert_eq!(loaded.adapters.len(), 1);
    assert_eq!(
        loaded.adapters[0].address.to_string(),
        colon(registry.adapters[1].address)
    );
}

fn keys_section(control_set: &str, link_key: &str) -> String {
    format!(
        "[HKEY_LOCAL_MACHINE\\SYSTEM\\{control_set}\\Services\\BTHPORT\\Parameters\\Keys\\0a1b2c000001]\r\n\
         \"0a1b2c001001\"=hex:{link_key}\r\n\r\n"
    )
}

const HEADER: &str = "Windows Registry Editor Version 5.00\r\n\r\n";
const KEY_A: &str = "a0,a1,a2,a3,a4,a5,a6,a7,a8,a9,aa,ab,ac,ad,ae,af";
const KEY_B: &str = "b0,b1,b2,b3,b4,b5,b6,b7,b8,b9,ba,bb,bc,bd,be,bf";

// T-303
#[test]
fn reg_file_prefers_current_control_set() {
    let dir = Sandbox::new();
    let text = format!(
        "{HEADER}{}{}",
        keys_section("ControlSet001", KEY_B),
        keys_section("CurrentControlSet", KEY_A)
    );
    let loaded = load_reg(dir.path(), text.as_bytes());
    let info = rows(&loaded)[0].info.clone().unwrap();
    assert!(info.contains("Key=A0A1A2A3A4A5A6A7A8A9AAABACADAEAF"));
}

// T-304
#[test]
fn reg_file_with_undecidable_control_sets_is_refused() {
    let dir = Sandbox::new();
    let path = dir.path().join("two.reg");
    let text = format!(
        "{HEADER}{}{}",
        keys_section("ControlSet001", KEY_A),
        keys_section("ControlSet002", KEY_B)
    );
    fs::write(&path, text).unwrap();
    assert_eq!(load_err(&Source::RegFile(path)), "AmbiguousControlSet");
}

// T-401
#[test]
fn three_kinds_of_source_produce_identical_info() {
    for registry in [
        FakeRegistry::typical(),
        FakeRegistry::dual(),
        FakeRegistry::secure_connections(),
        FakeRegistry::long_names(),
        FakeRegistry::unwritable(),
        FakeRegistry::many(),
    ] {
        let dir = Sandbox::new();
        let drive = dir.path().join("drive");
        fs::create_dir(&drive).unwrap();
        windows_drive(&drive, &clean(&registry), false, None);
        let from_drive = rows(&load_ok(&Source::WindowsDrive(drive)));
        let from_hive = hive_rows(&registry);
        let reg = registry.reg(
            RegScope::Parameters,
            Encoding::Utf16LeBom,
            ControlSetName::Current,
        );
        let from_reg = rows(&load_reg(dir.path(), &reg));
        assert!(!from_drive.is_empty());
        assert_eq!(from_drive, from_hive);
        assert_eq!(from_hive, from_reg);
    }
}

// T-1201
#[test]
fn unreadable_and_foreign_files_are_distinguished() {
    assert_not_root();
    let registry = FakeRegistry::typical();
    let dir = Sandbox::new();
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    };
    let reg = registry.reg(RegScope::Keys, Encoding::Utf8, ControlSetName::Current);

    let missing = dir.path().join("missing");
    assert_eq!(load_err(&Source::SystemHive(missing.clone())), "NotFound");
    assert_eq!(load_err(&Source::RegFile(missing)), "NotFound");

    let text = write("notes.txt", b"this is not a registry file\n");
    assert_eq!(load_err(&Source::SystemHive(text.clone())), "NotAHive");
    assert_eq!(load_err(&Source::RegFile(text)), "NotARegFile");

    // 形式の取り違え
    let as_hive = write("export.reg", &reg);
    assert_eq!(load_err(&Source::SystemHive(as_hive)), "NotAHive");
    let as_reg = write("SYSTEM.hiv", &registry.hive());
    assert_eq!(load_err(&Source::RegFile(as_reg)), "NotARegFile");

    let empty = write("empty", b"");
    assert!(["NotAHive", "Corrupt"].contains(&load_err(&Source::SystemHive(empty.clone()))));
    assert_eq!(load_err(&Source::RegFile(empty)), "NotARegFile");

    let locked = write("locked", &registry.hive());
    chmod(&locked, 0o000);
    assert_eq!(load_err(&Source::SystemHive(locked)), "PermissionDenied");
}

// T-1202
#[test]
fn truncated_hives_fail_without_panicking() {
    let hive = FakeRegistry::typical().hive();
    let dir = Sandbox::new();
    let path = dir.path().join("SYSTEM");
    for length in [4, 511, 512, 4095, 4096, 4096 + 32, 4096 + 100] {
        assert!(length < hive.len());
        fs::write(&path, &hive[..length]).unwrap();
        let name = load_err(&Source::SystemHive(path.clone()));
        assert!(
            ["NotAHive", "Corrupt"].contains(&name),
            "{length} バイトで切ったとき: {name}"
        );
    }
}

// T-1203
#[test]
fn sources_without_devices_are_reported_as_such() {
    let registry = FakeRegistry::empty();
    let dir = Sandbox::new();
    let hive = dir.path().join("SYSTEM");
    fs::write(&hive, registry.hive()).unwrap();
    assert_eq!(load_err(&Source::SystemHive(hive)), "NoBluetoothKeys");

    let reg = dir.path().join("empty.reg");
    fs::write(
        &reg,
        registry.reg(
            RegScope::System,
            Encoding::Utf16LeBom,
            ControlSetName::Current,
        ),
    )
    .unwrap();
    assert_eq!(load_err(&Source::RegFile(reg)), "NoBluetoothKeys");

    // Bluetooth と関係のない範囲を書き出した .reg
    let other = dir.path().join("other.reg");
    fs::write(
        &other,
        format!("{HEADER}[HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\Tcpip]\r\n\"A\"=dword:1\r\n"),
    )
    .unwrap();
    assert_eq!(load_err(&Source::RegFile(other)), "NoBluetoothKeys");
}

// T-1302
#[test]
fn debug_output_of_keys_is_masked() {
    let dir = Sandbox::new();
    let path = dir.path().join("SYSTEM");
    fs::write(&path, FakeRegistry::typical().hive()).unwrap();
    let loaded = load_ok(&Source::SystemHive(path));
    let mut seen = 0;
    for device in loaded.adapters.iter().flat_map(|a| &a.devices) {
        let secrets = [
            device.keys.link_key.as_ref(),
            device.keys.le.as_ref().map(|le| &le.ltk),
            device.keys.le.as_ref().and_then(|le| le.irk.as_ref()),
        ];
        for secret in secrets.into_iter().flatten() {
            assert_eq!(format!("{secret:?}"), "Secret16(**)");
            seen += 1;
        }
    }
    assert_eq!(seen, 4, "Classic 2 台、LTK 1 個、IRK 1 個を調べるはず");
}
