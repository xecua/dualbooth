//! ハイブと .reg に共通するキーの木と、そこからの接続情報の抽出。

use std::collections::BTreeMap;

use crate::convert;
use crate::model::{Adapter, BdAddr, Device, DeviceKind, clean_name};
use crate::source::LoadError;

pub(crate) const REG_SZ: u32 = 1;
pub(crate) const REG_BINARY: u32 = 3;
pub(crate) const REG_DWORD: u32 = 4;

/// たどるキーの深さの上限。
pub(crate) const MAX_DEPTH: usize = 32;

/// 値。データは秘密情報を含みうるので `Debug` を実装しない。
pub(crate) struct Value<'a> {
    pub name: String,
    pub kind: u32,
    pub data: &'a [u8],
}

/// 読み取り専用のキーの木。
pub(crate) trait Tree {
    type Key: Clone;

    fn subkeys(&self, key: &Self::Key) -> Result<Vec<(String, Self::Key)>, LoadError>;
    fn values(&self, key: &Self::Key) -> Result<Vec<Value<'_>>, LoadError>;

    /// 名前の大文字・小文字は区別しない。
    fn subkey(&self, key: &Self::Key, name: &str) -> Result<Option<Self::Key>, LoadError> {
        Ok(self
            .subkeys(key)?
            .into_iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, k)| k))
    }

    fn descend(&self, key: &Self::Key, path: &[&str]) -> Result<Option<Self::Key>, LoadError> {
        let mut key = key.clone();
        for name in path {
            match self.subkey(&key, name)? {
                Some(k) => key = k,
                None => return Ok(None),
            }
        }
        Ok(Some(key))
    }
}

/// 1 つのキーの値を、名前の大文字・小文字を区別せずに引く。
pub(crate) struct Values<'a>(Vec<Value<'a>>);

impl<'a> Values<'a> {
    pub fn get(&self, name: &str) -> Option<&Value<'a>> {
        self.0.iter().find(|v| v.name.eq_ignore_ascii_case(name))
    }

    pub fn bytes(&self, name: &str) -> Option<&'a [u8]> {
        self.get(name).map(|v| v.data)
    }

    pub fn dword(&self, name: &str) -> Option<u32> {
        self.bytes(name)?.try_into().ok().map(u32::from_le_bytes)
    }

    pub fn qword(&self, name: &str) -> Option<u64> {
        self.bytes(name)?.try_into().ok().map(u64::from_le_bytes)
    }
}

pub(crate) const PARAMETERS_PATH: [&str; 3] = ["Services", "BTHPORT", "Parameters"];

/// 制御セットのキーから、アダプターとデバイスの一覧を作る。
pub(crate) fn extract<T: Tree>(tree: &T, control_set: &T::Key) -> Result<Vec<Adapter>, LoadError> {
    let parameters = tree
        .descend(control_set, &PARAMETERS_PATH)?
        .ok_or(LoadError::NoBluetoothKeys)?;
    let keys = tree
        .subkey(&parameters, "Keys")?
        .ok_or(LoadError::NoBluetoothKeys)?;
    let names = device_names(tree, &parameters)?;

    let mut adapters: BTreeMap<BdAddr, Vec<Device>> = BTreeMap::new();
    for (name, key) in tree.subkeys(&keys)? {
        let Some(address) = registry_address(&name) else {
            continue;
        };
        let devices = adapter_devices(tree, &key, &names)?;
        // デバイスのないアダプターには選ぶものがないので、一覧に出さない。
        if !devices.is_empty() {
            adapters.insert(address, devices);
        }
    }
    if adapters.is_empty() {
        return Err(LoadError::NoBluetoothKeys);
    }
    Ok(adapters
        .into_iter()
        .map(|(address, devices)| Adapter { address, devices })
        .collect())
}

/// レジストリのキー名と値の名前では、12 桁の 16 進だけがアドレス。
fn registry_address(name: &str) -> Option<BdAddr> {
    if name.len() == 12 {
        name.parse().ok()
    } else {
        None
    }
}

