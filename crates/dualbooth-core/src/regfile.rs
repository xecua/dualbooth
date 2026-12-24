//! レジストリ エディターが書き出す .reg ファイルの読み取り。
//!
//! SYSTEM 全体を書き出したファイルは大きいので、必要なキーの下だけを木に残す。

use std::collections::BTreeMap;
use std::iter::Peekable;
use std::str::Lines;

use crate::registry::{
    MAX_DEPTH, PARAMETERS_PATH, REG_BINARY, REG_DWORD, REG_SZ, Tree, Value, decode_utf16le,
};
use crate::source::LoadError;

const HEADER: &str = "Windows Registry Editor Version 5.00";
const SYSTEM_PATH: [&str; 2] = ["HKEY_LOCAL_MACHINE", "SYSTEM"];

#[derive(Default)]
struct Node {
    name: String,
    /// 小文字にした名前から引く。
    children: BTreeMap<String, usize>,
    values: BTreeMap<String, StoredValue>,
}

/// 鍵を含みうるので `Debug` を実装しない。
struct StoredValue {
    name: String,
    kind: u32,
    data: Vec<u8>,
}

/// `HKEY_LOCAL_MACHINE\SYSTEM` を根とする木。
pub(crate) struct RegFile {
    nodes: Vec<Node>,
}

impl RegFile {
    pub fn parse(bytes: &[u8]) -> Result<Self, LoadError> {
        let text = decode(bytes)?;
        let mut lines = text.lines().peekable();
        if lines.next().map(str::trim) != Some(HEADER) {
            return Err(LoadError::NotARegFile);
        }
        let mut file = Self {
            nodes: vec![Node::default()],
        };
        let mut current = None;
        while let Some(line) = lines.next() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if let Some(path) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                // `[-キー]` は削除の指示。その下の行も含めて無視する。
                current = if path.starts_with('-') {
                    None
                } else {
                    file.open_key(path)?
                };
            } else if let Some(key) = current {
                let value = parse_value(line, &mut lines).ok_or(LoadError::Corrupt)?;
                if let Some(value) = value {
                    file.nodes[key]
                        .values
                        .insert(value.name.to_ascii_lowercase(), value);
                }
            }
        }
        Ok(file)
    }

    /// 必要なキーなら、親も含めて木に足す。
    fn open_key(&mut self, path: &str) -> Result<Option<usize>, LoadError> {
        let mut parts = path.split('\\');
        for expected in SYSTEM_PATH {
            if !parts
                .next()
                .is_some_and(|p| p.eq_ignore_ascii_case(expected))
            {
                return Ok(None);
            }
        }
        let Some(top) = parts.next() else {
            return Ok(None);
        };
        let is_control_set = control_set_name(top).is_some();
        if !is_control_set && !top.eq_ignore_ascii_case("Select") {
            return Ok(None);
        }
        // 制御セットは、中身が要らないキーからでも存在だけを記録する。
        let mut node = self.child(0, top);
        for (depth, part) in parts.enumerate() {
            if is_control_set
                && let Some(expected) = PARAMETERS_PATH.get(depth)
                && !part.eq_ignore_ascii_case(expected)
            {
                return Ok(None);
            }
            if depth + 1 >= MAX_DEPTH {
                return Err(LoadError::Corrupt);
            }
            node = self.child(node, part);
        }
        Ok(Some(node))
    }

    fn child(&mut self, parent: usize, name: &str) -> usize {
        let key = name.to_ascii_lowercase();
        if let Some(&index) = self.nodes[parent].children.get(&key) {
            return index;
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            name: name.to_owned(),
            ..Node::default()
        });
        self.nodes[parent].children.insert(key, index);
        index
    }

    /// 使う制御セット。`CurrentControlSet`、`Select` の指すもの、唯一のもの、の順に探す。
    pub fn control_set(&self) -> Result<usize, LoadError> {
        let children = &self.nodes[0].children;
        if let Some(&key) = children.get("currentcontrolset") {
            return Ok(key);
        }
        let current = children
            .get("select")
            .and_then(|&select| self.nodes[select].values.get("current"))
            .and_then(|v| v.data.as_slice().try_into().ok())
            .map(u32::from_le_bytes);
        if let Some(number) = current
            && let Some(&key) = children.get(&format!("controlset{number:03}"))
        {
            return Ok(key);
        }
        let mut numbered = children
            .iter()
            .filter(|(name, _)| control_set_name(name).is_some());
        match (numbered.next(), numbered.next()) {
            (None, _) => Err(LoadError::NoControlSet),
            (Some((_, &key)), None) => Ok(key),
            _ => Err(LoadError::AmbiguousControlSet),
        }
    }
}

