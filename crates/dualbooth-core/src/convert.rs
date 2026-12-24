//! レジストリの値から BlueZ の `info` への変換。

use std::fmt;
use std::str::FromStr;

use crate::model::{
    AddressType, BdAddr, DeviceKeys, LeKeys, Reason, Secret16, Side, Unwritable, clean_name,
};
use crate::registry::Values;

/// Windows の IRK を BlueZ に書くときの並び順。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrkByteOrder {
    AsIs,
    Reversed,
}

/// 仮決め。一次資料はなく、二次資料は割れている。実機で違うと分かれば、ここだけを変える。
pub const IRK_BYTE_ORDER: IrkByteOrder = IrkByteOrder::Reversed;

/// AuthReq のうち、中間者攻撃への保護を求めるビット。
const AUTH_REQ_MITM: u32 = 0x04;

/// レジストリの値から、書き込める鍵と、書き込めない側の理由を決める。
pub(crate) fn device_keys(
    address: BdAddr,
    classic: Option<&[u8]>,
    le: Option<&Values<'_>>,
) -> (DeviceKeys, Vec<Unwritable>) {
    let mut keys = DeviceKeys::default();
    let mut problems = Vec::new();
    if let Some(data) = classic {
        keys.link_key = Secret16::from_slice(data);
        if keys.link_key.is_none() {
            problems.push(Unwritable {
                side: Side::Classic,
                reason: Reason::BadKeyLength,
            });
        }
    }
    if let Some(values) = le {
        match le_keys(address, values) {
            Ok(le) => keys.le = Some(le),
            Err(reasons) => problems.extend(reasons.into_iter().map(|reason| Unwritable {
                side: Side::Le,
                reason,
            })),
        }
    }
    (keys, problems)
}

fn le_keys(address: BdAddr, values: &Values<'_>) -> Result<LeKeys, Vec<Reason>> {
    let mut reasons = Vec::new();
    let mut check = |result: Result<(), Reason>| {
        if let Err(reason) = result
            && !reasons.contains(&reason)
        {
            reasons.push(reason);
        }
    };

    let ltk = values.bytes("LTK");
    let ltk = match ltk {
        None => Err(Reason::MissingValue("LTK")),
        Some(data) => Secret16::from_slice(data).ok_or(Reason::BadKeyLength),
    };
    let rand = values.qword("ERand").ok_or(Reason::MissingValue("ERand"));
    let ediv = values
        .dword("EDIV")
        .and_then(|v| u16::try_from(v).ok())
        .ok_or(Reason::MissingValue("EDIV"));
    let address_type = match values.dword("AddressType") {
        None => Err(Reason::MissingValue("AddressType")),
        Some(0) => Ok(AddressType::Public),
        Some(1) if address.is_static_random() => Ok(AddressType::Static),
        Some(1) => Err(Reason::NotIdentityAddress),
        Some(_) => Err(Reason::BadAddressType),
    };
    let enc_size = match values.get("KeyLength").map(|_| values.dword("KeyLength")) {
        None | Some(Some(0)) => Ok(16),
        Some(Some(size @ 7..=16)) => Ok(size as u8),
        Some(_) => Err(Reason::BadEncSize),
    };
    let irk = match values.bytes("IRK") {
        // 空か、すべて 0 なら、IRK がないのと同じ。
        None => Ok(None),
        Some(data) if data.iter().all(|&b| b == 0) => Ok(None),
        // 黙って捨てると、アドレスを変えるデバイスが理由の分からないまま再接続できなくなる。
        Some(data) => Secret16::from_slice(data)
            .map(|irk| Some(irk_for_bluez(irk)))
            .ok_or(Reason::BadKeyLength),
    };

    check(ltk.as_ref().map(drop).map_err(|&r| r));
    check(rand.map(drop));
    check(ediv.map(drop));
    check(address_type.map(drop));
    check(enc_size.map(drop));
    check(irk.as_ref().map(drop).map_err(|&r| r));

    match (ltk, rand, ediv, address_type, enc_size, irk) {
        (Ok(ltk), Ok(rand), Ok(ediv), Ok(address_type), Ok(enc_size), Ok(irk)) => Ok(LeKeys {
            address_type,
            ltk,
            enc_size,
            ediv,
            rand,
            authenticated: authenticated(ediv, rand, values.dword("AuthReq")),
            irk,
        }),
        _ => Err(reasons),
    }
}

