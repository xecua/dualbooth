//! 使用中の Bluetooth キーボードの検出。

use crate::model::{BdAddr, clean_name};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtKeyboard {
    pub name: String,
    pub address: Option<BdAddr>,
}

const KEY_ENTER: u32 = 28;
const KEY_A: u32 = 30;
const KEY_SPACE: u32 = 57;

/// `/proc/bus/input/devices` の内容から、文字を入力できる Bluetooth 機器だけを選ぶ。
///
/// ヘッドホンの操作ボタンなども入力機器として現れるので、キーの有無で見分ける。
pub fn bluetooth_keyboards(proc_input: &str) -> Vec<BtKeyboard> {
    let mut keyboards: Vec<BtKeyboard> = Vec::new();
    for block in proc_input.split("\n\n") {
        let field = |prefix: &str| block.lines().find_map(|l| l.trim().strip_prefix(prefix));
        let is_bluetooth = field("I:").is_some_and(|l| {
            l.split_whitespace()
                .any(|w| w.eq_ignore_ascii_case("Bus=0005"))
        });
        let keys = field("B: KEY=").unwrap_or_default();
        let can_type = [KEY_ENTER, KEY_A, KEY_SPACE]
            .iter()
            .all(|&key| has_key(keys, key));
        if !is_bluetooth || !can_type {
            continue;
        }
        let name = field("N: Name=").unwrap_or_default().trim_matches('"');
        let address = field("U: Uniq=").and_then(|u| u.trim().parse().ok());
        let keyboard = BtKeyboard {
            name: clean_name(name).unwrap_or_default(),
            address,
        };
        if !keyboards.contains(&keyboard) {
            keyboards.push(keyboard);
        }
    }
    keyboards
}

/// ビット列は、カーネルの `unsigned long` ごとの 16 進を上位から並べたもの。
fn has_key(bitmap: &str, key: u32) -> bool {
    let index = (key / usize::BITS) as usize;
    bitmap
        .split_whitespace()
        .rev()
        .nth(index)
        .and_then(|word| u64::from_str_radix(word, 16).ok())
        .is_some_and(|word| (word >> (key % usize::BITS)) & 1 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: &str = "\
I: Bus=0011 Vendor=0001 Product=0001 Version=ab41
N: Name=\"AT Translated Set 2 keyboard\"
U: Uniq=
B: KEY=402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe

I: Bus=0005 Vendor=05ac Product=024f Version=011b
N: Name=\"Example Keyboard\"
P: Phys=0a:1b:2c:00:00:01
U: Uniq=c0:ff:ee:00:00:04
H: Handlers=sysrq kbd leds event5
B: KEY=1000000000007 ff800000000007ff febeffdff3cfffff fffffffffffffffe

I: Bus=0005 Vendor=0000 Product=0000 Version=0000
N: Name=\"Headphones (AVRCP)\"
U: Uniq=0a:1b:2c:00:00:07
B: KEY=2fc800 145200000000 0 0

I: Bus=0005 Vendor=046d Product=b023 Version=0015
N: Name=\"Mouse\"
U: Uniq=0a:1b:2c:00:00:08
B: KEY=ffff0000 0 0 0 0
";

    #[test]
    fn finds_only_bluetooth_devices_that_can_type() {
        assert_eq!(
            bluetooth_keyboards(DEVICES),
            [BtKeyboard {
                name: "Example Keyboard".into(),
                address: Some("C0:FF:EE:00:00:04".parse().unwrap()),
            }]
        );
        assert_eq!(bluetooth_keyboards(""), []);
    }

    #[test]
    fn tolerates_missing_fields() {
        let block = "I: Bus=0005\nB: KEY=fffffffffffffffe\n";
        assert_eq!(
            bluetooth_keyboards(block),
            [BtKeyboard {
                name: String::new(),
                address: None
            }]
        );
        assert_eq!(bluetooth_keyboards("I: Bus=0005\nB: KEY=xyz\n"), []);
    }
}