fn adapter_devices<T: Tree>(
    tree: &T,
    adapter: &T::Key,
    names: &BTreeMap<BdAddr, String>,
) -> Result<Vec<Device>, LoadError> {
    let values = tree.values(adapter)?;
    let classic: BTreeMap<BdAddr, &[u8]> = values
        .iter()
        .filter_map(|v| Some((registry_address(&v.name)?, v.data)))
        .collect();
    let mut le = BTreeMap::new();
    for (name, key) in tree.subkeys(adapter)? {
        if let Some(address) = registry_address(&name) {
            le.insert(address, Values(tree.values(&key)?));
        }
    }

    let mut addresses: Vec<BdAddr> = classic.keys().chain(le.keys()).copied().collect();
    addresses.sort_unstable();
    addresses.dedup();
    Ok(addresses
        .into_iter()
        .map(|address| {
            let classic = classic.get(&address).copied();
            let le = le.get(&address);
            let (keys, problems) = convert::device_keys(address, classic, le);
            Device {
                address,
                name: names.get(&address).cloned(),
                kind: match (classic.is_some(), le.is_some()) {
                    (true, true) => DeviceKind::Dual,
                    (false, true) => DeviceKind::Le,
                    _ => DeviceKind::Classic,
                },
                keys,
                problems,
            }
        })
        .collect())
}

fn device_names<T: Tree>(
    tree: &T,
    parameters: &T::Key,
) -> Result<BTreeMap<BdAddr, String>, LoadError> {
    let mut names = BTreeMap::new();
    let Some(devices) = tree.subkey(parameters, "Devices")? else {
        return Ok(names);
    };
    for (key_name, key) in tree.subkeys(&devices)? {
        let Some(address) = registry_address(&key_name) else {
            continue;
        };
        let values = Values(tree.values(&key)?);
        if let Some(name) = values.get("Name").and_then(decode_name) {
            names.insert(address, name);
        }
    }
    Ok(names)
}

/// REG_BINARY は NUL 終端の UTF-8、REG_SZ は UTF-16LE。
fn decode_name(value: &Value<'_>) -> Option<String> {
    let text = if value.kind == REG_SZ {
        decode_utf16le(value.data)
            .split('\0')
            .next()
            .unwrap_or_default()
            .to_owned()
    } else {
        let end = value.data.iter().position(|&b| b == 0);
        String::from_utf8_lossy(&value.data[..end.unwrap_or(value.data.len())]).into_owned()
    };
    clean_name(&text)
}

/// 対になっていないサロゲートは置き換える。端数の 1 バイトは捨てる。
pub(crate) fn decode_utf16le(bytes: &[u8]) -> String {
    let units = bytes.as_chunks::<2>().0.iter().copied();
    char::decode_utf16(units.map(u16::from_le_bytes))
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

#[cfg(test)]
pub(crate) mod testing {
    use super::{REG_BINARY, Value, Values};

    pub(crate) fn values<'a>(items: &[(&str, &'a [u8])]) -> Values<'a> {
        Values(
            items
                .iter()
                .map(|(name, data)| Value {
                    name: (*name).to_owned(),
                    kind: REG_BINARY,
                    data,
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(kind: u32, data: &[u8]) -> Option<String> {
        decode_name(&Value {
            name: "Name".into(),
            kind,
            data,
        })
    }

    #[test]
    fn names_are_utf8_in_binary_and_utf16_in_strings() {
        assert_eq!(
            name(REG_BINARY, "マウス\0ごみ".as_bytes()).unwrap(),
            "マウス"
        );
        let wide: Vec<u8> = "マウス\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(name(REG_SZ, &wide).unwrap(), "マウス");
        assert_eq!(name(REG_BINARY, b"\0"), None);
        assert_eq!(name(REG_BINARY, b"A\xffB\0").unwrap(), "A\u{fffd}B");
    }

    #[test]
    fn only_twelve_hex_digits_are_addresses() {
        assert!(registry_address("0a1b2c000001").is_some());
        for s in [
            "CentralIRK",
            "MasterIRK",
            "0A:1B:2C:00:00:01",
            "centralirkst",
        ] {
            assert!(registry_address(s).is_none(), "{s}");
        }
    }
}
