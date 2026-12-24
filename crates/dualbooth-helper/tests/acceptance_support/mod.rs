//! 補助コマンドの受け入れテストで共有する部品（QA 所有）。
//!
//! 安全のための約束:
//! - 補助コマンドを起動する前に、一般ユーザーであることを必ず確かめる。root だと `--sandbox` が拒否され、
//!   引数なしの起動は実機の `/var/lib/bluetooth` を対象にするため。
//! - 書き込み先は `Sandbox` の一時ディレクトリだけ。
//! - `restore.sh` は、実機のパスやコマンドを含まないことを確かめてから実行する。
#![allow(dead_code, unused_imports)]

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub use dualbooth_testkit::{FakeBluez, FakeBluezDevice, Sandbox};
pub use serde_json::{Value, json};

pub const HELPER: &str = env!("CARGO_BIN_EXE_dualbooth-helper");
pub const TIMEOUT: Duration = Duration::from_secs(60);

pub const ADAPTER: &str = "0A:1B:2C:00:00:01";
pub const OTHER_ADAPTER: &str = "0A:1B:2C:00:00:02";
pub const CLASSIC: &str = "0A:1B:2C:00:10:01";
pub const CLASSIC2: &str = "0A:1B:2C:00:10:02";
pub const LE: &str = "C0:FF:EE:00:00:04";
pub const LE2: &str = "C0:FF:EE:00:00:05";

pub const LINK_KEY: &str = "A0A1A2A3A4A5A6A7A8A9AAABACADAEAF";
pub const LTK: &str = "000102030405060708090A0B0C0D0E0F";
/// BlueZ の並び順に変換済みの値
pub const IRK: &str = "1F1E1D1C1B1A19181716151413121110";
/// 元の info にある古い鍵
pub const OLD_KEY: &str = "D0D1D2D3D4D5D6D7D8D9DADBDCDDDEDF";

pub const HID: &str = "00001124-0000-1000-8000-00805f9b34fb";
pub const HOGP: &str = "00001812-0000-1000-8000-00805f9b34fb";

// ---- 要求 ----

pub fn classic(address: &str, replace: bool) -> Value {
    json!({
        "adapter": ADAPTER, "address": address, "name": "Example Headset", "replace": replace,
        "link_key": LINK_KEY, "le": null
    })
}

pub fn le_keys() -> Value {
    json!({
        "address_type": "static", "ltk": LTK, "enc_size": 16, "ediv": 4660,
        "rand": "1234605616436508552", "authenticated": 1, "irk": IRK
    })
}

pub fn le(address: &str, replace: bool) -> Value {
    json!({
        "adapter": ADAPTER, "address": address, "name": "Example Keyboard", "replace": replace,
        "link_key": null, "le": le_keys()
    })
}

pub fn dual(address: &str, replace: bool) -> Value {
    json!({
        "adapter": ADAPTER, "address": address, "name": "Example Dual", "replace": replace,
        "link_key": LINK_KEY, "le": le_keys()
    })
}

pub fn write(devices: Vec<Value>, restart: bool) -> Value {
    json!({"version": 1, "action": "write", "restart": restart, "devices": devices})
}

// ---- 期待する info（設計書 §5.1） ----

fn services_line(services: &[&str]) -> String {
    if services.is_empty() {
        String::new()
    } else {
        format!("Services={};\n", services.join(";"))
    }
}

pub fn classic_info(services: &[&str]) -> String {
    format!(
        "[General]\nName=Example Headset\nSupportedTechnologies=BR/EDR;\nTrusted=true\nBlocked=false\n{}\n\
         [LinkKey]\nKey={LINK_KEY}\nType=4\nPINLength=0\n",
        services_line(services)
    )
}

