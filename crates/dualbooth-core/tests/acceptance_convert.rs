//! AC-9: レジストリから info への変換（QA 所有）。
//! 入力は手書きの .reg、期待値は設計書 §3.3 と §5.1 から書き起こした文字列。testkit の変換には頼らない。
//! IRK は逆順の期待値を直接書く。`IRK_BYTE_ORDER` を切り替えたら、このファイルの失敗で気付ける。

mod acceptance_support;

use std::fs;

use acceptance_support::*;
use dualbooth_testkit::Sandbox;

const ADAPTER: &str = "0a1b2c000001";
const CLASSIC: &str = "0a1b2c001001";
const LE: &str = "c0ffee000004";

const LINK_KEY: &str = "a0,a1,a2,a3,a4,a5,a6,a7,a8,a9,aa,ab,ac,ad,ae,af";
const LTK: &str = "00,01,02,03,04,05,06,07,08,09,0a,0b,0c,0d,0e,0f";
const IRK: &str = "10,11,12,13,14,15,16,17,18,19,1a,1b,1c,1d,1e,1f";
/// 0x1122334455667788 のリトルエンディアン
const ERAND: &str = "88,77,66,55,44,33,22,11";
const ZERO_RAND: &str = "00,00,00,00,00,00,00,00";

#[derive(Clone)]
struct Le {
    ltk: Option<String>,
    key_length: Option<u32>,
    erand: Option<String>,
    ediv: Option<u32>,
    irk: Option<String>,
    address_type: Option<u32>,
    auth_req: Option<u32>,
}

/// 設計書 §5.1 の例
fn example() -> Le {
    Le {
        ltk: Some(LTK.to_owned()),
        key_length: Some(16),
        erand: Some(ERAND.to_owned()),
        ediv: Some(0x1234),
        irk: Some(IRK.to_owned()),
        address_type: Some(1),
        auth_req: Some(45),
    }
}

#[derive(Default)]
struct Reg {
    classic: Vec<(&'static str, String)>,
    le: Vec<(&'static str, Le)>,
    names: Vec<(&'static str, Vec<u8>)>,
}

impl Reg {
    fn text(&self) -> String {
        const ROOT: &str =
            "HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\BTHPORT\\Parameters";
        let mut text = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
        for (address, name) in &self.names {
            let hex: Vec<String> = name.iter().map(|b| format!("{b:02x}")).collect();
            text += &format!(
                "[{ROOT}\\Devices\\{address}]\r\n\"Name\"=hex:{}\r\n\r\n",
                hex.join(",")
            );
        }
        text += &format!("[{ROOT}\\Keys\\{ADAPTER}]\r\n");
        for (address, key) in &self.classic {
            text += &format!("\"{address}\"=hex:{key}\r\n");
        }
        text += "\r\n";
        for (address, le) in &self.le {
            text += &format!("[{ROOT}\\Keys\\{ADAPTER}\\{address}]\r\n");
            let mut dword = |name: &str, value: Option<u32>| {
                if let Some(value) = value {
                    text += &format!("\"{name}\"=dword:{value:08x}\r\n");
                }
            };
            dword("KeyLength", le.key_length);
            dword("EDIV", le.ediv);
            dword("AddressType", le.address_type);
            dword("AuthReq", le.auth_req);
            if let Some(ltk) = &le.ltk {
                text += &format!("\"LTK\"=hex:{ltk}\r\n");
            }
            if let Some(erand) = &le.erand {
                text += &format!("\"ERand\"=hex(b):{erand}\r\n");
            }
            if let Some(irk) = &le.irk {
                text += &format!("\"IRK\"=hex:{irk}\r\n");
            }
            text += "\r\n";
        }
        text
    }

    #[track_caller]
    fn devices(&self) -> Vec<Device> {
        let dir = Sandbox::new();
        let path = dir.path().join("bt.reg");
        fs::write(&path, self.text()).unwrap();
        let mut adapters = load_ok(&Source::RegFile(path)).adapters;
        assert_eq!(adapters.len(), 1);
        adapters.remove(0).devices
    }

    #[track_caller]
    fn device(&self) -> Device {
        let mut devices = self.devices();
        assert_eq!(devices.len(), 1);
        devices.remove(0)
    }
}

#[track_caller]
fn le_device(le: Le) -> Device {
    le_device_at(LE, le)
}

#[track_caller]
fn le_device_at(address: &'static str, le: Le) -> Device {
    Reg {
        le: vec![(address, le)],
        ..Reg::default()
    }
    .device()
}

#[track_caller]
fn info(device: &Device) -> String {
    assert!(device.is_writable(), "書き込めるはずのデバイス");
    render_info(device.name.as_deref(), &device.keys, &[])
}

/// `[section]` の中の `key` の値。
fn value(info: &str, section: &str, key: &str) -> Option<String> {
    let mut current = "";
    for line in info.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = name;
        } else if current == section
            && let Some((k, v)) = line.split_once('=')
            && k == key
        {
            return Some(v.to_owned());
        }
    }
    None
}

fn named(name: &str) -> Vec<u8> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn is_side(problem: &Unwritable, side: &str) -> bool {
    match problem.side {
        Side::Classic => side == "Classic",
        Side::Le => side == "Le",
    }
}

fn reason_name(problem: &Unwritable) -> &'static str {
    match problem.reason {
        Reason::BadKeyLength => "BadKeyLength",
        Reason::MissingValue(_) => "MissingValue",
        Reason::BadAddressType => "BadAddressType",
        Reason::NotIdentityAddress => "NotIdentityAddress",
        Reason::BadEncSize => "BadEncSize",
    }
}

