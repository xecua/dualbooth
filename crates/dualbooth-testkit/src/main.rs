//! 画面を手で確かめるための sandbox を作る。
//!
//! `cargo run -p dualbooth-testkit -- <dir>`

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

use dualbooth_testkit::{
    ControlSetName, Encoding, FakeBluez, FakeBluezDevice, FakeRegistry, HiveFiles, LogShape,
    RegScope, Sandbox, dirty_hive, windows_drive,
};

const ADAPTER: &str = "0A:1B:2C:00:00:01";
const MOUSE: &str = "0A:1B:2C:00:00:02";
const HEADPHONES: &str = "0A:1B:2C:00:00:03";
const KEYBOARD: &str = "C0:FF:EE:00:00:04";
const DUAL: &str = "C0:FF:EE:00:00:05";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [dir] = &args[..] else {
        eprintln!("使い方: dualbooth-testkit <作るディレクトリ>");
        return ExitCode::from(64);
    };
    let dir = Path::new(dir);
    if dir.exists() {
        eprintln!("既にあります: {}", dir.display());
        return ExitCode::FAILURE;
    }
    create(dir);
    println!("DUALBOOTH_SANDBOX={}", dir.display());
    println!(
        "読み込めるファイルは {} にあります。",
        dir.join("input").display()
    );
    ExitCode::SUCCESS
}

/// `drive` を NTFS でマウントしたときの、`/proc/self/mountinfo` の行。
fn mountinfo(drive: &Path) -> Vec<u8> {
    let drive = drive.canonicalize().expect("作ったばかりのドライブがある");
    let mut line = b"40 29 8:3 / ".to_vec();
    for &b in drive.as_os_str().as_bytes() {
        // 区切りと紛れる文字は、カーネルと同じく 8 進で書く。
        if matches!(b, b' ' | b'\t' | b'\n' | b'\\') {
            line.extend(format!("\\{b:03o}").bytes());
        } else {
            line.push(b);
        }
    }
    line.extend(b" ro,relatime - ntfs3 /dev/sandbox ro\n");
    line
}

fn create(dir: &Path) {
    // 途中の表示も見えるよう、待ち時間は実物の 1/5 にする。
    let sandbox = Sandbox::persistent(dir, "0.2");
    // 使用中のデバイスは、登録済みでつながっている。
    let device = |address: &str, name: &str, is_in_use| FakeBluezDevice {
        adapter: ADAPTER.into(),
        address: address.into(),
        name: name.into(),
        paired: is_in_use,
        connected: is_in_use,
    };
    sandbox.bluez(&FakeBluez {
        adapters: vec![(ADAPTER.into(), true)],
        devices: vec![
            device(HEADPHONES, "My Headphones", true),
            device(KEYBOARD, "Example Keyboard", true),
            // dual.hiv を新しく書き込むと、最初の接続まで進む。
            device(DUAL, "Example Headphones", false),
        ],
        auto_enable: true,
        appear_after_polls: 3,
        connect_failures: 1,
    });
    sandbox.script("systemd-run", "exit 0");
    let info = "[General]\nName=Old\nAlias=Mine\nSupportedTechnologies=LE;\n\
        Services=00001812-0000-1000-8000-00805f9b34fb;\n";
    sandbox.existing(ADAPTER, KEYBOARD, info);
    sandbox.existing(
        ADAPTER,
        HEADPHONES,
        "[General]\nName=Old\nServices=broken;\n",
    );
    // BlueZ の問い合わせには出ないが、登録がある。
    sandbox.existing(ADAPTER, MOUSE, "[General]\nName=Hidden\n");
    let keyboard = format!(
        "I: Bus=0005 Vendor=0000 Product=0000 Version=0000\n\
         N: Name=\"Example Keyboard\"\nU: Uniq={}\nB: KEY=fffffffffffffffe\n",
        KEYBOARD.to_lowercase()
    );
    fs::write(dir.join("input-devices"), keyboard).expect("input-devices を書ける");

    let input = dir.join("input");
    fs::create_dir(&input).expect("input を作れる");
    let clean = |registry: &FakeRegistry| HiveFiles {
        primary: registry.hive(),
        log1: None,
        log2: None,
    };
    for (name, registry) in [
        ("typical", FakeRegistry::typical()),
        ("dual", FakeRegistry::dual()),
        ("unwritable", FakeRegistry::unwritable()),
        ("long", FakeRegistry::long_names()),
        ("many", FakeRegistry::many()),
        ("empty", FakeRegistry::empty()),
    ] {
        clean(&registry).write_to(&input.join(format!("{name}.hiv")));
        let reg = registry.reg(
            RegScope::Parameters,
            Encoding::Utf16LeBom,
            ControlSetName::Current,
        );
        fs::write(input.join(format!("{name}.reg")), reg).expect(".reg を書ける");
    }
    for (name, shape) in [
        ("logs-missing", LogShape::Missing),
        ("logs-torn", LogShape::TornLastEntry),
        ("logs-old", LogShape::OldFormat),
        ("logs-applied", LogShape::SplitAcrossTwo),
    ] {
        let files = dirty_hive(&FakeRegistry::dual(), &FakeRegistry::typical(), shape);
        files.write_to(&input.join(format!("{name}.hiv")));
    }
    // LOG1 を写し忘れた状態。
    let (before, after) = (FakeRegistry::dual(), FakeRegistry::typical());
    let mut files = dirty_hive(&before, &after, LogShape::SplitAcrossTwo);
    files.log1 = None;
    files.write_to(&input.join("logs-log2only.hiv"));
    // 片方が 0 バイトなだけの状態。実機の Windows でも起きる。
    let mut files = dirty_hive(&before, &after, LogShape::OneLog);
    files.log2 = Some(vec![]);
    files.write_to(&input.join("logs-one-empty.hiv"));
    let typical = clean(&FakeRegistry::typical());
    let drive = input.join("drive");
    windows_drive(&drive, &typical, false, None);
    fs::write(dir.join("mountinfo"), mountinfo(&drive)).expect("mountinfo を書ける");
    windows_drive(&input.join("hibernated"), &typical, true, Some(b"hibr"));
}