/// `CurrentControlSet` か `ControlSet00N` なら `Some`。
fn control_set_name(name: &str) -> Option<()> {
    let name = name.to_ascii_lowercase();
    if name == "currentcontrolset" {
        return Some(());
    }
    let number = name.strip_prefix("controlset")?;
    (number.len() == 3 && number.bytes().all(|b| b.is_ascii_digit())).then_some(())
}

/// UTF-16LE（BOM 付き）か UTF-8（BOM の有無は問わない）。
fn decode(bytes: &[u8]) -> Result<String, LoadError> {
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if wide.len() % 2 != 0 {
            return Err(LoadError::Corrupt);
        }
        return Ok(decode_utf16le(wide));
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if !bytes.starts_with(HEADER.as_bytes()) {
        return Err(LoadError::NotARegFile);
    }
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// 値の行。`Some(None)` は、読み飛ばしてよい削除の指示（`"名前"=-`）。
fn parse_value(line: &str, lines: &mut Peekable<Lines<'_>>) -> Option<Option<StoredValue>> {
    let (name, rest) = match line.strip_prefix('@') {
        Some(rest) => (String::new(), rest),
        None => {
            let (name, end) = unquote(line.strip_prefix('"')?)?;
            (name, &line[1 + end..])
        }
    };
    let data = rest.trim_start().strip_prefix('=')?.trim_start();
    if data == "-" {
        return Some(None);
    }
    let (kind, data) = if let Some(text) = data.strip_prefix('"') {
        (REG_SZ, parse_string(text, lines)?)
    } else if let Some(number) = strip_prefix_ignore_case(data, "dword:") {
        let number = strip_comment(number);
        if number.is_empty() || number.len() > 8 {
            return None;
        }
        let number = u32::from_str_radix(number, 16).ok()?;
        (REG_DWORD, number.to_le_bytes().to_vec())
    } else {
        let rest = strip_prefix_ignore_case(data, "hex")?;
        let (kind, rest) = match rest.strip_prefix('(') {
            Some(rest) => {
                let (kind, rest) = rest.split_once(')')?;
                (u32::from_str_radix(kind, 16).ok()?, rest)
            }
            None => (REG_BINARY, rest),
        };
        (kind, parse_hex(rest.strip_prefix(':')?, lines)?)
    };
    Some(Some(StoredValue { name, kind, data }))
}

fn strip_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

fn strip_comment(s: &str) -> &str {
    s.split(';').next().unwrap_or_default().trim()
}

/// 開きの引用符の後ろから、閉じの引用符の直後までを読む。
fn unquote(s: &str) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, i + 1)),
            '\\' => out.push(chars.next()?.1),
            c => out.push(c),
        }
    }
    None
}

/// 文字列の値。改行を含む文字列は、次の行に続く。NUL 終端の UTF-16LE で返す。
fn parse_string(first: &str, lines: &mut Peekable<Lines<'_>>) -> Option<Vec<u8>> {
    let mut text = first.to_owned();
    let mut scanned = 0;
    let mut out = String::new();
    loop {
        // エスケープは行をまたがないので、行ごとに読む。
        let line = &text[scanned..];
        if let Some((part, _)) = unquote(line) {
            out.push_str(&part);
            break;
        }
        out.push_str(&unescape(line));
        out.push('\n');
        scanned = text.len();
        text.push_str(lines.next()?);
    }
    out.push('\0');
    Some(out.encode_utf16().flat_map(u16::to_le_bytes).collect())
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        out.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    out
}

/// `11,22,…`。行末の `\` は次の行に続く。
fn parse_hex(first: &str, lines: &mut Peekable<Lines<'_>>) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut line = strip_comment(first);
    loop {
        let (body, continues) = match line.strip_suffix('\\') {
            Some(body) => (body.trim(), true),
            None => (line, false),
        };
        for item in body.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if item.len() > 2 {
                return None;
            }
            out.push(u8::from_str_radix(item, 16).ok()?);
        }
        if !continues {
            return Some(out);
        }
        line = strip_comment(lines.next()?);
    }
}

impl Tree for RegFile {
    type Key = usize;

    fn subkeys(&self, key: &usize) -> Result<Vec<(String, usize)>, LoadError> {
        Ok(self.nodes[*key]
            .children
            .values()
            .map(|&i| (self.nodes[i].name.clone(), i))
            .collect())
    }

