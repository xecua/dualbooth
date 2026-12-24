//! アドレス、鍵、デバイスの型。

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Bluetooth デバイスのアドレス。表示と同じ並び（先頭が最上位のオクテット）で持つ。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BdAddr([u8; 6]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseAddrError;

impl fmt::Display for ParseAddrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid Bluetooth address")
    }
}

impl std::error::Error for ParseAddrError {}

impl BdAddr {
    pub const fn new(octets: [u8; 6]) -> Self {
        Self(octets)
    }

    pub const fn octets(&self) -> [u8; 6] {
        self.0
    }

    /// 上位 2 ビットが 11 の、変わらないランダムアドレスか。
    pub const fn is_static_random(&self) -> bool {
        self.0[0] & 0xc0 == 0xc0
    }

    /// 正規の表記（大文字のコロン区切り）だけを受け付ける。
    pub fn parse_strict(s: &str) -> Result<Self, ParseAddrError> {
        let addr: Self = s.parse()?;
        if addr.to_string() == s {
            Ok(addr)
        } else {
            Err(ParseAddrError)
        }
    }
}

impl FromStr for BdAddr {
    type Err = ParseAddrError;

    /// `0a1b2c000001`（レジストリの表記）と `0A:1B:2C:00:00:01` を受け付ける。
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = s.as_bytes();
        let step = match bytes.len() {
            12 => 2,
            17 if bytes.iter().skip(2).step_by(3).all(|&b| b == b':') => 3,
            _ => return Err(ParseAddrError),
        };
        let mut octets = [0; 6];
        for (i, octet) in octets.iter_mut().enumerate() {
            let high = hex_digit(bytes[i * step]).ok_or(ParseAddrError)?;
            let low = hex_digit(bytes[i * step + 1]).ok_or(ParseAddrError)?;
            *octet = high << 4 | low;
        }
        Ok(Self(octets))
    }
}

impl fmt::Display for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

impl fmt::Debug for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for BdAddr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for BdAddr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        // エラーに入力の断片を含めない。
        Self::parse_strict(&s).map_err(|_| de::Error::custom("invalid address"))
    }
}

pub(crate) fn hex_digit(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// 16 バイトの鍵（リンクキー、LTK、IRK）。値が表示や記録に出ないよう、`Debug` は伏せ字にする。
#[derive(Clone, PartialEq, Eq)]
pub struct Secret16([u8; 16]);

impl Secret16 {
    pub const fn new(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub(crate) fn from_slice(bytes: &[u8]) -> Option<Self> {
        bytes.try_into().ok().map(Self)
    }

    pub(crate) fn reversed(&self) -> Self {
        let mut bytes = self.0;
        bytes.reverse();
        Self(bytes)
    }

    /// 大文字の 16 進。info と、補助コマンドへ渡す要求を作るときだけに使う。
    pub(crate) fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02X}")).collect()
    }

    pub(crate) fn from_hex(s: &str) -> Option<Self> {
        let digits = s.as_bytes();
        if digits.len() != 32 {
            return None;
        }
        let mut bytes = [0; 16];
        for (byte, pair) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
            *byte = hex_digit(pair[0])? << 4 | hex_digit(pair[1])?;
        }
        Some(Self(bytes))
    }
}

impl From<[u8; 16]> for Secret16 {
    fn from(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for Secret16 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret16(**)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Classic,
    Le,
    Dual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub address: BdAddr,
    /// アドレス順。
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub address: BdAddr,
    pub name: Option<String>,
    pub kind: DeviceKind,
    /// 使える側だけが `Some`。
    pub keys: DeviceKeys,
    /// 使えない側の理由。
    pub problems: Vec<Unwritable>,
}

impl Device {
    /// Classic と BLE のうち、書き込める側が 1 つ以上あるか。
    pub fn is_writable(&self) -> bool {
        self.keys.link_key.is_some() || self.keys.le.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceKeys {
    pub link_key: Option<Secret16>,
    pub le: Option<LeKeys>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeKeys {
    pub address_type: AddressType,
    pub ltk: Secret16,
    pub enc_size: u8,
    pub ediv: u16,
    pub rand: u64,
    pub authenticated: u8,
    /// BlueZ の並び順に変換済み。
    pub irk: Option<Secret16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressType {
    Public,
    Static,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Classic,
    Le,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Unwritable {
    pub side: Side,
    pub reason: Reason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// 鍵が 16 バイトでない。
    BadKeyLength,
    /// 必要な値がないか、読める形になっていない。
    MissingValue(&'static str),
    /// アドレス種別が 0 / 1 以外。
    BadAddressType,
    /// 変わるランダムアドレスなので、BlueZ が鍵を捨てる。
    NotIdentityAddress,
    /// 鍵長が 7〜16 の範囲にない。
    BadEncSize,
}

/// BlueZ が名前に使える長さ（バイト）。これを超えると BlueZ の固定長バッファからあふれる。
pub const MAX_NAME_BYTES: usize = 248;

/// 制御文字と双方向制御文字を除き、文字の境界で 248 バイト以内に切る。残らなければ `None`。
pub fn clean_name(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.chars().filter(|&c| !is_unsafe_in_name(c)) {
        if out.len() + c.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        out.push(c);
    }
    (!out.trim().is_empty()).then_some(out)
}

fn is_unsafe_in_name(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_accepts_both_notations_and_prints_the_canonical_one() {
        let compact: BdAddr = "0a1b2c000001".parse().unwrap();
        let colons: BdAddr = "0A:1B:2C:00:00:01".parse().unwrap();
        assert_eq!(compact, colons);
        assert_eq!(compact.to_string(), "0A:1B:2C:00:00:01");
    }

    #[test]
    fn address_rejects_everything_else() {
        for s in [
            "",
            "0a1b2c00000",
            "0a1b2c0000011",
            "0a1b2c00000g",
            "0A-1B-2C-00-00-01",
            "0A:1B:2C:00:00",
            "../../etc/pas",
            "+a1b2c000001",
            "CentralIRK",
            "ああああ",
        ] {
            assert!(s.parse::<BdAddr>().is_err(), "{s}");
        }
        assert!(BdAddr::parse_strict("0a:1b:2c:00:00:01").is_err());
        assert!(BdAddr::parse_strict("0A1B2C000001").is_err());
    }

    #[test]
    fn secret_is_masked_in_debug_output() {
        let keys = DeviceKeys {
            link_key: Some(Secret16::new([0xab; 16])),
            le: None,
        };
        let shown = format!("{keys:?} {keys:#?}");
        assert!(shown.contains("Secret16(**)"));
        assert!(!shown.to_lowercase().contains("ab") && !shown.contains("171"));
    }

    #[test]
    fn name_is_cleaned_and_cut_at_a_character_boundary() {
        assert_eq!(
            clean_name("a\u{7}b\n\u{202e}c\0").as_deref(),
            Some("abc"),
            "制御文字と双方向制御文字を除く"
        );
        assert_eq!(clean_name("\u{1}\u{200f}"), None);
        assert_eq!(clean_name(&"a".repeat(300)).unwrap().len(), 248);
        // 3 バイトの文字は 82 文字（246 バイト）まで。
        assert_eq!(clean_name(&"あ".repeat(100)).unwrap(), "あ".repeat(82));
        assert_eq!(clean_name(&"🎧".repeat(70)).unwrap(), "🎧".repeat(62));
    }
}