#[track_caller]
fn assert_unwritable(device: &Device, side: &str, reason: &str) {
    assert!(!device.is_writable());
    assert!(
        device
            .problems
            .iter()
            .any(|p| is_side(p, side) && reason_name(p) == reason),
        "期待した理由 {reason} がない: {:?}",
        device.problems.iter().map(reason_name).collect::<Vec<_>>()
    );
}

// T-901
#[test]
fn le_example_of_the_design_is_reproduced() {
    let device = Reg {
        le: vec![(LE, example())],
        names: vec![(LE, named("Example Keyboard"))],
        ..Reg::default()
    }
    .device();
    assert_eq!(kind_name(&device.kind), "Le");
    let expected = "[General]\n\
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
                    Key=1F1E1D1C1B1A19181716151413121110";
    assert_eq!(info(&device).trim_end(), expected);
    assert!(!info(&device).contains('\r'));
}

// T-902
#[test]
fn classic_info_has_fixed_type_and_pin_length() {
    let device = Reg {
        classic: vec![(CLASSIC, LINK_KEY.to_owned())],
        names: vec![(CLASSIC, named("Example Headset"))],
        ..Reg::default()
    }
    .device();
    assert_eq!(kind_name(&device.kind), "Classic");
    let expected = "[General]\n\
                    Name=Example Headset\n\
                    SupportedTechnologies=BR/EDR;\n\
                    Trusted=true\n\
                    Blocked=false\n\
                    \n\
                    [LinkKey]\n\
                    Key=A0A1A2A3A4A5A6A7A8A9AAABACADAEAF\n\
                    Type=4\n\
                    PINLength=0";
    assert_eq!(info(&device).trim_end(), expected);
}

// T-903
#[test]
fn dual_info_contains_both_keys_in_order() {
    let device = Reg {
        classic: vec![(LE, LINK_KEY.to_owned())],
        le: vec![(LE, example())],
        ..Reg::default()
    }
    .device();
    assert_eq!(kind_name(&device.kind), "Dual");
    let info = info(&device);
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
    assert_eq!(
        value(&info, "General", "SupportedTechnologies").as_deref(),
        Some("BR/EDR;LE;")
    );
    assert_eq!(
        value(&info, "General", "AddressType").as_deref(),
        Some("static")
    );
}

// T-904
#[test]
fn authenticated_follows_auth_req_and_secure_connections() {
    let zero = Some(ZERO_RAND.to_owned());
    let some = Some(ERAND.to_owned());
    // (EDIV, ERand, AuthReq, 期待する Authenticated)
    let cases = [
        (0x1234, some.clone(), Some(45), "1"),
        (0x1234, some.clone(), Some(0x04), "1"),
        (0x1234, some.clone(), Some(0x01), "0"),
        (0x1234, some.clone(), Some(0x29), "0"),
        (0x1234, some.clone(), None, "0"),
        (0, zero.clone(), Some(45), "3"),
        (0, zero.clone(), Some(0x29), "2"),
        (0, zero.clone(), None, "2"),
        // 片方だけ 0 なら従来方式
        (0, some, Some(45), "1"),
        (0x1234, zero, Some(45), "1"),
    ];
    for (ediv, erand, auth_req, expected) in cases {
        let device = le_device(Le {
            ediv: Some(ediv),
            erand: erand.clone(),
            auth_req,
            ..example()
        });
        assert_eq!(
            value(&info(&device), "LongTermKey", "Authenticated").as_deref(),
            Some(expected),
            "EDIV={ediv:#x} ERand={erand:?} AuthReq={auth_req:?}"
        );
    }
}

