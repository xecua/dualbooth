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
    check_files(&files, expected, applied, "");
}

/// ファイル指定と C ドライブの両方で読み、警告を確かめる。
#[track_caller]
fn check_files(files: &HiveFiles, expected: &[&str], applied: Option<bool>, label: &str) {
    for drive in [false, true] {
        let dir = Sandbox::new();
        let input = dir.path().join("input");
        fs::create_dir(&input).unwrap();
        let source = if drive {
            windows_drive(&input, files, false, None);
            Source::WindowsDrive(input.clone())
        } else {
            let path = input.join("SYSTEM");
            files.write_to(&path);
            Source::SystemHive(path)
        };
        let loaded = load_untouched(&input, &source);
        assert_eq!(
            stale_names(&loaded),
            expected,
            "{label}（C ドライブ: {drive}）"
        );
        assert!(!rows(&loaded).is_empty(), "警告しても一覧は読める");
        if let Some(applied) = applied {
            assert_eq!(loaded.applied_log_entries > 0, applied);
            assert_eq!(lists(&loaded, &new_device()), applied);
        }
    }
}

// T-1001: 変更は LOG1 にだけある。LOG2 は正しい形式で、適用済みのエントリだけを持つ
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

/// 先頭 512 バイトのチェックサム（最初の 508 バイトを 4 バイトずつ XOR したもの）を付け直す。
fn update_checksum(log: &mut [u8]) {
    let sum = log[..508].chunks(4).fold(0, |sum, word| {
        sum ^ u32::from_le_bytes(word.try_into().unwrap())
    });
    let sum = match sum {
        0 => 1,
        u32::MAX => u32::MAX - 1,
        sum => sum,
    };
    log[508..512].copy_from_slice(&sum.to_le_bytes());
}

type Damage = fn(Vec<u8>) -> Option<Vec<u8>>;

const HEADER_ONLY: &str = "先頭だけ正しく、エントリがない";

/// 設計書 §3.8「片方のログだけを使えない場合」のうち、警告する行。
const DAMAGES: [(&str, Damage); 5] = [
    ("ファイルがない", |_| None),
    ("512 バイト未満", |log| Some(log[..511].to_vec())),
    ("先頭のチェックサムの誤り", |mut log| {
        log[100] ^= 0xff;
        Some(log)
    }),
    ("種別が 6 以外", |mut log| {
        log[28..32].copy_from_slice(&1u32.to_le_bytes());
        update_checksum(&mut log);
        Some(log)
    }),
    (HEADER_ONLY, |log| Some(log[..512].to_vec())),
];

/// 0 バイト。それだけなら、未使用のログとみなして警告しない（仮定 10）。
const EMPTIED: (&str, Damage) = ("0 バイト", |_| Some(Vec::new()));

/// `LOG1` か `LOG2` の一方だけに `damage` を加える。
fn damaged(shape: LogShape, is_log1: bool, damage: Damage) -> HiveFiles {
    let mut files = dirty_hive(&before(), &FakeRegistry::typical(), shape);
    let log = if is_log1 {
        &mut files.log1
    } else {
        &mut files.log2
    };
    *log = damage(log.take().expect("両方のログがある形を使う"));
    files
}

fn log_name(is_log1: bool) -> &'static str {
    if is_log1 { "LOG1" } else { "LOG2" }
}

// T-1015
#[test]
fn one_unusable_log_is_reported_even_if_the_other_is_applied() {
    for (name, damage) in DAMAGES {
        for is_log1 in [true, false] {
            let files = damaged(LogShape::SplitAcrossTwo, is_log1, damage);
            let label = format!("{}: {name}", log_name(is_log1));
            check_files(&files, &["LogsIncomplete"], None, &label);
        }
    }
}

// T-1019: 正常な Windows でも片方が 0 バイトのことがある
#[test]
fn one_empty_log_alone_is_not_reported() {
    for is_log1 in [true, false] {
        let files = damaged(LogShape::SplitAcrossTwo, is_log1, EMPTIED.1);
        check_files(&files, &[], None, log_name(is_log1));
    }
    // 変更が残ったほうのログにすべてあれば、最新の内容が読める
    let files = damaged(LogShape::OneLog, false, EMPTIED.1);
    check_files(&files, &[], Some(true), "変更は LOG1 だけ");
}

