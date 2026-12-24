//! 補助コマンドとの受け渡し。標準入力に JSON を 1 つ、標準出力に 1 行 1 つの JSON。

use std::fmt;

use serde::{Deserialize, Serialize, Serializer};

use crate::model::{AddressType, BdAddr, DeviceKeys, LeKeys, Secret16, clean_name};

pub const VERSION: u32 = 1;
/// 要求の大きさの上限。
pub const MAX_REQUEST_LEN: usize = 1024 * 1024;
const MAX_DEVICES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", try_from = "WireRequest")]
pub enum Request {
    Write {
        version: u32,
        restart: bool,
        devices: Vec<DeviceRequest>,
    },
    /// 再起動だけを行う。
    Restart { version: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceRequest {
    pub adapter: BdAddr,
    pub address: BdAddr,
    pub name: Option<String>,
    /// 既に登録があれば置き換える。false なら、登録があるときは書かない。
    pub replace: bool,
    #[serde(serialize_with = "option_secret_to_hex")]
    pub link_key: Option<Secret16>,
    pub le: Option<LeRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeRequest {
    pub address_type: AddressType,
    #[serde(serialize_with = "secret_to_hex")]
    pub ltk: Secret16,
    pub enc_size: u8,
    pub ediv: u16,
    /// JSON の数値の精度を避けるため、文字列で渡す。
    #[serde(serialize_with = "display")]
    pub rand: u64,
    pub authenticated: u8,
    #[serde(serialize_with = "option_secret_to_hex")]
    pub irk: Option<Secret16>,
}

impl From<&LeKeys> for LeRequest {
    fn from(le: &LeKeys) -> Self {
        Self {
            address_type: le.address_type,
            ltk: le.ltk.clone(),
            enc_size: le.enc_size,
            ediv: le.ediv,
            rand: le.rand,
            authenticated: le.authenticated,
            irk: le.irk.clone(),
        }
    }
}

impl From<&LeRequest> for LeKeys {
    fn from(le: &LeRequest) -> Self {
        Self {
            address_type: le.address_type,
            ltk: le.ltk.clone(),
            enc_size: le.enc_size,
            ediv: le.ediv,
            rand: le.rand,
            authenticated: le.authenticated,
            irk: le.irk.clone(),
        }
    }
}

impl DeviceRequest {
    pub fn new(
        adapter: BdAddr,
        address: BdAddr,
        name: Option<String>,
        replace: bool,
        keys: &DeviceKeys,
    ) -> Self {
        Self {
            adapter,
            address,
            name,
            replace,
            link_key: keys.link_key.clone(),
            le: keys.le.as_ref().map(LeRequest::from),
        }
    }

    pub fn keys(&self) -> DeviceKeys {
        DeviceKeys {
            link_key: self.link_key.clone(),
            le: self.le.as_ref().map(LeKeys::from),
        }
    }
}

fn secret_to_hex<S: Serializer>(secret: &Secret16, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&secret.to_hex())
}

fn option_secret_to_hex<S: Serializer>(
    secret: &Option<Secret16>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    secret.as_ref().map(Secret16::to_hex).serialize(serializer)
}

fn display<T: fmt::Display, S: Serializer>(value: &T, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

/// 要求の形だけを確かめた、値を検証する前の内容。鍵を含むので `Debug` を実装しない。
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum WireRequest {
    Write {
        version: u64,
        restart: bool,
        devices: Vec<WireDevice>,
    },
    Restart {
        version: u64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireDevice {
    adapter: String,
    address: String,
    name: Option<String>,
    replace: bool,
    link_key: Option<String>,
    le: Option<WireLe>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireLe {
    address_type: String,
    ltk: String,
    enc_size: u64,
    ediv: u64,
    rand: String,
    authenticated: u64,
    irk: Option<String>,
}

impl Request {
    /// 標準入力から受け取った要求を検証する。入力は信用しない。
    ///
    /// エラーには、鍵を含みうる入力の断片を含めない。
    pub fn parse(json: &[u8]) -> Result<Self, RejectCode> {
        if json.len() > MAX_REQUEST_LEN {
            return Err(RejectCode::TooLarge);
        }
        serde_json::from_slice::<WireRequest>(json)
            .map_err(|_| RejectCode::BadJson)?
            .try_into()
    }

    /// 補助コマンドの標準入力へ渡す JSON。鍵を含むので、ほかへ出さないこと。
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("要求は必ず JSON にできる")
    }
}

impl TryFrom<WireRequest> for Request {
    type Error = RejectCode;

    fn try_from(wire: WireRequest) -> Result<Self, RejectCode> {
        let check_version = |version: u64| {
            if version == u64::from(VERSION) {
                Ok(VERSION)
            } else {
                Err(RejectCode::BadValue)
            }
        };
        match wire {
            WireRequest::Restart { version } => Ok(Self::Restart {
                version: check_version(version)?,
            }),
            WireRequest::Write {
                version,
                restart,
                devices,
            } => {
                let version = check_version(version)?;
                if devices.is_empty() {
                    return Err(RejectCode::BadValue);
                }
                if devices.len() > MAX_DEVICES {
                    return Err(RejectCode::TooLarge);
                }
                let devices = devices
                    .into_iter()
                    .map(DeviceRequest::try_from)
                    .collect::<Result<Vec<_>, _>>()?;
                let mut targets: Vec<_> = devices.iter().map(|d| (d.adapter, d.address)).collect();
                targets.sort_unstable();
                if targets.windows(2).any(|w| w[0] == w[1]) {
                    return Err(RejectCode::Duplicate);
                }
                Ok(Self::Write {
                    version,
                    restart,
                    devices,
                })
            }
        }
    }
}

impl TryFrom<WireDevice> for DeviceRequest {
    type Error = RejectCode;

    fn try_from(wire: WireDevice) -> Result<Self, RejectCode> {
        const BAD: RejectCode = RejectCode::BadValue;
        let address = BdAddr::parse_strict(&wire.address).map_err(|_| BAD)?;
        if wire.link_key.is_none() && wire.le.is_none() {
            return Err(BAD);
        }
        if let Some(name) = &wire.name
            && clean_name(name).as_ref() != Some(name)
        {
            return Err(BAD);
        }
        Ok(Self {
            adapter: BdAddr::parse_strict(&wire.adapter).map_err(|_| BAD)?,
            address,
            name: wire.name,
            replace: wire.replace,
            link_key: wire.link_key.map(parse_secret).transpose()?,
            le: wire.le.map(|le| parse_le(le, address)).transpose()?,
        })
    }
}

fn parse_secret(hex: String) -> Result<Secret16, RejectCode> {
    Secret16::from_hex(&hex).ok_or(RejectCode::BadValue)
}

fn parse_le(wire: WireLe, address: BdAddr) -> Result<LeRequest, RejectCode> {
    const BAD: RejectCode = RejectCode::BadValue;
    let address_type = match wire.address_type.as_str() {
        "public" => AddressType::Public,
        "static" if address.is_static_random() => AddressType::Static,
        _ => return Err(BAD),
    };
    let rand: u64 = wire.rand.parse().map_err(|_| BAD)?;
    if rand.to_string() != wire.rand {
        return Err(BAD);
    }
    let in_range = |value: u64, min: u8, max: u8| {
        u8::try_from(value)
            .ok()
            .filter(|v| (min..=max).contains(v))
            .ok_or(BAD)
    };
    Ok(LeRequest {
        address_type,
        ltk: parse_secret(wire.ltk)?,
        enc_size: in_range(wire.enc_size, 7, 16)?,
        ediv: u16::try_from(wire.ediv).map_err(|_| BAD)?,
        rand,
        authenticated: in_range(wire.authenticated, 0, 3)?,
        irk: wire.irk.map(parse_secret).transpose()?,
    })
}

/// 補助コマンドの応答。鍵の値は含まない。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HelperEvent {
    /// 昇格に成功し、要求を待っている。
    Ready {
        version: u32,
    },
    /// 別の補助コマンドが動作中。何も書いていない。
    Busy,
    /// 検証で拒否。何も書いていない。
    Rejected {
        code: RejectCode,
    },
    /// 準備に失敗。何も書いておらず、サービスにも触れていない。
    PrepareFailed {
        code: PrepareCode,
    },
    Stage {
        name: StageName,
    },
    Device {
        adapter: BdAddr,
        address: BdAddr,
        result: DeviceResult,
        /// 置き換えたときの、元の info の写し。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        backup: Option<String>,
        /// 置き換えたときの、`Services` の扱い。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        services: Option<ServicesResult>,
    },
    Service {
        result: ServiceResult,
        /// 起動に失敗したとき、予約した起動が残っているか。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_scheduled: Option<bool>,
    },
    /// 元に戻すスクリプト。置き換えがあったときだけ。
    Restore {
        script: String,
    },
    Power {
        result: PowerResult,
    },
    Reconnect {
        address: BdAddr,
        result: ReconnectResult,
    },
    Done,
}

impl HelperEvent {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("応答は必ず JSON にできる")
    }

    pub fn parse(line: &str) -> Option<Self> {
        serde_json::from_str(line).ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectCode {
    BadJson,
    BadValue,
    Duplicate,
    TooLarge,
    UnsafePath,
}

impl fmt::Display for RejectCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadJson => "malformed request",
            Self::BadValue => "invalid value",
            Self::Duplicate => "duplicate device",
            Self::TooLarge => "request too large",
            Self::UnsafePath => "unsafe path",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepareCode {
    NoSpace,
    Io,
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageName {
    Stopping,
    Writing,
    Starting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceResult {
    Created,
    Replaced,
    AlreadyExists,
    /// 元の info はそのまま。
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServicesResult {
    Kept,
    None,
    DroppedInvalid,
    DroppedKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceResult {
    Restarted,
    /// 停止できず、何も書いていない。その後の起動は成功した。
    StopFailed,
    StartFailed,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerResult {
    Ok,
    TurnedOn,
    Timeout,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconnectResult {
    Trying,
    Connected,
    Failed,
    NotFound,
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"{"version":1,"action":"write","restart":true,"devices":[
        {"adapter":"0A:1B:2C:00:00:01","address":"C0:FF:EE:00:00:04","name":"Example Keyboard","replace":true,
         "link_key":null,
         "le":{"address_type":"static","ltk":"000102030405060708090A0B0C0D0E0F","enc_size":16,"ediv":4660,
               "rand":"1234605616436508552","authenticated":1,"irk":"1F1E1D1C1B1A19181716151413121110"}}]}"#;

    #[test]
    fn the_documented_example_round_trips() {
        let request = Request::parse(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(Request::parse(&request.to_json()).unwrap(), request);
        let a: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        let b: serde_json::Value = serde_json::from_slice(&request.to_json()).unwrap();
        assert_eq!(a, b);
        assert_eq!(serde_json::from_str::<Request>(EXAMPLE).unwrap(), request);

        let restart = br#"{"version":1,"action":"restart"}"#;
        assert_eq!(Request::parse(restart), Ok(Request::Restart { version: 1 }));
    }

    #[test]
    fn debug_output_has_no_keys() {
        let shown = format!("{:?}", Request::parse(EXAMPLE.as_bytes()).unwrap());
        assert!(!shown.contains("0001020304") && !shown.contains("1F1E1D"));
    }

    #[test]
    fn rejects_malformed_and_invalid_requests() {
        use RejectCode::{BadJson, BadValue};
        let change = |from: &str, to: &str| {
            assert!(EXAMPLE.contains(from), "{from}");
            Request::parse(EXAMPLE.replace(from, to).as_bytes()).unwrap_err()
        };
        const REPLACE: &str = "\"replace\":true";
        for (from, to, code) in [
            (
                "\"restart\":true",
                "\"restart\":true,\"path\":\"/x\"",
                BadJson,
            ),
            (REPLACE, "\"replace\":true,\"path\":\"/x\"", BadJson),
            (REPLACE, "\"replace\":true,\"replace\":false", BadJson),
            ("\"replace\":true,", "", BadJson),
            ("\"ediv\":4660", "\"ediv\":4660,\"x\":1", BadJson),
            ("\"write\"", "\"erase\"", BadJson),
            ("\"version\":1", "\"version\":2", BadValue),
            ("0A:1B:2C:00:00:01", "0a:1b:2c:00:00:01", BadValue),
            ("0A:1B:2C:00:00:01", "0A1B2C000001", BadValue),
            ("0A:1B:2C:00:00:01", "../../../etc/pass", BadValue),
            ("C0:FF:EE:00:00:04", "..", BadValue),
            ("C0:FF:EE:00:00:04", "7A:FF:EE:00:00:04", BadValue),
            ("\"static\"", "\"random\"", BadValue),
            ("\"enc_size\":16", "\"enc_size\":6", BadValue),
            ("\"enc_size\":16", "\"enc_size\":17", BadValue),
            ("\"ediv\":4660", "\"ediv\":65536", BadValue),
            ("\"authenticated\":1", "\"authenticated\":4", BadValue),
            ("1234605616436508552", "18446744073709551616", BadValue),
            ("1234605616436508552", "+1", BadValue),
            ("0E0F", "0E0", BadValue),
            ("0E0F", "0E0G", BadValue),
            ("Example Keyboard", "a\\n[LinkKey]", BadValue),
            ("Example Keyboard", "", BadValue),
        ] {
            assert_eq!(change(from, to), code, "{from} -> {to}");
        }
        let long = "a".repeat(249);
        assert_eq!(change("Example Keyboard", &long), BadValue);
        assert_eq!(
            Request::parse(br#"{"version":1,"action":"write","restart":true,"devices":[]}"#),
            Err(BadValue)
        );
        assert_eq!(Request::parse(b""), Err(BadJson));
        assert_eq!(
            Request::parse(&vec![b' '; MAX_REQUEST_LEN + 1]),
            Err(RejectCode::TooLarge)
        );
    }

    #[test]
    fn rejects_duplicates_no_keys_and_too_many_devices() {
        let device = |last: usize, keys: &str| {
            format!(
                r#"{{"adapter":"0A:1B:2C:00:00:01","address":"0A:1B:2C:00:{:02X}:{:02X}","name":null,"replace":false,{keys}}}"#,
                last >> 8,
                last & 0xff
            )
        };
        let key = r#""link_key":"000102030405060708090A0B0C0D0E0F","le":null"#;
        let request = |devices: &[String]| {
            let json = format!(
                r#"{{"version":1,"action":"write","restart":false,"devices":[{}]}}"#,
                devices.join(",")
            );
            Request::parse(json.as_bytes())
        };
        assert_eq!(
            request(&[device(1, key), device(2, key), device(1, key)]),
            Err(RejectCode::Duplicate)
        );
        assert_eq!(
            request(&[device(1, r#""link_key":null,"le":null"#)]),
            Err(RejectCode::BadValue)
        );
        let many: Vec<String> = (0..257).map(|i| device(i, key)).collect();
        assert!(request(&many[..256]).is_ok());
        assert_eq!(request(&many), Err(RejectCode::TooLarge));
    }

    #[test]
    fn events_use_the_documented_names() {
        let adapter = "0A:1B:2C:00:00:01".parse().unwrap();
        let address = "C0:FF:EE:00:00:04".parse().unwrap();
        for (event, json) in [
            (
                HelperEvent::Ready { version: 1 },
                r#"{"event":"ready","version":1}"#,
            ),
            (HelperEvent::Busy, r#"{"event":"busy"}"#),
            (
                HelperEvent::Rejected {
                    code: RejectCode::BadJson,
                },
                r#"{"event":"rejected","code":"bad_json"}"#,
            ),
            (
                HelperEvent::PrepareFailed {
                    code: PrepareCode::ReadOnly,
                },
                r#"{"event":"prepare_failed","code":"read_only"}"#,
            ),
            (
                HelperEvent::Device {
                    adapter,
                    address,
                    result: DeviceResult::Replaced,
                    backup: Some("/b".into()),
                    services: Some(ServicesResult::DroppedKind),
                },
                r#"{"event":"device","adapter":"0A:1B:2C:00:00:01","address":"C0:FF:EE:00:00:04","result":"replaced","backup":"/b","services":"dropped_kind"}"#,
            ),
            (
                HelperEvent::Service {
                    result: ServiceResult::StartFailed,
                    retry_scheduled: Some(true),
                },
                r#"{"event":"service","result":"start_failed","retry_scheduled":true}"#,
            ),
            (
                HelperEvent::Reconnect {
                    address,
                    result: ReconnectResult::NotFound,
                },
                r#"{"event":"reconnect","address":"C0:FF:EE:00:00:04","result":"not_found"}"#,
            ),
            (HelperEvent::Done, r#"{"event":"done"}"#),
        ] {
            assert_eq!(event.to_json(), json);
            assert_eq!(HelperEvent::parse(json), Some(event));
        }
        assert_eq!(HelperEvent::parse("Password:"), None);
    }
}
