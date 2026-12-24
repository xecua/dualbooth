//! 架空のレジストリの定義と、主ハイブの生成。鍵もアドレスもすべて架空の値。

use regf::{DataType, HiveBuilder};

/// レジストリの表記（12 桁の小文字の 16 進）のアドレス。
pub type Addr = &'static str;

#[derive(Debug, Clone)]
pub struct FakeRegistry {
    pub adapters: Vec<FakeAdapter>,
    /// `Devices\<アドレス>\Name`。
    pub names: Vec<(Addr, String)>,
    pub control_set: u32,
}

#[derive(Debug, Clone)]
pub struct FakeAdapter {
    pub address: Addr,
    /// アドレスとリンクキー。
    pub classic: Vec<(Addr, Vec<u8>)>,
    pub le: Vec<FakeLe>,
    /// デバイスでない値（`CentralIRK` など）。
    pub extra: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub struct FakeLe {
    pub address: Addr,
    pub ltk: Option<Vec<u8>>,
    pub key_length: Option<u32>,
    pub erand: Option<u64>,
    pub ediv: Option<u32>,
    pub irk: Option<Vec<u8>>,
    pub address_type: Option<u32>,
    pub auth_req: Option<u32>,
}

const ADAPTER: Addr = "0a1b2c000001";

/// `first` から 1 ずつ増える 16 バイト。
fn key(first: u8) -> Vec<u8> {
    (0..16).map(|i| first.wrapping_add(i)).collect()
}

/// 設計書の info の例と同じ値の BLE デバイス。
fn example_le(address: Addr) -> FakeLe {
    FakeLe {
        address,
        ltk: Some(key(0x00)),
        key_length: Some(16),
        erand: Some(0x1122_3344_5566_7788),
        ediv: Some(0x1234),
        irk: Some(key(0x10)),
        address_type: Some(1),
        auth_req: Some(45),
    }
}

fn central_irk() -> (String, Vec<u8>) {
    ("CentralIRK".to_owned(), key(0xe0))
}

fn one_adapter(
    classic: Vec<(Addr, Vec<u8>)>,
    le: Vec<FakeLe>,
    names: &[(Addr, &str)],
) -> FakeRegistry {
    FakeRegistry {
        adapters: vec![FakeAdapter {
            address: ADAPTER,
            classic,
            le,
            extra: vec![central_irk()],
        }],
        names: names.iter().map(|&(a, n)| (a, n.to_owned())).collect(),
        control_set: 1,
    }
}

impl FakeRegistry {
    /// アダプター 1、Classic 2（1 台は名前なし）、BLE 1（設計書の例）、`CentralIRK` あり。
    pub fn typical() -> Self {
        one_adapter(
            vec![("0a1b2c000002", key(0x20)), ("0a1b2c000003", key(0x30))],
            vec![example_le("c0ffee000004")],
            &[
                ("0a1b2c000002", "Example Mouse"),
                ("c0ffee000004", "Example Keyboard"),
            ],
        )
    }

    /// 同じアドレスに Classic と BLE の両方がある。
    pub fn dual() -> Self {
        one_adapter(
            vec![("c0ffee000005", key(0x40))],
            vec![example_le("c0ffee000005")],
            &[("c0ffee000005", "Example Headphones")],
        )
    }

    /// BLE 1。EDIV と ERand が 0。
    pub fn secure_connections() -> Self {
        let le = FakeLe {
            erand: Some(0),
            ediv: Some(0),
            ..example_le("c0ffee000006")
        };
        one_adapter(vec![], vec![le], &[("c0ffee000006", "Example Secure")])
    }