const LE_GROUPS: &str = "[LongTermKey]\nKey=000102030405060708090A0B0C0D0E0F\nAuthenticated=1\nEncSize=16\n\
                         EDiv=4660\nRand=1234605616436508552\n\n\
                         [IdentityResolvingKey]\nKey=1F1E1D1C1B1A19181716151413121110\n";

pub fn le_info(services: &[&str]) -> String {
    format!(
        "[General]\nName=Example Keyboard\nSupportedTechnologies=LE;\nAddressType=static\nTrusted=true\n\
         Blocked=false\n{}\n{LE_GROUPS}",
        services_line(services)
    )
}

pub fn dual_info(services: &[&str]) -> String {
    format!(
        "[General]\nName=Example Dual\nSupportedTechnologies=BR/EDR;LE;\nAddressType=static\nTrusted=true\n\
         Blocked=false\n{}\n[LinkKey]\nKey={LINK_KEY}\nType=4\nPINLength=0\n\n{LE_GROUPS}",
        services_line(services)
    )
}

/// 引き継いではいけない項目を多く含む、元の info。
pub fn old_info(technologies: &str, services: Option<&str>) -> String {
    let services = services.map_or(String::new(), |s| format!("Services={s}\n"));
    format!(
        "[General]\nName=Old Name\nAlias=My Alias\nClass=0x002540\nSupportedTechnologies={technologies}\n\
         Trusted=false\nBlocked=true\nWakeAllowed=true\n{services}\n\
         [LinkKey]\nKey={OLD_KEY}\nType=5\nPINLength=4\n\n\
         [DeviceID]\nSource=2\nVendor=4660\nProduct=22136\nVersion=1\n\n\
         [ConnectionParameters]\nMinInterval=6\nMaxInterval=9\nLatency=44\nTimeout=216\n"
    )
}

// ---- sandbox ----

pub fn info_path(root: &Path, adapter: &str, device: &str) -> PathBuf {
    root.join("bluetooth")
        .join(adapter)
        .join(device)
        .join("info")
}

#[track_caller]
pub fn read_info(sandbox: &Sandbox, device: &str) -> String {
    let path = info_path(sandbox.path(), ADAPTER, device);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{} を読めない: {e}", path.display()))
}

#[track_caller]
pub fn assert_info(sandbox: &Sandbox, device: &str, expected: &str) {
    assert_eq!(read_info(sandbox, device).trim_end(), expected.trim_end());
}

/// どの呼び出しにも成功を返す偽物を置く。順序は `<dir>/order` に残る。
pub fn quiet_services(sandbox: &Sandbox) {
    systemctl(sandbox, "");
    systemd_run(sandbox, "exit 0");
}

pub fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

/// `cases` は `case "$1 $2" in` の中身。当てはまらなければ成功する。
pub fn systemctl(sandbox: &Sandbox, cases: &str) {
    let order = quoted(&sandbox.path().join("order"));
    sandbox.script(
        "systemctl",
        &format!(
            "PATH=/usr/bin:/bin\nprintf 'systemctl %s\\n' \"$*\" >>{order}\n\
             case \"$1 $2\" in\n{cases}\nesac\nexit 0\n"
        ),
    );
}

pub fn systemd_run(sandbox: &Sandbox, end: &str) {
    let order = quoted(&sandbox.path().join("order"));
    sandbox.script(
        "systemd-run",
        &format!("PATH=/usr/bin:/bin\nprintf 'systemd-run %s\\n' \"$*\" >>{order}\n{end}\n"),
    );
}

/// サービスに対する操作だけ（予約の取り消しは除く）。
pub fn service_calls(sandbox: &Sandbox) -> Vec<String> {
    sandbox
        .calls("systemctl")
        .into_iter()
        .map(|call| call.trim().to_owned())
        .filter(|call| call.contains("bluetooth"))
        .collect()
}

pub fn guard_cancellations(sandbox: &Sandbox) -> Vec<String> {
    sandbox
        .calls("systemctl")
        .into_iter()
        .filter(|call| call.contains("dualbooth-guard-"))
        .collect()
}