// T-1020: もう片方に別の問題があれば、その理由で警告する
#[test]
fn an_empty_log_does_not_hide_a_problem_of_the_other() {
    let torn = damaged(LogShape::TornLastEntry, false, EMPTIED.1);
    check_files(&torn, &["LogsIncomplete"], None, "LOG1 が書きかけ");

    for (name, damage) in DAMAGES {
        for is_log1 in [true, false] {
            let mut files = damaged(LogShape::SplitAcrossTwo, is_log1, damage);
            if is_log1 {
                files.log2 = Some(Vec::new());
            } else {
                files.log1 = Some(Vec::new());
            }
            // 「ない」と「0 バイト」の組み合わせでは、補う記録が 1 つもない
            let expected = if name == "ファイルがない" {
                "LogsMissing"
            } else {
                "LogsIncomplete"
            };
            // 種別 1 は旧形式のログでもある
            if name == "種別が 6 以外" {
                continue;
            }
            let label = format!("{}: {name}、もう片方は 0 バイト", log_name(is_log1));
            check_files(&files, &[expected], Some(false), &label);
        }
    }

    // 残ったログが適用済みのものだけで、1 つも適用できない
    let flushed = damaged(LogShape::OneLog, true, EMPTIED.1);
    check_files(
        &flushed,
        &["LogsIncomplete"],
        Some(false),
        "適用できるエントリがない",
    );
}

// T-1016
#[test]
fn two_unusable_logs_are_reported_as_missing_only_when_absent_or_empty() {
    let absent = || None;
    let empty = || Some(Vec::new());
    let broken = || Some(vec![0x5a; 4096]);
    let primary = dirty_hive(&before(), &FakeRegistry::typical(), LogShape::Missing).primary;
    for (log1, log2, expected) in [
        (absent(), empty(), "LogsMissing"),
        (empty(), absent(), "LogsMissing"),
        (absent(), broken(), "LogsIncomplete"),
        (broken(), empty(), "LogsIncomplete"),
        (broken(), broken(), "LogsIncomplete"),
    ] {
        let files = HiveFiles {
            primary: primary.clone(),
            log1,
            log2,
        };
        check_files(&files, &[expected], Some(false), expected);
    }
}

/// 先頭にある、最初のエントリの番号（primary）。
fn primary_number(log: Option<&Vec<u8>>) -> u32 {
    let log = log.expect("両方のログがある形を使う");
    u32::from_le_bytes(log[4..8].try_into().unwrap())
}

// T-1017: 主ファイルの先頭が壊れているときは、番号の大きいログだけを使う（設計書 §3.10 の手順 4）。
// 残ったログが最新か確かめられないので、片方が 0 バイトのときも警告する
#[test]
fn an_unusable_log_is_not_silent_after_recovering_the_base_block() {
    for (name, damage) in DAMAGES.into_iter().chain([EMPTIED]) {
        for is_log1 in [true, false] {
            let intact = damaged(LogShape::BadPrimaryChecksum, is_log1, Some);
            let is_log1_used =
                primary_number(intact.log1.as_ref()) > primary_number(intact.log2.as_ref());
            // 使わないほうのログは、先頭が正しければエントリを調べない（手順 6）
            if name == HEADER_ONLY && is_log1 != is_log1_used {
                continue;
            }
            let files = damaged(LogShape::BadPrimaryChecksum, is_log1, damage);
            let dir = Sandbox::new();
            let path = dir.path().join("SYSTEM");
            files.write_to(&path);
            // 残ったログで復元できるかは、どちらが新しいかによる
            match load(&Source::SystemHive(path)) {
                Ok(loaded) => assert_eq!(
                    stale_names(&loaded),
                    ["LogsIncomplete"],
                    "{name}（LOG1: {is_log1}）"
                ),
                Err(error) => assert_eq!(error_name(&error), "Corrupt"),
            }
        }
    }
}

// T-1018
#[test]
fn unusable_logs_do_not_matter_when_the_hive_is_clean() {
    let logs = dirty_hive(
        &before(),
        &FakeRegistry::typical(),
        LogShape::SplitAcrossTwo,
    );
    for (log1, log2) in [
        (logs.log1.clone(), logs.log2.clone()),
        (None, logs.log2.clone()),
        (logs.log1.clone(), Some(Vec::new())),
        // 実機の Windows で見られた形
        (Some(Vec::new()), logs.log2.clone()),
        (Some(vec![0x5a; 4096]), None),
    ] {
        let files = HiveFiles {
            primary: FakeRegistry::typical().hive(),
            log1,
            log2,
        };
        check_files(&files, &[], None, "未反映でないハイブ");
    }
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