fn irk_for_bluez(irk: Secret16) -> Secret16 {
    match IRK_BYTE_ORDER {
        IrkByteOrder::AsIs => irk,
        IrkByteOrder::Reversed => irk.reversed(),
    }
}

/// `[LongTermKey] Authenticated`。0 / 1 は従来方式、2 / 3 は Secure Connections の非認証 / 認証。
fn authenticated(ediv: u16, rand: u64, auth_req: Option<u32>) -> u8 {
    let mitm = u8::from(auth_req.unwrap_or(0) & AUTH_REQ_MITM != 0);
    let secure_connections = ediv == 0 && rand == 0;
    if secure_connections { 2 + mitm } else { mitm }
}

/// info に書く、検証済みの 128 ビット UUID（小文字）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceUuid(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseUuidError;

impl fmt::Display for ParseUuidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid service UUID")
    }
}

impl std::error::Error for ParseUuidError {}

impl FromStr for ServiceUuid {
    type Err = ParseUuidError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let is_valid = s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            });
        if is_valid {
            Ok(Self(s.to_ascii_lowercase()))
        } else {
            Err(ParseUuidError)
        }
    }
}

impl ServiceUuid {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ServiceUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

const TECH_CLASSIC: &str = "BR/EDR";
const TECH_LE: &str = "LE";

/// `info` の内容を作る。鍵を含むので、書き込み先以外へ出さないこと。
pub fn render_info(name: Option<&str>, keys: &DeviceKeys, services: &[ServiceUuid]) -> String {
    let mut out = String::from("[General]\n");
    let mut line = |key: &str, value: &str| {
        out.push_str(key);
        out.push('=');
        out.push_str(value);
        out.push('\n');
    };
    if let Some(name) = name.and_then(clean_name) {
        line("Name", &escape(&name));
    }
    let mut technologies = String::new();
    if keys.link_key.is_some() {
        technologies += "BR/EDR;";
    }
    if keys.le.is_some() {
        technologies += "LE;";
    }
    line("SupportedTechnologies", &technologies);
    if let Some(le) = &keys.le {
        let address_type = match le.address_type {
            AddressType::Public => "public",
            AddressType::Static => "static",
        };
        line("AddressType", address_type);
    }
    line("Trusted", "true");
    line("Blocked", "false");
    if !services.is_empty() {
        let services: String = services.iter().map(|s| format!("{s};")).collect();
        line("Services", &services);
    }

    if let Some(key) = &keys.link_key {
        // Windows は種別を保存しない。4（非認証）は保護の強さを過大に申告しない値。
        out += &format!("\n[LinkKey]\nKey={}\nType=4\nPINLength=0\n", key.to_hex());
    }
    if let Some(le) = &keys.le {
        out += &format!(
            "\n[LongTermKey]\nKey={}\nAuthenticated={}\nEncSize={}\nEDiv={}\nRand={}\n",
            le.ltk.to_hex(),
            le.authenticated,
            le.enc_size,
            le.ediv,
            le.rand
        );
        if let Some(irk) = &le.irk {
            out += &format!("\n[IdentityResolvingKey]\nKey={}\n", irk.to_hex());
        }
    }
    out
}

/// GKeyFile の文字列の規則。制御文字は `clean_name` で除いてある。
fn escape(name: &str) -> String {
    let rest = name.trim_start_matches(' ');
    let leading = name.len() - rest.len();
    "\\s".repeat(leading) + &rest.replace('\\', "\\\\")
}

/// 元の info から引き継ぐ `Services` を決めた結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarriedServices {
    Kept(Vec<ServiceUuid>),
    /// 元の info に `Services` がない。
    None,
    /// 不正な要素があるか、多すぎるか、info を読めない。
    DroppedInvalid,
    /// 元の info にあった方式（Classic / BLE）が新しい info にないか、元の方式を読めない。
    DroppedKind,
}

impl CarriedServices {
    pub fn uuids(&self) -> &[ServiceUuid] {
        match self {
            Self::Kept(uuids) => uuids,
            _ => &[],
        }
    }
}

/// 元の info の大きさの上限。
pub const MAX_INFO_LEN: usize = 64 * 1024;
const MAX_SERVICES: usize = 128;

