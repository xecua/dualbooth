//! レジストリ エディターの書式の .reg の生成。

use crate::registry::{FakeRegistry, FakeValue};

/// 書き出す範囲。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegScope {
    /// `HKLM\SYSTEM` 全体。
    System,
    /// `BTHPORT\Parameters` 以下。
    Parameters,
    /// `BTHPORT\Parameters\Keys` 以下。
    Keys,
    /// `adapters` の何番目かのアダプターだけ。
    Adapter(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf16LeBom,
    Utf8,
    Utf8Bom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSetName {
    /// `CurrentControlSet`。
    Current,
    /// `ControlSet00N`。
    Numbered,
}

impl FakeRegistry {
    pub fn reg(&self, scope: RegScope, encoding: Encoding, root: ControlSetName) -> Vec<u8> {
        let control_set = match root {
            ControlSetName::Current => "CurrentControlSet".to_owned(),
            ControlSetName::Numbered => format!("ControlSet{:03}", self.control_set),
        };
        let parameters = format!(r"{control_set}\Services\BTHPORT\Parameters");
        let top = match scope {
            RegScope::System => String::new(),
            RegScope::Parameters => parameters,
            RegScope::Keys => format!(r"{parameters}\Keys"),
            RegScope::Adapter(i) => format!(r"{parameters}\Keys\{}", self.adapters[i].address),
        };

        let mut text = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
        if scope == RegScope::System {
            text += "[HKEY_LOCAL_MACHINE\\SYSTEM]\r\n\r\n";
        }
        for (path, values) in self.keys(&control_set) {
            let is_inside = path
                .strip_prefix(&top)
                .is_some_and(|rest| top.is_empty() || rest.is_empty() || rest.starts_with('\\'));
            if !is_inside {
                continue;
            }
            text += &format!("[HKEY_LOCAL_MACHINE\\SYSTEM\\{path}]\r\n");
            for (name, value) in values {
                text += &format!("\"{}\"=", escape(&name));
                text += &format_value(value, text.len() - text.rfind('\n').map_or(0, |i| i + 1));
                text += "\r\n";
            }
            text += "\r\n";
        }

        match encoding {
            Encoding::Utf8 => text.into_bytes(),
            Encoding::Utf8Bom => [&[0xef, 0xbb, 0xbf], text.as_bytes()].concat(),
            Encoding::Utf16LeBom => [0xfeff]
                .into_iter()
                .chain(text.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect(),
        }
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', r"\\").replace('"', "\\\"")
}

/// `column` は、値を書き始める桁。長い 16 進は、実物と同じく 80 桁の手前で折り返す。
fn format_value(value: FakeValue, column: usize) -> String {
    let (prefix, data) = match value {
        FakeValue::Text(text) => return format!("\"{}\"", escape(&text)),
        FakeValue::Dword(value) => return format!("dword:{value:08x}"),
        FakeValue::Binary(data) => ("hex:", data),
        FakeValue::Qword(value) => ("hex(b):", value.to_le_bytes().to_vec()),
    };
    let mut out = prefix.to_owned();
    let mut width = column + prefix.len();
    for (i, byte) in data.iter().enumerate() {
        if i > 0 {
            out.push(',');
            width += 1;
            if width > 76 {
                out += "\\\r\n  ";
                width = 2;
            }
        }
        out += &format!("{byte:02x}");
        width += 2;
    }
    out
}
