//! 補助コマンドと TUI の `--sandbox` / `DUALBOOTH_SANDBOX` に渡すディレクトリ。

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const CALLS: &str = ".calls";
const BLUEZ: &str = ".bluez";

/// 一時ディレクトリ。`Drop` で消す。
pub struct Sandbox {
    path: PathBuf,
    keep: bool,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn create_dir(path: &Path) {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .expect("ディレクトリを作れる");
    // umask によらず 0700 にする。
    fs::set_permissions(path, Permissions::from_mode(0o700)).expect("権限を変えられる");
}

impl Sandbox {
    /// `bluetooth/`（0700）と `time-scale`（0.01）だけがある。
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("dualbooth-test-{}-{count}", std::process::id());
        let mut sandbox = Self::persistent(&std::env::temp_dir().join(name), "0.01");
        sandbox.keep = false;
        sandbox
    }

    /// 消さずに残す sandbox。手で動かして確かめるために使う。
    pub fn persistent(path: &Path, time_scale: &str) -> Self {
        create_dir(path);
        create_dir(&path.join("bluetooth"));
        fs::write(path.join("time-scale"), time_scale).expect("time-scale を書ける");
        Self {
            path: path.to_owned(),
            keep: true,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 既存の登録 `bluetooth/<adapter>/<device>/info` を作る。
    pub fn existing(&self, adapter: &str, device: &str, info: &str) {
        let adapter = self.path.join("bluetooth").join(adapter);
        let device = adapter.join(device);
        create_dir(&adapter);
        create_dir(&device);
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(device.join("info"))
            .and_then(|mut f| f.write_all(info.as_bytes()))
            .expect("info を書ける");
    }

    /// 偽物の外部コマンドを置く。呼び出しを記録してから `body`（sh）を実行する。
    pub fn script(&self, name: &str, body: &str) {
        let calls = self.path.join(CALLS);
        create_dir(&calls);
        let log = quote(&calls.join(name).display().to_string());
        let script = format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {log}\n{body}\n");
        // このプロセスが書き込み用に開いたままだと、並行するテストの fork と重なって
        // 「Text file busy」で起動できないことがある。書き込みは別のプロセスに任せる。
        let mut child = Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(self.path.join(name))
            .stdin(Stdio::piped())
            .spawn()
            .expect("sh を起動できる");
        let mut input = child.stdin.take().expect("標準入力がある");
        input.write_all(script.as_bytes()).expect("sh に渡せる");
        drop(input);
        assert!(child.wait().expect("sh が終わる").success());
    }

    /// 偽物が受け取った引数。1 回の呼び出しにつき 1 要素で、引数は空白でつなぐ。
    pub fn calls(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.path.join(CALLS).join(name))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// `busctl` と `systemctl` の偽物を作る。
    ///
    /// `systemctl restart` の後は、`appear_after_polls` 回目の問い合わせからオブジェクトが
    /// 現れ、すべてのデバイスは切断されている。
    pub fn bluez(&self, state: &FakeBluez) {
        let dir = self.path.join(BLUEZ);
        create_dir(&dir);
        let put = |name: &str, value: u32| {
            fs::write(dir.join(name), format!("{value}\n")).expect("状態を書ける");
        };
        put("running", 1);
        put("hidden", 0);
        put("polls", 0);
        put("failures", state.connect_failures);

        let mut objects = Vec::new();
        let mut set_power = String::new();
        let mut set_connected = String::new();
        let mut set_disconnected = String::new();
        let mut power_all = String::new();
        let mut disconnect_all = String::new();
        for (i, (address, powered)) in state.adapters.iter().enumerate() {
            put(&format!("power{i}"), u32::from(*powered));
            objects.push(format!(
                "text '\"/org/bluez/hci{i}\":{{\"org.bluez.Adapter1\":{{\"Address\":{{\"type\":\"s\",\"data\":\"{address}\"}},\"Powered\":{{\"type\":\"b\",\"data\":'\nflag power{i}\ntext '}}}}}}'\n"
            ));
            set_power += &format!("*\" /org/bluez/hci{i} \"*) put power{i} 1 ;;\n");
            power_all += &format!("put power{i} \"$1\"\n");
        }
        for (i, device) in state.devices.iter().enumerate() {
            let adapter = state
                .adapters
                .iter()
                .position(|(a, _)| *a == device.adapter)
                .expect("デバイスのアダプターが adapters にある");
            let path = format!(
                "/org/bluez/hci{adapter}/dev_{}",
                device.address.replace(':', "_")
            );
            put(&format!("connected{i}"), u32::from(device.connected));
            let head = format!(
                "\"{path}\":{{\"org.bluez.Device1\":{{\"Address\":{{\"type\":\"s\",\"data\":\"{}\"}},\"Name\":{{\"type\":\"s\",\"data\":{name}}},\"Alias\":{{\"type\":\"s\",\"data\":{name}}},\"Paired\":{{\"type\":\"b\",\"data\":{paired}}},\"Bonded\":{{\"type\":\"b\",\"data\":{paired}}},\"Connected\":{{\"type\":\"b\",\"data\":",
                device.address,
                name = json_string(&device.name),
                paired = device.paired,
            );
            objects.push(format!(
                "text {}\nflag connected{i}\ntext '}}}}}}'\n",
                quote(&head)
            ));
            set_connected += &format!("*\" {path} \"*) put connected{i} 1 ;;\n");
            set_disconnected += &format!("*\" {path} \"*) put connected{i} 0 ;;\n");
            disconnect_all += &format!("put connected{i} 0\n");
        }

        let common = format!(
            "S={}\n\
             put() {{ printf '%s\\n' \"$2\" > \"$S/$1\"; }}\n\
             get() {{ v=0; read -r v < \"$S/$1\"; }}\n\
             text() {{ printf '%s' \"$1\"; }}\n\
             flag() {{ get \"$1\"; if [ \"$v\" = 1 ]; then text true; else text false; fi; }}\n\
             power_all() {{\n{power_all}:\n}}\n\
             disconnect_all() {{\n{disconnect_all}:\n}}\n",
            quote(&dir.display().to_string())
        );
        let objects = objects.join("text ','\n");
        let appear = state.appear_after_polls;
        self.script(
            "busctl",
            &format!(
                r#"{common}
get running
[ "$v" = 1 ] || exit 1
case "$*" in
*GetManagedObjects)
get hidden
if [ "$v" = 1 ]; then
  get polls
  v=$((v + 1))
  put polls "$v"
  if [ "$v" -lt {appear} ]; then
    text '{{"type":"a{{oa{{sa{{sv}}}}}}","data":[{{}}]}}'
    exit 0
  fi
  put hidden 0
fi
text '{{"type":"a{{oa{{sa{{sv}}}}}}","data":[{{'
{objects}
text '}}]}}'
;;
*" set-property "*" Powered b true")
get hidden
[ "$v" = 0 ] || exit 1
case "$*" in
{set_power}*) exit 1 ;;
esac
;;
*" Connect")
get hidden
[ "$v" = 0 ] || exit 1
get failures
if [ "$v" -gt 0 ]; then
  put failures $((v - 1))
  exit 1
fi
case "$*" in
{set_connected}*) exit 1 ;;
esac
;;
*" Disconnect")
case "$*" in
{set_disconnected}*) exit 1 ;;
esac
;;
*) exit 1 ;;
esac"#
            ),
        );
        let power = u32::from(state.auto_enable);
        self.script(
            "systemctl",
            &format!(
                r#"{common}
get running
case "$1 $2" in
"stop bluetooth.service")
  put running 0
  power_all 0
  disconnect_all
  ;;
"start bluetooth.service" | "restart bluetooth.service")
  if [ "$1" = start ] && [ "$v" = 1 ]; then exit 0; fi
  put polls 0
  put hidden 1
  power_all {power}
  disconnect_all
  put running 1
  ;;
