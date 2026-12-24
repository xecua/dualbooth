//! AC-10: トランザクションログの適用と、最新でない可能性の検出（QA 所有）。期待値は設計書 §3.8、§3.10 による。

mod acceptance_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use acceptance_support::*;
use dualbooth_testkit::{
    ControlSetName, Encoding, FakeRegistry, HiveFiles, LogShape, RegScope, Sandbox, dirty_hive,
    windows_drive,
};

/// BLE デバイスのペアリングがログにだけある状態。
fn before() -> FakeRegistry {
    let mut registry = FakeRegistry::typical();
    registry.adapters[0].le.clear();
    registry
}

fn new_device() -> String {
    colon(FakeRegistry::typical().adapters[0].le[0].address)
}

fn lists(loaded: &Loaded, device: &str) -> bool {
    rows(loaded).iter().any(|row| row.device == device)
}

/// 入力の内容と更新日時。
fn fingerprint(dir: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                files.push((path.clone(), fs::read(&path).unwrap(), modified));
            }
        }
    }
    files.sort();
    files
}

/// 読み込みの前後で、入力が 1 バイトも変わらず、ファイルも増えないことを合わせて確かめる。
#[track_caller]
fn load_untouched(dir: &Path, source: &Source) -> Loaded {
    let before = fingerprint(dir);
    let loaded = load_ok(source);
    assert!(before == fingerprint(dir), "入力ファイルが変わった");
    loaded
}

#[track_caller]
fn check(shape: LogShape, expected: &[&str], applied: Option<bool>) {
    let files = dirty_hive(&before(), &FakeRegistry::typical(), shape);
    for drive in [false, true] {
        let dir = Sandbox::new();
        let input = dir.path().join("input");
        fs::create_dir(&input).unwrap();
        let source = if drive {
            windows_drive(&input, &files, false, None);
            Source::WindowsDrive(input.clone())
        } else {
            let path = input.join("SYSTEM");
            files.write_to(&path);
            Source::SystemHive(path)
        };
        let loaded = load_untouched(&input, &source);
        assert_eq!(stale_names(&loaded), expected);
        if let Some(applied) = applied {
            assert_eq!(loaded.applied_log_entries > 0, applied);
            assert_eq!(lists(&loaded, &new_device()), applied);
        }
    }
}

// T-1001
#[test]
fn one_log_is_applied() {
    check(LogShape::OneLog, &[], Some(true));
}

// T-1002
#[test]
fn entries_split_across_two_logs_are_applied() {
    check(LogShape::SplitAcrossTwo, &[], Some(true));
}

// T-1003
#[test]
fn already_applied_entries_do_not_cause_a_warning() {
    check(LogShape::WithOldEntries, &[], Some(true));
}

// T-1004
#[test]
fn primary_with_bad_checksum_is_recovered_from_the_log() {
    check(LogShape::BadPrimaryChecksum, &[], Some(true));
}

// T-1005
#[test]
fn missing_or_empty_logs_are_reported() {
    check(LogShape::Missing, &["LogsMissing"], Some(false));
    check(LogShape::Empty, &["LogsMissing"], Some(false));
}

// T-1006
#[test]
fn torn_or_skipped_entries_are_reported() {
    check(LogShape::TornLastEntry, &["LogsIncomplete"], None);
    check(LogShape::Gap, &["LogsIncomplete"], None);
}

// T-1007
#[test]
fn old_log_format_is_reported() {
    check(LogShape::OldFormat, &["LogFormatUnsupported"], Some(false));
}

// T-1008
#[test]
fn log_files_are_found_regardless_of_letter_case() {
    let files = dirty_hive(
        &before(),
        &FakeRegistry::typical(),
        LogShape::SplitAcrossTwo,
    );
    let dir = Sandbox::new();
    let path = dir.path().join("system");
    fs::write(&path, &files.primary).unwrap();
    fs::write(dir.path().join("SYSTEM.log1"), files.log1.as_ref().unwrap()).unwrap();
    fs::write(dir.path().join("system.LOG2"), files.log2.as_ref().unwrap()).unwrap();
    let loaded = load_ok(&Source::SystemHive(path));
    assert!(stale_names(&loaded).is_empty());
    assert!(lists(&loaded, &new_device()));
}

fn clean() -> HiveFiles {
    HiveFiles {
        primary: FakeRegistry::typical().hive(),
        log1: None,
        log2: None,
    }
}

// T-1009
#[test]
fn hibernation_is_reported_for_drives_and_files_inside_them() {
    for signature in [b"hibr", b"HIBR"] {
        let dir = Sandbox::new();
        let root = dir.path().join("c");
        fs::create_dir(&root).unwrap();
        let mut image = signature.to_vec();
        image.resize(8192, 0);
        windows_drive(&root, &clean(), false, Some(&image));
        let loaded = load_untouched(&root, &Source::WindowsDrive(root.clone()));
        assert_eq!(stale_names(&loaded), ["Hibernated"]);
        assert!(!rows(&loaded).is_empty(), "警告しても一覧は読める");
        let file = root.join("Windows/System32/config/SYSTEM");
        assert_eq!(
            stale_names(&load_ok(&Source::SystemHive(file))),
            ["Hibernated"]
        );
    }
}

// T-1010
#[test]
fn resumed_or_absent_hiberfil_is_not_reported() {
    for image in [None, Some(vec![0u8; 4096]), Some(b"wake".to_vec())] {
        let dir = Sandbox::new();
        windows_drive(dir.path(), &clean(), false, image.as_deref());
        let loaded = load_ok(&Source::WindowsDrive(dir.path().to_path_buf()));
        assert!(stale_names(&loaded).is_empty());
    }
}

// T-1011
#[test]
fn unreadable_hiberfil_is_reported_as_unknown() {
    assert_not_root();
    let dir = Sandbox::new();
    windows_drive(dir.path(), &clean(), false, Some(b"hibr"));
    let hiberfil = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("hiberfil.sys"))
        })
        .expect("hiberfil.sys がない");
    chmod(&hiberfil, 0o000);
    let loaded = load_ok(&Source::WindowsDrive(dir.path().to_path_buf()));
    assert_eq!(stale_names(&loaded), ["HibernationUnknown"]);
}

// T-1012
#[test]
fn saved_hives_and_reg_files_are_not_reported() {
    let registry = FakeRegistry::typical();
    let dir = Sandbox::new();
    let hive = dir.path().join("SYSTEM.hiv");
    fs::write(&hive, registry.hive()).unwrap();
    let reg = dir.path().join("bt.reg");
    fs::write(
        &reg,
        registry.reg(
            RegScope::Parameters,
            Encoding::Utf16LeBom,
            ControlSetName::Current,
        ),
    )
    .unwrap();
    for source in [Source::SystemHive(hive), Source::RegFile(reg)] {
        let loaded = load_ok(&source);
        assert!(stale_names(&loaded).is_empty());
        assert_eq!(loaded.applied_log_entries, 0);
    }
}