    /// 書き込めない理由ごとに 1 台と、BLE 側だけが不正な Classic + BLE。
    pub fn unwritable() -> Self {
        let le = example_le;
        one_adapter(
            vec![("0a1b2c000011", vec![0x50; 8]), ("c0ffee00001a", key(0x60))],
            vec![
                FakeLe {
                    ltk: Some(vec![0x51; 15]),
                    ..le("c0ffee000012")
                },
                FakeLe {
                    ltk: None,
                    ..le("c0ffee000013")
                },
                FakeLe {
                    erand: None,
                    ..le("c0ffee000014")
                },
                FakeLe {
                    ediv: None,
                    ..le("c0ffee000015")
                },
                FakeLe {
                    address_type: None,
                    ..le("c0ffee000016")
                },
                FakeLe {
                    address_type: Some(2),
                    ..le("c0ffee000017")
                },
                // 上位 2 ビットが 11 でない、変わるランダムアドレス。
                le("4affee000018"),
                FakeLe {
                    key_length: Some(5),
                    ..le("c0ffee000019")
                },
                FakeLe {
                    ltk: None,
                    ..le("c0ffee00001a")
                },
            ],
            &[
                ("0a1b2c000011", "Short Link Key"),
                ("c0ffee000012", "Short LTK"),
                ("c0ffee000013", "No LTK"),
                ("c0ffee000014", "No ERand"),
                ("c0ffee000015", "No EDIV"),
                ("c0ffee000016", "No AddressType"),
                ("c0ffee000017", "Bad AddressType"),
                ("4affee000018", "Resolvable Address"),
                ("c0ffee000019", "Bad KeyLength"),
                ("c0ffee00001a", "Classic Only"),
            ],
        )
    }

    /// 半角 300 字、全角 100 字、絵文字、制御文字を含む名前。
    pub fn long_names() -> Self {
        let half = "Long Name ".repeat(30);
        let full = "とても長い名前の機器".repeat(10);
        one_adapter(
            vec![
                ("0a1b2c000021", key(0x71)),
                ("0a1b2c000022", key(0x72)),
                ("0a1b2c000023", key(0x73)),
                ("0a1b2c000024", key(0x74)),
            ],
            vec![example_le("c0ffee000025")],
            &[
                ("0a1b2c000021", &half),
                ("0a1b2c000022", &full),
                ("0a1b2c000023", "🎧 ヘッドホン 👨‍👩‍👧 ❤️"),
                (
                    "0a1b2c000024",
                    "Tab\tBell\u{7}\u{1b}[31mRed\u{202e}Reversed\r\n[General]",
                ),
                ("c0ffee000025", "Ｋｅｙｂｏａｒｄ　全角"),
            ],
        )
    }

    /// アダプター 2、デバイス計 50。
    pub fn many() -> Self {
        let mut names = Vec::new();
        let adapters = [("0a1b2c000001", 0x10_u8), ("0a1b2c0000f1", 0x20)]
            .into_iter()
            .map(|(address, block)| {
                let mut classic = Vec::new();
                let mut le = Vec::new();
                for i in 0..25_u8 {
                    if i % 3 == 0 {
                        let device = leak(format!("c0ffee00{block:02x}{i:02x}"));
                        le.push(example_le(device));
                        names.push((device, format!("Sensor {block:02X}-{i:02}")));
                    } else {
                        let device = leak(format!("0a1b2c00{block:02x}{i:02x}"));
                        classic.push((device, key(block.wrapping_add(i))));
                        names.push((device, format!("デバイス {block:02X}-{i:02}")));
                    }
                }
                FakeAdapter {
                    address,
                    classic,
                    le,
                    extra: vec![central_irk()],
                }
            })
            .collect();
        Self {
            adapters,
            names,
            control_set: 1,
        }
    }

    /// `Keys` はあるが、デバイスが 0 件。
    pub fn empty() -> Self {
        one_adapter(vec![], vec![], &[])
    }

    /// 未反映（dirty）でない主ファイル。
    pub fn hive(&self) -> Vec<u8> {
        let mut builder = HiveBuilder::new_with_name("ROOT").expect("空のハイブを作れる");
        for (path, values) in self.keys(&format!("ControlSet{:03}", self.control_set)) {
            let key = builder.create_key(&path).expect("キーを作れる");
            for (name, value) in values {
                let (kind, data) = value.into_raw();
                let kind = match kind {
                    1 => DataType::String,
                    3 => DataType::Binary,
                    4 => DataType::Dword,
                    _ => DataType::Qword,
                };
                builder
                    .add_value(key, &name, kind, &data)
                    .expect("値を作れる");
            }
        }
        builder.build().expect("ハイブを書き出せる")
    }