/// パス → （種類と権限、内容）。中身が同じかどうかを比べるために使う。
pub type Tree = BTreeMap<PathBuf, (u32, Vec<u8>)>;

pub fn tree(root: &Path) -> Tree {
    let mut tree = Tree::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let content = if meta.is_symlink() {
            fs::read_link(&path)
                .unwrap()
                .into_os_string()
                .into_encoded_bytes()
        } else if meta.is_dir() {
            pending.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            Vec::new()
        } else {
            fs::read(&path).unwrap()
        };
        let name = path.strip_prefix(root).unwrap().to_path_buf();
        tree.insert(name, (meta.permissions().mode(), content));
    }
    tree
}

pub fn bluetooth_tree(sandbox: &Sandbox) -> Tree {
    tree(&sandbox.path().join("bluetooth"))
}

pub fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .permissions()
        .mode()
        & 0o7777
}

pub fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("権限を変えられない");
}

/// 作業用のファイルが書き込み先に残っていないこと。
#[track_caller]
pub fn assert_no_leftovers(sandbox: &Sandbox) {
    for path in bluetooth_tree(sandbox).keys() {
        let path = path.to_string_lossy();
        assert!(
            !path.contains("dualbooth"),
            "作業用のファイルが残った: {path}"
        );
    }
}

// ---- 起動 ----

#[track_caller]
pub fn assert_not_root() {
    let status = fs::read_to_string("/proc/self/status").expect("/proc を読めない");
    let uids = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .expect("Uid の行がない");
    assert!(
        uids.split_whitespace().all(|uid| uid != "0"),
        "補助コマンドの受け入れテストは一般ユーザーで実行する"
    );
}

pub struct Run {
    pub code: Option<i32>,
    pub events: Vec<Value>,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    pub fn named(&self, event: &str) -> Vec<&Value> {
        self.events.iter().filter(|e| e["event"] == event).collect()
    }

    #[track_caller]
    pub fn one(&self, event: &str) -> &Value {
        let found = self.named(event);
        assert_eq!(found.len(), 1, "{event} が 1 つでない: {}", self.stdout);
        found[0]
    }

    #[track_caller]
    pub fn device(&self, address: &str) -> &Value {
        self.named("device")
            .into_iter()
            .find(|e| e["address"] == address)
            .unwrap_or_else(|| panic!("{address} の結果がない: {}", self.stdout))
    }

    #[track_caller]
    pub fn assert_done(&self) {
        assert_eq!(
            self.events.last().map(|e| &e["event"]),
            Some(&json!("done")),
            "{}",
            self.stdout
        );
        assert_eq!(self.code, Some(0));
    }
}

pub fn command(args: &[&OsStr]) -> Command {
    assert_not_root();
    let mut command = Command::new(HELPER);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub fn spawn(root: &Path) -> Child {
    assert!(
        root.join("bluetooth").symlink_metadata().is_ok(),
        "sandbox でない"
    );
    command(&[OsStr::new("--sandbox"), root.as_os_str()])
        .spawn()
        .expect("補助コマンドを起動できない")
}

/// 自分が起動した子プロセスの終了を待つ。時間切れなら、その子だけを止めて失敗にする。
pub fn wait(child: &mut Child) -> ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{TIMEOUT:?} たっても終わらない");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn collect(mut stream: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        bytes
    })
}

pub fn finish(mut child: Child, input: &[u8]) -> Run {
    let stdout = collect(child.stdout.take().unwrap());
    let stderr = collect(child.stderr.take().unwrap());
    // 読まずに終わる場合は EPIPE になる
    let _ = child.stdin.take().unwrap().write_all(input);
    let code = wait(&mut child).code();
    let stdout = String::from_utf8(stdout.join().unwrap()).expect("標準出力が UTF-8 でない");
    let stderr = String::from_utf8_lossy(&stderr.join().unwrap()).into_owned();
    // 失敗時の表示に鍵を出さないよう、解釈する前に調べる
    assert_no_secrets("標準出力", &stdout);
    assert_no_secrets("標準エラー", &stderr);
    let events = stdout
        .lines()
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| panic!("JSON でない行 {line}: {e}"))
        })
        .collect();
    Run {
        code,
        events,
        stdout,
        stderr,
    }
}

