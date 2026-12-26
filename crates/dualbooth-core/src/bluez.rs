//! `busctl` による BlueZ への問い合わせと操作。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::command::{self, Ended};
use crate::model::{BdAddr, clean_name};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluezState {
    pub adapters: Vec<BluezAdapter>,
    pub devices: Vec<BluezDevice>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluezAdapter {
    pub address: BdAddr,
    /// `/org/bluez/hci<数字>` の形のものだけを受け付ける。
    pub path: String,
    pub powered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluezDevice {
    pub adapter: BdAddr,
    pub address: BdAddr,
    pub name: Option<String>,
    /// Paired か Bonded が真。
    pub paired: bool,
    pub connected: bool,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinuxStatus {
    NotPaired,
    Paired,
    Unknown,
}

impl BluezState {
    pub fn device(&self, adapter: BdAddr, address: BdAddr) -> Option<&BluezDevice> {
        self.devices
            .iter()
            .find(|d| d.adapter == adapter && d.address == address)
    }

    pub fn adapter(&self, address: BdAddr) -> Option<&BluezAdapter> {
        self.adapters.iter().find(|a| a.address == address)
    }

    /// この PC にないアダプターの登録は BlueZ から見えないので、「不明」とする。
    pub fn status(&self, adapter: BdAddr, address: BdAddr) -> LinuxStatus {
        match self.device(adapter, address) {
            Some(device) if device.paired => LinuxStatus::Paired,
            _ if self.adapter(adapter).is_none() => LinuxStatus::Unknown,
            _ => LinuxStatus::NotPaired,
        }
    }
}

/// 問い合わせの上限。`busctl` 自身の `--timeout` と同じ。
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
/// `Connect` は、デバイスが応答しないと長くかかる。
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);

/// `Connect` が成功しなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectError {
    /// サービスの一覧は調べられたが、PC から始める種類の接続がない。
    NoMoreProfiles,
    /// デバイスが鍵を持っていないか、合わない。
    KeyMissing,
    /// 上限までに終わらなかった。
    TimedOut,
    /// やめる指示があった。
    Cancelled,
    /// そのほか。電源が入っていない場合も含む。
    Other,
}

/// `busctl` の起動。プロセスを待つ上限は呼び出し側が決める。
#[derive(Debug, Clone)]
pub struct Busctl {
    program: PathBuf,
}

impl Busctl {
    pub fn new(program: PathBuf) -> Self {
        Self { program }
    }

    pub fn program(&self) -> &std::path::Path {
        &self.program
    }

    /// BlueZ が動いていないか、応答しなければ `None`。調べるだけでサービスを起動しない。
    pub fn state(&self, limit: Duration) -> Option<BluezState> {
        let mut command = command::isolated(&self.program);
        command.args([
            "--system",
            "--auto-start=no",
            "--timeout=5",
            "--json=short",
            "call",
            "org.bluez",
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
        ]);
        let finished = command::run(&mut command, limit, true)?;
        if !finished.status.success() {
            return None;
        }
        parse_state(&finished.stdout)
    }

    /// アダプターの電源を入れる。
    pub fn power_on(&self, adapter_path: &str, limit: Duration) -> bool {
        let mut command = command::isolated(&self.program);
        command.args([
            "--system",
            "--auto-start=no",
            "--timeout=5",
            "set-property",
            "org.bluez",
            adapter_path,
            "org.bluez.Adapter1",
            "Powered",
            "b",
            "true",
        ]);
        command::run(&mut command, limit, false).is_some_and(|f| f.status.success())
    }

    pub fn connect(&self, device_path: &str, limit: Duration) -> bool {
        let mut command = command::isolated(&self.program);
        command.args([
            "--system",
            "--auto-start=no",
            "--timeout=25",
            "call",
            "org.bluez",
            device_path,
            "org.bluez.Device1",
            "Connect",
        ]);
        command::run(&mut command, limit, false).is_some_and(|f| f.status.success())
    }

    /// 失敗の種類が分かり、途中でやめられる `connect`。
    pub fn try_connect(
        &self,
        device_path: &str,
        limit: Duration,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(), ConnectError> {
        let mut command = self.device_call("--timeout=25", device_path, "Connect");
        match command::run_until(&mut command, limit, is_cancelled) {
            Ended::Finished { status, .. } if status.success() => Ok(()),
            Ended::Finished { stderr, .. } => Err(connect_error(&stderr)),
            Ended::Cancelled => Err(ConnectError::Cancelled),
            Ended::TimedOut => Err(ConnectError::TimedOut),
            Ended::NotStarted => Err(ConnectError::Other),
        }
    }

    /// 接続を切る。応答前の `Connect` も取り消す。
    pub fn disconnect(&self, device_path: &str, limit: Duration) -> bool {
        let mut command = self.device_call("--timeout=5", device_path, "Disconnect");
        command::run(&mut command, limit, false).is_some_and(|f| f.status.success())
    }

    fn device_call(&self, timeout: &str, device_path: &str, method: &str) -> Command {
        let mut command = command::isolated(&self.program);
        command.args(["--system", "--auto-start=no", timeout]);
        command.args(["call", "org.bluez", device_path, "org.bluez.Device1"]);
        command.arg(method);
        command
    }
}

/// `busctl` は、D-Bus のエラーの文を標準エラーに出す。
fn connect_error(stderr: &[u8]) -> ConnectError {
    let message = String::from_utf8_lossy(stderr);
    if message.contains("No more profiles to connect to") {
        ConnectError::NoMoreProfiles
    } else if message.contains("connection-key-missing") {
        ConnectError::KeyMissing
    } else {
        ConnectError::Other
    }
}

/// `None` は不明（`busctl` がない、BlueZ が動いていない、応答しない）。
pub fn query_bluez() -> Option<BluezState> {
    let program = command::find_program("busctl", command::SYSTEM_PATH)?;
    Busctl::new(program).state(QUERY_TIMEOUT)
}

/// `busctl --json=short call … GetManagedObjects` の出力を読む。
pub fn parse_state(json: &[u8]) -> Option<BluezState> {
    const ADAPTER: &str = "org.bluez.Adapter1";
    const DEVICE: &str = "org.bluez.Device1";
    let root: Value = serde_json::from_slice(json).ok()?;
    let objects = root.get("data")?.get(0)?.as_object()?;

    let mut state = BluezState::default();
    let mut adapter_addresses = BTreeMap::new();
    for (path, interfaces) in objects {
        let Some(address) = address_of(interfaces, ADAPTER) else {
            continue;
        };
        if !is_adapter_path(path) {
            continue;
        }
        adapter_addresses.insert(path.as_str(), address);
        state.adapters.push(BluezAdapter {
            address,
            path: path.clone(),
            powered: flag(interfaces, ADAPTER, "Powered"),
        });
    }
    for (path, interfaces) in objects {
        let Some(address) = address_of(interfaces, DEVICE) else {
            continue;
        };
        let Some(&adapter) = device_parent(path).and_then(|p| adapter_addresses.get(p)) else {
            continue;
        };
        // 名前がないとき、BlueZ は Alias にアドレスを入れる。
        let placeholder = address.to_string().replace(':', "-");
        let name = property(interfaces, DEVICE, "Alias")
            .and_then(Value::as_str)
            .filter(|alias| *alias != placeholder)
            .or_else(|| property(interfaces, DEVICE, "Name")?.as_str());
        state.devices.push(BluezDevice {
            adapter,
            address,
            name: name.and_then(clean_name),
            paired: flag(interfaces, DEVICE, "Paired") || flag(interfaces, DEVICE, "Bonded"),
            connected: flag(interfaces, DEVICE, "Connected"),
            path: path.clone(),
        });
    }
    Some(state)
}

fn property<'a>(interfaces: &'a Value, interface: &str, name: &str) -> Option<&'a Value> {
    interfaces.get(interface)?.get(name)?.get("data")
}