    fn values(&self, key: &usize) -> Result<Vec<Value<'_>>, LoadError> {
        Ok(self.nodes[*key]
            .values
            .values()
            .map(|v| Value {
                name: v.name.clone(),
                kind: v.kind,
                data: &v.data,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = r"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\BTHPORT\Parameters\T";

    fn parse(body: &str) -> Result<RegFile, LoadError> {
        RegFile::parse(format!("{HEADER}\r\n\r\n{body}").as_bytes())
    }

    /// `KEY` の下の値。
    fn value(body: &str, name: &str) -> Option<(u32, Vec<u8>)> {
        let file = parse(&format!("[{KEY}]\r\n{body}\r\n")).unwrap();
        let path = [
            "CurrentControlSet",
            "Services",
            "BTHPORT",
            "Parameters",
            "T",
        ];
        let key = file.descend(&0, &path).unwrap()?;
        let values = file.values(&key).unwrap();
        values
            .iter()
            .find(|v| v.name == name)
            .map(|v| (v.kind, v.data.to_vec()))
    }

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn reads_each_kind_of_value() {
        assert_eq!(value("\"a\"=hex:01,aB", "a"), Some((3, vec![1, 0xab])));
        assert_eq!(value("\"a\"=hex:", "a"), Some((3, vec![])));
        assert_eq!(value("\"a\"=hex(b):01,00", "a"), Some((11, vec![1, 0])));
        assert_eq!(value("\"a\"=HEX(B):01", "a"), Some((11, vec![1])));
        assert_eq!(
            value("\"a\"=dword:0000002d", "a"),
            Some((4, vec![0x2d, 0, 0, 0]))
        );
        assert_eq!(value("@=\"x\"", ""), Some((1, wide("x\0"))));
        assert_eq!(
            value(r#""a\"b\\"="c:\\d \"e\"""#, "a\"b\\"),
            Some((1, wide("c:\\d \"e\"\0")))
        );
    }

    #[test]
    fn reads_values_that_continue_on_the_next_line() {
        assert_eq!(
            value("\"a\"=hex:01,\\\r\n  02,\\\n  03\r\n\"b\"=hex:04", "a"),
            Some((3, vec![1, 2, 3]))
        );
        assert_eq!(
            value("\"a\"=\"one\r\ntwo\"\r\n\"b\"=hex:04", "a"),
            Some((1, wide("one\ntwo\0")))
        );
        assert_eq!(
            value("\"a\"=\"one\r\ntwo\"\r\n\"b\"=hex:04", "b"),
            Some((3, vec![4]))
        );
    }

    #[test]
    fn ignores_deletions_and_comments() {
        assert_eq!(value("; memo\r\n\"a\"=-", "a"), None);
        let file = parse(&format!("[-{KEY}]\r\n\"a\"=hex:01\r\n")).unwrap();
        assert!(file.nodes[0].children.is_empty());
    }

    #[test]
    fn malformed_values_are_corrupt() {
        for body in [
            "\"a\"=hex:0g",
            "\"a\"=hex:001",
            "\"a\"=hex:01,\\",
            "\"a\"=dword:123456789",
            "\"a\"=dword:",
            "\"a\"=\"open",
            "\"a",
            "abc",
        ] {
            let result = parse(&format!("[{KEY}]\r\n{body}\r\n"));
            assert!(matches!(result, Err(LoadError::Corrupt)), "{body}");
        }
    }

    #[test]
    fn skips_keys_that_are_not_needed() {
        let file = parse(concat!(
            "[HKEY_LOCAL_MACHINE\\SOFTWARE\\X]\r\n何か壊れた行\r\n",
            "[HKEY_LOCAL_MACHINE\\SYSTEM\\ControlSet001\\Services\\Other]\r\n何か壊れた行\r\n"
        ))
        .unwrap();
        assert_eq!(file.nodes.len(), 3, "ルート、ControlSet001、Services だけ");
    }

    #[test]
    fn chooses_the_control_set() {
        let key = |name: &str| format!("[HKEY_LOCAL_MACHINE\\SYSTEM\\{name}]\r\n");
        let chosen = |body: String| {
            let file = parse(&body).unwrap();
            file.control_set().map(|i| file.nodes[i].name.clone())
        };
        let both = key("ControlSet001") + &key("ControlSet002");
        assert_eq!(
            chosen(both.clone() + &key("CurrentControlSet")).unwrap(),
            "CurrentControlSet"
        );
        assert_eq!(
            chosen(both.clone() + &key("Select") + "\"Current\"=dword:00000002\r\n").unwrap(),
            "ControlSet002"
        );
        assert_eq!(chosen(both), Err(LoadError::AmbiguousControlSet));
        assert_eq!(chosen(key("ControlSet003")).unwrap(), "ControlSet003");
        assert_eq!(chosen(key("Setup")), Err(LoadError::NoControlSet));
    }

    #[test]
    fn rejects_other_files() {
        for bytes in [
            &b"REGEDIT4\r\n"[..],
            b"",
            b"regf\0\0\0\0",
            b"\xfe\xff\0W",
            "ﾃｷｽﾄ".as_bytes(),
        ] {
            assert!(matches!(RegFile::parse(bytes), Err(LoadError::NotARegFile)));
        }
    }

    #[test]
    fn deep_keys_are_refused_without_building_them() {
        let path = format!("{KEY}{}", "\\x".repeat(40));
        assert!(matches!(
            parse(&format!("[{path}]\r\n")),
            Err(LoadError::Corrupt)
        ));
    }
}