pub fn carried_services(old_info: &[u8], new: &DeviceKeys) -> CarriedServices {
    if old_info.len() > MAX_INFO_LEN {
        return CarriedServices::DroppedInvalid;
    }
    let Ok(text) = std::str::from_utf8(old_info) else {
        return CarriedServices::DroppedInvalid;
    };
    let Some(services) = general_value(text, "Services") else {
        return CarriedServices::None;
    };
    let items = list_items(services);
    if items.is_empty() {
        return CarriedServices::None;
    }
    if items.len() > MAX_SERVICES {
        return CarriedServices::DroppedInvalid;
    }
    let mut uuids: Vec<ServiceUuid> = Vec::with_capacity(items.len());
    for item in items {
        match item.parse() {
            Ok(uuid) if uuids.contains(&uuid) => {}
            Ok(uuid) => uuids.push(uuid),
            Err(_) => return CarriedServices::DroppedInvalid,
        }
    }

    // `Services` はどちらの方式のものか区別がない。使わない方式のものを残さない。
    let technologies = list_items(general_value(text, "SupportedTechnologies").unwrap_or(""));
    let all_remain = !technologies.is_empty()
        && technologies.iter().all(|&t| match t {
            TECH_CLASSIC => new.link_key.is_some(),
            TECH_LE => new.le.is_some(),
            _ => false,
        });
    if all_remain {
        CarriedServices::Kept(uuids)
    } else {
        CarriedServices::DroppedKind
    }
}

/// `;` で区切った要素。最後の `;` の後ろの空の要素だけを除く。
fn list_items(value: &str) -> Vec<&str> {
    if value.is_empty() {
        return Vec::new();
    }
    value
        .strip_suffix(';')
        .unwrap_or(value)
        .split(';')
        .collect()
}