fn flag(interfaces: &Value, interface: &str, name: &str) -> bool {
    property(interfaces, interface, name)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn address_of(interfaces: &Value, interface: &str) -> Option<BdAddr> {
    property(interfaces, interface, "Address")?
        .as_str()?
        .parse()
        .ok()
}

fn is_adapter_path(path: &str) -> bool {
    path.strip_prefix("/org/bluez/hci")
        .is_some_and(|n| !n.is_empty() && n.len() <= 5 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `/org/bluez/hci0/dev_0A_1B_…` の形なら、アダプターのパス。
fn device_parent(path: &str) -> Option<&str> {
    let (parent, name) = path.rsplit_once('/')?;
    let address = name.strip_prefix("dev_")?.replace('_', ":");
    BdAddr::parse_strict(&address).ok()?;
    is_adapter_path(parent).then_some(parent)
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{"type":"a{oa{sa{sv}}}","data":[{
        "/org/bluez":{"org.bluez.AgentManager1":{}},
        "/org/bluez/hci0":{"org.bluez.Adapter1":{
            "Address":{"type":"s","data":"0A:1B:2C:00:00:01"},"Powered":{"type":"b","data":true}}},
        "/org/bluez/evil;x":{"org.bluez.Adapter1":{
            "Address":{"type":"s","data":"0A:1B:2C:00:00:09"},"Powered":{"type":"b","data":true}}},
        "/org/bluez/hci0/dev_0A_1B_2C_00_00_02":{"org.bluez.Device1":{
            "Address":{"type":"s","data":"0A:1B:2C:00:00:02"},"Alias":{"type":"s","data":"My\u0007 Mouse"},
            "Paired":{"type":"b","data":false},"Bonded":{"type":"b","data":true},
            "Connected":{"type":"b","data":true}}},
        "/org/bluez/hci0/dev_0A_1B_2C_00_00_03":{"org.bluez.Device1":{
            "Address":{"type":"s","data":"0A:1B:2C:00:00:03"},
            "Alias":{"type":"s","data":"0A-1B-2C-00-00-03"},"Paired":{"type":"b","data":false}}},
        "/org/bluez/hci0/../x":{"org.bluez.Device1":{
            "Address":{"type":"s","data":"0A:1B:2C:00:00:04"}}}
    }]}"#;

    fn addr(last: u8) -> BdAddr {
        BdAddr::new([0x0a, 0x1b, 0x2c, 0, 0, last])
    }

    #[test]
    fn reads_adapters_and_devices() {
        let state = parse_state(JSON.as_bytes()).unwrap();
        assert_eq!(state.adapters.len(), 1);
        assert_eq!(state.adapters[0].path, "/org/bluez/hci0");
        assert!(state.adapters[0].powered);
        assert_eq!(state.devices.len(), 2);
        let mouse = state.device(addr(1), addr(2)).unwrap();
        assert_eq!(mouse.name.as_deref(), Some("My Mouse"));
        assert!(mouse.paired && mouse.connected);
        assert_eq!(state.device(addr(1), addr(3)).unwrap().name, None);
    }

    #[test]
    fn status_is_unknown_without_the_adapter() {
        let state = parse_state(JSON.as_bytes()).unwrap();
        assert_eq!(state.status(addr(1), addr(2)), LinuxStatus::Paired);
        assert_eq!(state.status(addr(1), addr(3)), LinuxStatus::NotPaired);
        assert_eq!(state.status(addr(1), addr(8)), LinuxStatus::NotPaired);
        assert_eq!(state.status(addr(7), addr(2)), LinuxStatus::Unknown);
    }

    #[test]
    fn unexpected_output_is_unknown() {
        for json in ["", "{}", r#"{"data":[]}"#, r#"{"data":[1]}"#, "[1,2"] {
            assert_eq!(parse_state(json.as_bytes()), None, "{json}");
        }
        let empty = parse_state(br#"{"type":"x","data":[{}]}"#).unwrap();
        assert_eq!(empty, BluezState::default());
    }
}