// T-905
#[test]
fn enc_size_accepts_only_7_to_16() {
    for (key_length, expected) in [
        (None, "16"),
        (Some(0), "16"),
        (Some(7), "7"),
        (Some(15), "15"),
        (Some(16), "16"),
    ] {
        let device = le_device(Le {
            key_length,
            ..example()
        });
        assert_eq!(
            value(&info(&device), "LongTermKey", "EncSize").as_deref(),
            Some(expected)
        );
    }
    for key_length in [1, 6, 17, 256, u32::MAX] {
        let device = le_device(Le {
            key_length: Some(key_length),
            ..example()
        });
        assert_unwritable(&device, "Le", "BadEncSize");
    }
}

// T-906
#[test]
fn address_type_is_converted_and_checked() {
    // public には先頭オクテットの制限がない
    for address in ["0a1b2c002001", "c0ffee000004"] {
        let device = le_device_at(
            address,
            Le {
                address_type: Some(0),
                ..example()
            },
        );
        assert_eq!(
            value(&info(&device), "General", "AddressType").as_deref(),
            Some("public")
        );
    }
    // static は上位 2 ビットが 11 のときだけ
    for (address, valid) in [
        ("c00000000001", true),
        ("ffffff000001", true),
        ("bfffff000001", false),
        ("7fffff000001", false),
        ("3a1b2c000001", false),
    ] {
        let device = le_device_at(address, example());
        if valid {
            assert_eq!(
                value(&info(&device), "General", "AddressType").as_deref(),
                Some("static")
            );
        } else {
            assert_unwritable(&device, "Le", "NotIdentityAddress");
        }
    }
    for address_type in [2, 255] {
        let device = le_device(Le {
            address_type: Some(address_type),
            ..example()
        });
        assert_unwritable(&device, "Le", "BadAddressType");
    }
}

// T-907
#[test]
fn missing_values_make_the_le_side_unwritable() {
    let cases = [
        Le {
            ltk: None,
            ..example()
        },
        Le {
            erand: None,
            ..example()
        },
        Le {
            ediv: None,
            ..example()
        },
        Le {
            address_type: None,
            ..example()
        },
    ];
    for le in cases {
        assert_unwritable(&le_device(le), "Le", "MissingValue");
    }
}

// T-908
#[test]
fn keys_of_wrong_length_are_unwritable() {
    let short = "00,01,02,03,04,05,06,07,08,09,0a,0b,0c,0d,0e".to_owned();
    let long = format!("{LTK},10");
    for key in [short, long] {
        let device = le_device(Le {
            ltk: Some(key.clone()),
            ..example()
        });
        assert_unwritable(&device, "Le", "BadKeyLength");
        let device = Reg {
            classic: vec![(CLASSIC, key)],
            ..Reg::default()
        }
        .device();
        assert_unwritable(&device, "Classic", "BadKeyLength");
    }
}

// T-909
#[test]
fn irk_is_written_only_when_present_and_not_zero() {
    let zeros = ["00"; 16].join(",");
    for irk in [None, Some(zeros)] {
        let device = le_device(Le { irk, ..example() });
        assert!(!info(&device).contains("[IdentityResolvingKey]"));
    }
}

// T-910
#[test]
fn rand_and_ediv_boundaries() {
    for (bytes, expected) in [
        ("ff,ff,ff,ff,ff,ff,ff,ff", "18446744073709551615"),
        ("01,00,00,00,00,00,00,00", "1"),
        ("00,00,00,00,00,00,00,80", "9223372036854775808"),
    ] {
        let device = le_device(Le {
            erand: Some(bytes.to_owned()),
            ediv: Some(0xffff),
            ..example()
        });
        let info = info(&device);
        assert_eq!(
            value(&info, "LongTermKey", "Rand").as_deref(),
            Some(expected)
        );
        assert_eq!(
            value(&info, "LongTermKey", "EDiv").as_deref(),
            Some("65535")
        );
    }
}