    /// `HKEY_LOCAL_MACHINE\SYSTEM` からの相対パスと値。親が先に並ぶ。
    pub(crate) fn keys(&self, control_set: &str) -> Vec<(String, Vec<(String, FakeValue)>)> {
        let mut keys = vec![(
            "Select".to_owned(),
            vec![
                ("Current".to_owned(), FakeValue::Dword(self.control_set)),
                ("Default".to_owned(), FakeValue::Dword(self.control_set)),
            ],
        )];
        let services = format!(r"{control_set}\Services");
        keys.push((control_set.to_owned(), vec![]));
        keys.push((services.clone(), vec![]));
        // 実物と同じく、関係のないサービスを多数置く。ハイブが複数のページにまたがるようにする。
        for i in 0..80 {
            let description = format!("関係のないサービス {i:02} \"引用符\" と \\ を含む説明");
            keys.push((
                format!(r"{services}\Filler{i:02}"),
                vec![("Description".to_owned(), FakeValue::Text(description))],
            ));
        }
        let parameters = format!(r"{services}\BTHPORT\Parameters");
        keys.push((format!(r"{services}\BTHPORT"), vec![]));
        keys.push((parameters.clone(), vec![]));

        keys.push((format!(r"{parameters}\Devices"), vec![]));
        for (address, name) in &self.names {
            let mut bytes = name.clone().into_bytes();
            bytes.push(0);
            keys.push((
                format!(r"{parameters}\Devices\{address}"),
                vec![("Name".to_owned(), FakeValue::Binary(bytes))],
            ));
        }

        keys.push((format!(r"{parameters}\Keys"), vec![]));
        for adapter in &self.adapters {
            let path = format!(r"{parameters}\Keys\{}", adapter.address);
            let classic = adapter
                .classic
                .iter()
                .map(|(address, key)| ((*address).to_owned(), FakeValue::Binary(key.clone())));
            let extra = adapter
                .extra
                .iter()
                .map(|(name, data)| (name.clone(), FakeValue::Binary(data.clone())));
            keys.push((path.clone(), extra.chain(classic).collect()));
            for le in &adapter.le {
                keys.push((format!(r"{path}\{}", le.address), le.values()));
            }
        }
        keys
    }
}

impl FakeLe {
    fn values(&self) -> Vec<(String, FakeValue)> {
        use FakeValue::{Binary, Dword, Qword};
        let address = u64::from_str_radix(self.address, 16).expect("アドレスは 16 進");
        [
            ("LTK", self.ltk.clone().map(Binary)),
            ("KeyLength", self.key_length.map(Dword)),
            ("ERand", self.erand.map(Qword)),
            ("EDIV", self.ediv.map(Dword)),
            ("IRK", self.irk.clone().map(Binary)),
            ("Address", Some(Qword(address))),
            ("AddressType", self.address_type.map(Dword)),
            ("CentralIRKStatus", Some(Dword(1))),
            ("AuthReq", self.auth_req.map(Dword)),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value?)))
        .collect()
    }
}

pub(crate) enum FakeValue {
    Text(String),
    Binary(Vec<u8>),
    Dword(u32),
    Qword(u64),
}

impl FakeValue {
    /// レジストリの型の番号と、保存されるバイト列。
    pub fn into_raw(self) -> (u32, Vec<u8>) {
        match self {
            Self::Text(text) => {
                let units = text.encode_utf16().chain([0]);
                (1, units.flat_map(u16::to_le_bytes).collect())
            }
            Self::Binary(data) => (3, data),
            Self::Dword(value) => (4, value.to_le_bytes().to_vec()),
            Self::Qword(value) => (11, value.to_le_bytes().to_vec()),
        }
    }
}

fn leak(address: String) -> Addr {
    Box::leak(address.into_boxed_str())
}