/// `[General]` の値。GKeyFile と同じく、同じ項目が複数あれば最後のものを使う。
fn general_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut in_general = false;
    let mut found = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_general = line == "[General]";
        } else if in_general
            && let Some((k, v)) = line.split_once('=')
            && k.trim_end() == key
        {
            found = Some(v.trim_start());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::testing::values;

    const LTK: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    const IRK: [u8; 16] = [
        16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
    ];
    const RAND: [u8; 8] = 0x1122_3344_5566_7788u64.to_le_bytes();
    const HID: &str = "00001812-0000-1000-8000-00805f9b34fb";
    const BATTERY: &str = "0000180f-0000-1000-8000-00805f9b34fb";

    fn random_address() -> BdAddr {
        "C0:FF:EE:00:00:04".parse().unwrap()
    }

    /// 設計書の例にある値から、`change` で一部を差し替える（`None` は値なし）。
    fn le(address: BdAddr, change: &[(&str, Option<&[u8]>)]) -> (DeviceKeys, Vec<Unwritable>) {
        let defaults: [(&str, &[u8]); 7] = [
            ("LTK", &LTK),
            ("ERand", &RAND),
            ("EDIV", &[0x34, 0x12, 0, 0]),
            ("AddressType", &[1, 0, 0, 0]),
            ("KeyLength", &[16, 0, 0, 0]),
            ("AuthReq", &[45, 0, 0, 0]),
            ("IRK", &IRK),
        ];
        let items: Vec<(&str, &[u8])> = defaults
            .into_iter()
            .filter_map(|(name, data)| {
                let changed = change.iter().find(|(n, _)| *n == name);
                changed.map_or(Some(data), |(_, d)| *d).map(|d| (name, d))
            })
            .collect();
        device_keys(address, None, Some(&values(&items)))
    }

    fn le_ok(change: &[(&str, Option<&[u8]>)]) -> LeKeys {
        let (keys, problems) = le(random_address(), change);
        assert_eq!(problems, []);
        keys.le.unwrap()
    }

    fn le_reasons(address: BdAddr, change: &[(&str, Option<&[u8]>)]) -> Vec<Reason> {
        let (keys, problems) = le(address, change);
        assert!(keys.le.is_none());
        assert!(problems.iter().all(|p| p.side == Side::Le));
        problems.into_iter().map(|p| p.reason).collect()
    }

    #[test]
    fn renders_the_documented_example() {
        let (keys, _) = le(random_address(), &[]);
        assert_eq!(
            render_info(Some("Example Keyboard"), &keys, &[]),
            "[General]\n\
             Name=Example Keyboard\n\
             SupportedTechnologies=LE;\n\
             AddressType=static\n\
             Trusted=true\n\
             Blocked=false\n\
             \n\
             [LongTermKey]\n\
             Key=000102030405060708090A0B0C0D0E0F\n\
             Authenticated=1\n\
             EncSize=16\n\
             EDiv=4660\n\
             Rand=1234605616436508552\n\
             \n\
             [IdentityResolvingKey]\n\
             Key=1F1E1D1C1B1A19181716151413121110\n"
        );
    }

    #[test]
    fn renders_classic_and_dual_in_the_documented_order() {
        let (classic, problems) = device_keys(random_address(), Some(&LTK), None);
        assert_eq!(problems, []);
        assert_eq!(
            render_info(None, &classic, &[]),
            "[General]\nSupportedTechnologies=BR/EDR;\nTrusted=true\nBlocked=false\n\n\
             [LinkKey]\nKey=000102030405060708090A0B0C0D0E0F\nType=4\nPINLength=0\n"
        );
        let mut dual = le(random_address(), &[]).0;
        dual.link_key = classic.link_key;
        let services = [HID.parse().unwrap(), BATTERY.parse().unwrap()];
        let info = render_info(Some("x"), &dual, &services);
        assert!(info.contains("SupportedTechnologies=BR/EDR;LE;\nAddressType=static\n"));
        assert!(info.contains(&format!("Blocked=false\nServices={HID};{BATTERY};\n")));
        let sections: Vec<&str> = info.lines().filter(|l| l.starts_with('[')).collect();
        assert_eq!(
            sections,
            [
                "[General]",
                "[LinkKey]",
                "[LongTermKey]",
                "[IdentityResolvingKey]"
            ]
        );
    }

    #[test]
    fn name_is_escaped_for_a_key_file() {
        let (keys, _) = device_keys(random_address(), Some(&LTK), None);
        let info = render_info(Some("  a \\ b\n[LinkKey]"), &keys, &[]);
        assert!(info.contains("\nName=\\s\\sa \\\\ b[LinkKey]\n"));
        assert_eq!(info.lines().filter(|l| *l == "[LinkKey]").count(), 1);
    }

    #[test]
    fn authenticated_follows_the_table() {
        let zero: [(&str, Option<&[u8]>); 2] = [("EDIV", Some(&[0; 4])), ("ERand", Some(&[0; 8]))];
        let no_mitm = ("AuthReq", Some(&[41u8, 0, 0, 0][..]));
        let missing = ("AuthReq", None);
        assert_eq!(le_ok(&[]).authenticated, 1);
        assert_eq!(le_ok(&[no_mitm]).authenticated, 0);
        assert_eq!(le_ok(&[missing]).authenticated, 0);
        assert_eq!(le_ok(&zero).authenticated, 3);
        assert_eq!(le_ok(&[zero[0], zero[1], no_mitm]).authenticated, 2);
        assert_eq!(le_ok(&[zero[0], zero[1], missing]).authenticated, 2);
        // どちらか片方だけが 0 なら従来方式。
        assert_eq!(le_ok(&[zero[0]]).authenticated, 1);
        assert_eq!(le_ok(&[zero[1]]).authenticated, 1);
    }

    #[test]
    fn key_length_defaults_to_sixteen() {
        assert_eq!(le_ok(&[("KeyLength", None)]).enc_size, 16);
        assert_eq!(le_ok(&[("KeyLength", Some(&[0; 4]))]).enc_size, 16);
        assert_eq!(le_ok(&[("KeyLength", Some(&[7, 0, 0, 0]))]).enc_size, 7);
        for bad in [6, 17, 0xff] {
            assert_eq!(
                le_reasons(random_address(), &[("KeyLength", Some(&[bad, 0, 0, 0]))]),
                [Reason::BadEncSize]
            );
        }
    }

    #[test]
    fn irk_is_optional() {
        assert_eq!(le_ok(&[("IRK", None)]).irk, None);
        for empty in [&[][..], &[0; 16], &[0; 8]] {
            assert_eq!(le_ok(&[("IRK", Some(empty))]).irk, None);
        }
        assert_eq!(
            le_reasons(random_address(), &[("IRK", Some(&[1; 15]))]),
            [Reason::BadKeyLength]
        );
    }

    #[test]
    fn reports_why_a_side_cannot_be_written() {
        let a = random_address();
        for name in ["LTK", "ERand", "EDIV", "AddressType"] {
            assert_eq!(le_reasons(a, &[(name, None)]), [Reason::MissingValue(name)]);
        }
        assert_eq!(
            le_reasons(a, &[("LTK", Some(&[1; 15]))]),
            [Reason::BadKeyLength]
        );
        assert_eq!(
            le_reasons(a, &[("EDIV", Some(&[0x34, 0x12, 1, 0]))]),
            [Reason::MissingValue("EDIV")],
            "16 ビットに収まらない値を切り詰めない"
        );
        assert_eq!(
            le_reasons(a, &[("AddressType", Some(&[2, 0, 0, 0]))]),
            [Reason::BadAddressType]
        );
        let resolvable: BdAddr = "7A:FF:EE:00:00:04".parse().unwrap();
        assert_eq!(le_reasons(resolvable, &[]), [Reason::NotIdentityAddress]);
        let public = le(resolvable, &[("AddressType", Some(&[0; 4]))]);
        assert_eq!(
            public.0.le.unwrap().address_type,
            AddressType::Public,
            "public なら上位ビットを問わない"
        );
    }

    #[test]
    fn the_usable_side_remains() {
        let bad = values(&[("LTK", &LTK)]);
        let (keys, problems) = device_keys(random_address(), Some(&LTK), Some(&bad));
        assert!(keys.link_key.is_some() && keys.le.is_none());
        assert_eq!(problems.len(), 3);
        let (keys, problems) = device_keys(random_address(), Some(&[1; 8]), None);
        assert!(keys.link_key.is_none());
        assert_eq!(problems[0].side, Side::Classic);
    }

    fn carry(old: &str, new: &DeviceKeys) -> CarriedServices {
        carried_services(old.as_bytes(), new)
    }

    #[test]
    fn services_are_normalized_when_kept() {
        let (le, _) = le(random_address(), &[]);
        let old = format!(
            "[Other]\nServices=x;\n[General]\nSupportedTechnologies=LE;\nServices={};{HID};{BATTERY};\n",
            HID.to_uppercase()
        );
        let CarriedServices::Kept(kept) = carry(&old, &le) else {
            panic!("引き継ぐはず");
        };
        let kept: Vec<&str> = kept.iter().map(ServiceUuid::as_str).collect();
        assert_eq!(kept, [HID, BATTERY]);
    }

    #[test]
    fn services_are_dropped_as_a_whole_when_anything_is_wrong() {
        let (le, _) = le(random_address(), &[]);
        let info =
            |services: &str| format!("[General]\nSupportedTechnologies=LE;\nServices={services}\n");
        for bad in [
            format!("{HID};1812;"),
            format!("{HID};;{BATTERY};"),
            format!("{HID};{HID}\\s;"),
            format!("{};", HID.replace('-', "0")),
            format!("{HID};").repeat(129),
        ] {
            assert_eq!(carry(&info(&bad), &le), CarriedServices::DroppedInvalid);
        }
        assert!(matches!(
            carry(&info(&format!("{HID};").repeat(128)), &le),
            CarriedServices::Kept(uuids) if uuids.len() == 1
        ));
        let mut not_utf8 = info(HID).into_bytes();
        not_utf8.push(0xff);
        assert_eq!(
            carried_services(&not_utf8, &le),
            CarriedServices::DroppedInvalid
        );
        let huge = info(HID) + &"#".repeat(MAX_INFO_LEN);
        assert_eq!(carry(&huge, &le), CarriedServices::DroppedInvalid);
    }

    #[test]
    fn services_are_absent_when_the_old_info_has_none() {
        let (le, _) = le(random_address(), &[]);
        for old in [
            "",
            "[General]\nSupportedTechnologies=LE;\n",
            "[General]\nServices=\n",
        ] {
            assert_eq!(carry(old, &le), CarriedServices::None);
        }
    }

    #[test]
    fn services_follow_the_technologies() {
        let (le, _) = le(random_address(), &[]);
        let (classic, _) = device_keys(random_address(), Some(&LTK), None);
        let mut dual = le.clone();
        dual.link_key = classic.link_key.clone();
        let old = |technologies: &str| {
            format!("[General]\nSupportedTechnologies={technologies}\nServices={HID};\n")
        };
        let is_kept = |old: &str, new| matches!(carry(old, new), CarriedServices::Kept(_));
        assert!(is_kept(&old("BR/EDR;"), &classic));
        assert!(is_kept(&old("BR/EDR;"), &dual), "方式が増える場合");
        assert!(is_kept(&old("BR/EDR;LE;"), &dual));
        assert_eq!(carry(&old("BR/EDR;"), &le), CarriedServices::DroppedKind);
        assert_eq!(
            carry(&old("BR/EDR;LE;"), &classic),
            CarriedServices::DroppedKind
        );
        assert_eq!(carry(&old("UWB;"), &le), CarriedServices::DroppedKind);
        assert_eq!(carry(&old(""), &le), CarriedServices::DroppedKind);
        let missing = format!("[General]\nServices={HID};\n");
        assert_eq!(carry(&missing, &le), CarriedServices::DroppedKind);
    }
}