// T-911
#[test]
fn only_the_usable_side_is_written() {
    // BLE 側だけが不正
    let device = Reg {
        classic: vec![(LE, LINK_KEY.to_owned())],
        le: vec![(
            LE,
            Le {
                ltk: None,
                ..example()
            },
        )],
        ..Reg::default()
    }
    .device();
    let text = info(&device);
    assert_eq!(
        value(&text, "General", "SupportedTechnologies").as_deref(),
        Some("BR/EDR;")
    );
    assert_eq!(value(&text, "General", "AddressType"), None);
    assert!(!text.contains("[LongTermKey]") && !text.contains("[IdentityResolvingKey]"));
    assert!(device.problems.iter().any(|p| is_side(p, "Le")));

    // Classic 側だけが不正
    let device = Reg {
        classic: vec![(LE, "00,01".to_owned())],
        le: vec![(LE, example())],
        ..Reg::default()
    }
    .device();
    let text = info(&device);
    assert_eq!(
        value(&text, "General", "SupportedTechnologies").as_deref(),
        Some("LE;")
    );
    assert!(!text.contains("[LinkKey]"));
    assert!(device.problems.iter().any(|p| is_side(p, "Classic")));
}

// T-912
#[test]
fn unrelated_groups_are_never_written() {
    let text = info(&le_device(example()));
    for group in [
        "PeripheralLongTermKey",
        "SlaveLongTermKey",
        "LocalSignatureKey",
        "RemoteSignatureKey",
        "ConnectionParameters",
        "DeviceID",
        "Services=",
    ] {
        assert!(!text.contains(group), "{group} が書かれている");
    }
}

// T-913
#[test]
fn names_are_cleaned_truncated_and_escaped() {
    let cases = [
        ("a".repeat(248), Some("a".repeat(248))),
        ("a".repeat(249), Some("a".repeat(248))),
        // 3 バイトの文字を途中で切らない（82 文字 = 246 バイト）
        ("あ".repeat(100), Some("あ".repeat(82))),
        ("A\u{1}B\u{202e}C\nD".to_owned(), Some("ABCD".to_owned())),
        ("a\\b".to_owned(), Some("a\\\\b".to_owned())),
        (" x".to_owned(), Some("\\sx".to_owned())),
    ];
    for (name, expected) in cases {
        let device = Reg {
            le: vec![(LE, example())],
            names: vec![(LE, named(&name))],
            ..Reg::default()
        }
        .device();
        assert_eq!(value(&info(&device), "General", "Name"), expected);
    }
}

// T-914
#[test]
fn missing_name_omits_the_line() {
    let device = le_device(example());
    assert_eq!(device.name, None);
    assert!(!info(&device).contains("Name="));
}

// T-916
#[test]
fn irk_of_wrong_length_makes_the_le_side_unwritable() {
    let short = "10,11,12,13,14,15,16,17,18,19,1a,1b,1c,1d,1e".to_owned();
    for irk in ["10".to_owned(), short, format!("{IRK},20")] {
        let bad = Le {
            irk: Some(irk),
            ..example()
        };
        assert_unwritable(&le_device(bad.clone()), "Le", "BadKeyLength");

        // Classic の鍵が使えれば、そちらだけを書く
        let device = Reg {
            classic: vec![(LE, LINK_KEY.to_owned())],
            le: vec![(LE, bad)],
            ..Reg::default()
        }
        .device();
        let text = info(&device);
        assert!(text.contains("[LinkKey]") && !text.contains("[LongTermKey]"));
    }
    // 0 バイトは「IRK なし」として書き込む
    let device = le_device(Le {
        irk: Some(String::new()),
        ..example()
    });
    assert!(info(&device).contains("[LongTermKey]"));
    assert!(!info(&device).contains("[IdentityResolvingKey]"));
}

// T-917
#[test]
fn ediv_over_16_bits_is_treated_as_missing() {
    for ediv in [65536, u32::MAX] {
        let device = le_device(Le {
            ediv: Some(ediv),
            ..example()
        });
        assert!(!device.is_writable());
        assert!(
            device
                .problems
                .iter()
                .any(|p| is_side(p, "Le") && matches!(p.reason, Reason::MissingValue("EDIV"))),
            "EDIV={ediv}: 切り詰めずに MissingValue(\"EDIV\") とする"
        );
    }
}