esac
exit 0"#
            ),
        );
    }
}

/// `Sandbox::bluez` が見せる BlueZ の状態。
#[derive(Debug, Clone, Default)]
pub struct FakeBluez {
    /// アドレス（`0A:1B:…`）と、電源が入っているか。
    pub adapters: Vec<(String, bool)>,
    pub devices: Vec<FakeBluezDevice>,
    /// 起動時にアダプターの電源が入るか。
    pub auto_enable: bool,
    /// 再起動の後、何回目の問い合わせからオブジェクトを返すか。
    pub appear_after_polls: u32,
    /// `Connect` が成功するまでに失敗する回数（全デバイスの合計）。
    pub connect_failures: u32,
}

#[derive(Debug, Clone, Default)]
pub struct FakeBluezDevice {
    pub adapter: String,
    pub address: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out += &format!("\\u{:04x}", u32::from(c)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox() -> Sandbox {
        let sandbox = Sandbox::new();
        sandbox.bluez(&FakeBluez {
            adapters: vec![("0A:1B:2C:00:00:01".into(), true)],
            devices: vec![FakeBluezDevice {
                adapter: "0A:1B:2C:00:00:01".into(),
                address: "0A:1B:2C:00:00:02".into(),
                name: "it's \"a\" \\ name".into(),
                paired: true,
                connected: true,
            }],
            auto_enable: false,
            appear_after_polls: 2,
            connect_failures: 1,
        });
        sandbox
    }

    fn run(sandbox: &Sandbox, name: &str, args: &[&str]) -> (bool, String) {
        let output = Command::new(sandbox.path().join(name))
            .args(args)
            .output()
            .unwrap();
        assert!(output.stderr.is_empty(), "{output:?}");
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }

    #[test]
    fn the_fake_bluez_follows_a_restart() {
        let sandbox = sandbox();
        let poll = || run(&sandbox, "busctl", &["GetManagedObjects"]);
        let connect = || {
            let path = "/org/bluez/hci0/dev_0A_1B_2C_00_00_02";
            run(&sandbox, "busctl", &["call", path, "x", "Connect"]).0
        };
        let connected = r#""Connected":{"type":"b","data":true}"#;
        let powered = r#""Powered":{"type":"b","data":true}"#;
        let (ok, json) = poll();
        assert!(ok && json.contains(connected) && json.contains(powered));
        assert!(json.contains(r#""it's \"a\" \\ name""#), "{json}");

        assert!(run(&sandbox, "systemctl", &["stop", "bluetooth.service"]).0);
        assert!(!poll().0, "止まっている間は応答しない");
        assert!(run(&sandbox, "systemctl", &["restart", "bluetooth.service"]).0);
        assert!(!connect(), "まだ現れていない");
        assert!(poll().1.ends_with("[{}]}"));
        let (_, json) = poll();
        assert!(json.contains("hci0") && !json.contains(powered) && !json.contains(connected));

        let args = [
            "--system",
            "set-property",
            "org.bluez",
            "/org/bluez/hci0",
            "org.bluez.Adapter1",
            "Powered",
            "b",
            "true",
        ];
        assert!(run(&sandbox, "busctl", &args).0);
        assert!(!connect() && connect(), "1 回失敗してから成功する");
        let (_, json) = poll();
        assert!(json.contains(connected) && json.contains(powered));
        let path = "/org/bluez/hci0/dev_0A_1B_2C_00_00_02";
        assert!(run(&sandbox, "busctl", &["call", path, "x", "Disconnect"]).0);
        assert!(!poll().1.contains(connected));
        assert_eq!(
            sandbox.calls("systemctl"),
            ["stop bluetooth.service", "restart bluetooth.service"]
        );
        assert_eq!(sandbox.calls("elevate"), [] as [&str; 0]);
    }

    #[test]
    fn the_directory_is_removed_on_drop() {
        let sandbox = Sandbox::new();
        let path = sandbox.path().to_owned();
        assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
        drop(sandbox);
        assert!(!path.exists());
    }
}