pub fn run_bytes(root: &Path, input: &[u8]) -> Run {
    finish(spawn(root), input)
}

pub fn run_in(root: &Path, request: &Value) -> Run {
    run_bytes(root, request.to_string().as_bytes())
}

/// 要求を渡して最後まで待つ。どの呼び出しでも、出力に鍵がないことを確かめる（AC-13）。
pub fn run(sandbox: &Sandbox, request: &Value) -> Run {
    run_in(sandbox.path(), request)
}

#[track_caller]
pub fn assert_no_secrets(place: &str, text: &str) {
    let upper = text.to_ascii_uppercase();
    for key in [LINK_KEY, LTK, IRK, OLD_KEY] {
        // 一部だけの出力も見逃さない
        assert!(!upper.contains(&key[..16]), "{place}に鍵が出ている");
        assert!(!upper.contains(&key[16..]), "{place}に鍵が出ている");
    }
}

// ---- restore.sh ----

#[track_caller]
pub fn restore_script(run: &Run) -> PathBuf {
    PathBuf::from(
        run.one("restore")["script"]
            .as_str()
            .expect("script がない"),
    )
}

/// 実機のパスやコマンドを含むスクリプトを、実行する前に止める。
#[track_caller]
pub fn assert_sandboxed(root: &Path, script: &Path) {
    assert!(
        script.starts_with(root),
        "sandbox の外: {}",
        script.display()
    );
    let text = fs::read_to_string(script).unwrap();
    for real in ["/var/lib/bluetooth", "/var/lib/dualbooth"] {
        assert!(!text.contains(real), "{real} を含む");
    }
    // 単一引用符の中での sandbox のパス
    let inside = quoted(root);
    let inside = &inside[1..inside.len() - 1];
    for name in ["systemctl", "systemd-run", "busctl"] {
        assert!(root.join(name).exists(), "偽の {name} を置いてから実行する");
        let variable = name.replace('-', "_");
        let assignment = format!("{variable}='{inside}/{name}'");
        for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
            // 変数への代入は、偽物の絶対パスと完全に一致するものだけを認める
            if line.trim_start().starts_with(&format!("{variable}=")) {
                assert_eq!(line.trim(), assignment, "実機の {name} を呼びうる");
                continue;
            }
            for (at, _) in line.match_indices(name) {
                let before = &line[..at];
                assert!(
                    before.ends_with(&format!("{inside}/")) || before.ends_with('$'),
                    "実機の {name} を呼びうる行: {line}"
                );
            }
        }
        if text.contains(&format!("${variable}")) {
            assert!(
                text.lines().any(|line| line.trim() == assignment),
                "${variable} に偽物のパスが入っていない"
            );
        }
    }
}

/// `PATH` を空にして実行する。戻り値は（終了コード、標準出力と標準エラー）。
#[track_caller]
pub fn run_restore(root: &Path, script: &Path) -> (Option<i32>, String) {
    assert_not_root();
    assert_sandboxed(root, script);
    let mut child = Command::new("/bin/sh")
        .arg(script)
        .env_clear()
        .env("PATH", "")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = collect(child.stdout.take().unwrap());
    let stderr = collect(child.stderr.take().unwrap());
    let code = wait(&mut child).code();
    let mut text = String::from_utf8_lossy(&stdout.join().unwrap()).into_owned();
    text += &String::from_utf8_lossy(&stderr.join().unwrap());
    assert_no_secrets("restore.sh の出力", &text);
    (code, text)
}
