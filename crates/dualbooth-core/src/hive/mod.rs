//! レジストリハイブ（regf）の読み取り。
//!
//! 必要なキーだけを上からたどる。入力は信用せず、オフセットと件数はすべて範囲を確かめる。

pub mod log;
pub mod marvin32;

use std::cell::Cell;

use crate::registry::{MAX_DEPTH, Tree, Value, decode_utf16le};
use crate::source::LoadError;

pub(crate) const BASE_BLOCK_LEN: usize = 4096;
/// チェックサムが守る範囲と、ログに写される範囲。
pub(crate) const HEADER_LEN: usize = 512;
const CHECKSUM_OFFSET: usize = 508;

/// 1 回の読み込みで訪れるセルの上限。
const MAX_VISITS: usize = 1_000_000;
/// セル 1 つに入る値の上限。これより大きい値は分割して置かれる。
const MAX_CELL_VALUE: usize = 16344;
/// キー名は 255 文字（UTF-16 で 510 バイト）まで。
const MAX_KEY_NAME_BYTES: usize = 510;

const KEY_NAME_IS_ASCII: u16 = 0x0020;
const VALUE_NAME_IS_ASCII: u16 = 0x0001;
const DATA_IS_INLINE: u32 = 0x8000_0000;

pub(crate) fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

pub(crate) fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

pub(crate) fn checksum(header: &[u8]) -> u32 {
    let (words, _) = header[..CHECKSUM_OFFSET].as_chunks::<4>();
    let sum = words.iter().fold(0, |sum, w| sum ^ u32::from_le_bytes(*w));
    match sum {
        0 => 1,
        0xffff_ffff => 0xffff_fffe,
        sum => sum,
    }
}

/// base block の先頭 512 バイト。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub primary: u32,
    pub secondary: u32,
    pub file_type: u32,
    pub checksum_ok: bool,
}

impl Header {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let header = data.get(..HEADER_LEN)?;
        if !header.starts_with(b"regf") {
            return None;
        }
        Some(Self {
            primary: u32_at(header, 4)?,
            secondary: u32_at(header, 8)?,
            file_type: u32_at(header, 28)?,
            checksum_ok: u32_at(header, CHECKSUM_OFFSET)? == checksum(header),
        })
    }

    pub fn is_dirty(&self) -> bool {
        !self.checksum_ok || self.primary != self.secondary
    }
}

pub(crate) fn update_checksum(data: &mut [u8]) {
    let sum = checksum(&data[..HEADER_LEN]);
    data[CHECKSUM_OFFSET..HEADER_LEN].copy_from_slice(&sum.to_le_bytes());
}

/// 主ファイルの内容。鍵を含むので `Debug` を実装しない。
pub(crate) struct Hive {
    data: Vec<u8>,
    root: u32,
    visits: Cell<usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct KeyRef {
    offset: u32,
    depth: usize,
}

impl Hive {
    /// `data` はログを適用した後の主ファイル。
    pub fn new(data: Vec<u8>) -> Result<Self, LoadError> {
        Header::parse(&data).ok_or(LoadError::NotAHive)?;
        if data.len() < BASE_BLOCK_LEN || u32_at(&data, 20) != Some(1) {
            return Err(LoadError::Corrupt);
        }
        let root = u32_at(&data, 36).ok_or(LoadError::Corrupt)?;
        Ok(Self {
            data,
            root,
            visits: Cell::new(0),
        })
    }

    pub fn root(&self) -> KeyRef {
        KeyRef {
            offset: self.root,
            depth: 0,
        }
    }

    fn visit(&self, count: usize) -> Result<(), LoadError> {
        let visits = self.visits.get().saturating_add(count);
        self.visits.set(visits);
        if visits > MAX_VISITS {
            Err(LoadError::Corrupt)
        } else {
            Ok(())
        }
    }

    /// 使用中のセルの中身。
    fn cell(&self, offset: u32) -> Result<&[u8], LoadError> {
        self.visit(1)?;
        self.cell_at(offset).ok_or(LoadError::Corrupt)
    }

    fn cell_at(&self, offset: u32) -> Option<&[u8]> {
        let start = BASE_BLOCK_LEN.checked_add(usize::try_from(offset).ok()?)?;
        // 使用中のセルは、大きさを負の数で持つ。
        let size = u32_at(&self.data, start)?.cast_signed();
        if size >= 0 {
            return None;
        }
        let size = usize::try_from(size.unsigned_abs()).ok()?;
        self.data
            .get(start.checked_add(4)?..start.checked_add(size)?)
    }

    fn key_node(&self, key: &KeyRef) -> Result<&[u8], LoadError> {
        let cell = self.cell(key.offset)?;
        if cell.starts_with(b"nk") {
            Ok(cell)
        } else {
            Err(LoadError::Corrupt)
        }
    }

    fn key_name(&self, key: &KeyRef) -> Result<String, LoadError> {
        let node = self.key_node(key)?;
        let flags = u16_at(node, 2).ok_or(LoadError::Corrupt)?;
        let len = usize::from(u16_at(node, 72).ok_or(LoadError::Corrupt)?);
        if len > MAX_KEY_NAME_BYTES {
            return Err(LoadError::Corrupt);
        }
        let name = node.get(76..76 + len).ok_or(LoadError::Corrupt)?;
        Ok(decode(name, flags & KEY_NAME_IS_ASCII != 0))
    }

    /// サブキーの一覧（lf / lh / li）の要素。`ri` は 1 段だけ認める。
    fn collect_list(
        &self,
        offset: u32,
        allow_root: bool,
        out: &mut Vec<u32>,
    ) -> Result<(), LoadError> {
        let list = self.cell(offset)?;
        let count = usize::from(u16_at(list, 2).ok_or(LoadError::Corrupt)?);
        let stride = match list.get(..2) {
            Some(b"lf" | b"lh") => 8,
            Some(b"li") => 4,
            Some(b"ri") if allow_root => 4,
            _ => return Err(LoadError::Corrupt),
        };
        let is_root = list.starts_with(b"ri");
        self.visit(count)?;
        for i in 0..count {
            let element = u32_at(list, 4 + i * stride).ok_or(LoadError::Corrupt)?;
            if is_root {
                self.collect_list(element, false, out)?;
            } else {
                out.push(element);
            }
        }
        Ok(())
    }

    fn value(&self, offset: u32) -> Result<Value<'_>, LoadError> {
        let cell = self.cell(offset)?;
        let field = |o| u32_at(cell, o).ok_or(LoadError::Corrupt);
        if !cell.starts_with(b"vk") {
            return Err(LoadError::Corrupt);
        }
        let name_len = usize::from(u16_at(cell, 2).ok_or(LoadError::Corrupt)?);
        let flags = u16_at(cell, 16).ok_or(LoadError::Corrupt)?;
        // 長い名前を何度も読ませる入力に備え、長さに応じて数える。
        self.visit(name_len / 64)?;
        let name = cell.get(20..20 + name_len).ok_or(LoadError::Corrupt)?;

        let size = field(4)?;
        let len = usize::try_from(size & !DATA_IS_INLINE).map_err(|_| LoadError::Corrupt)?;
        let data = if size & DATA_IS_INLINE != 0 {
            cell.get(8..8 + len.min(4)).ok_or(LoadError::Corrupt)?
        } else if len == 0 || len > MAX_CELL_VALUE {
            // 接続情報に、分割して置かれるほど大きい値はない。
            &[]
        } else {
            self.cell(field(8)?)?.get(..len).ok_or(LoadError::Corrupt)?
        };
        Ok(Value {
            name: decode(name, flags & VALUE_NAME_IS_ASCII != 0),
            kind: field(12)?,
            data,
        })
    }
}

fn decode(bytes: &[u8], is_ascii: bool) -> String {
    if is_ascii {
        bytes.iter().map(|&b| char::from(b)).collect()
    } else {
        decode_utf16le(bytes)
    }
}

impl Tree for Hive {
    type Key = KeyRef;

    fn subkeys(&self, key: &KeyRef) -> Result<Vec<(String, KeyRef)>, LoadError> {
        let node = self.key_node(key)?;
        if u32_at(node, 20).ok_or(LoadError::Corrupt)? == 0 {
            return Ok(Vec::new());
        }
        let depth = key.depth + 1;
        if depth > MAX_DEPTH {
            return Err(LoadError::Corrupt);
        }
        let mut offsets = Vec::new();
        self.collect_list(
            u32_at(node, 28).ok_or(LoadError::Corrupt)?,
            true,
            &mut offsets,
        )?;
        offsets
            .into_iter()
            .map(|offset| {
                let key = KeyRef { offset, depth };
                Ok((self.key_name(&key)?, key))
            })
            .collect()
    }

    fn values(&self, key: &KeyRef) -> Result<Vec<Value<'_>>, LoadError> {
        let node = self.key_node(key)?;
        let count = u32_at(node, 36).ok_or(LoadError::Corrupt)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let list = self.cell(u32_at(node, 40).ok_or(LoadError::Corrupt)?)?;
        let count = usize::try_from(count).map_err(|_| LoadError::Corrupt)?;
        if count > list.len() / 4 {
            return Err(LoadError::Corrupt);
        }
        (0..count)
            .map(|i| self.value(u32_at(list, i * 4).ok_or(LoadError::Corrupt)?))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// セルを順に積み、オフセットを返す。壊れた構造を作るためのもの。
    struct Raw(Vec<u8>);

    impl Raw {
        fn new() -> Self {
            let mut data = vec![0; BASE_BLOCK_LEN];
            data[..4].copy_from_slice(b"regf");
            data[20] = 1;
            data[24] = 5;
            Self(data)
        }

        fn cell(&mut self, content: &[u8]) -> u32 {
            let offset = (self.0.len() - BASE_BLOCK_LEN) as u32;
            let size = (content.len() + 4).next_multiple_of(8);
            self.0.extend((-(size as i32)).to_le_bytes());
            self.0.extend(content);
            self.0.resize(BASE_BLOCK_LEN + offset as usize + size, 0);
            offset
        }

        fn key(&mut self, name: &str, subkeys: (u32, u32), values: (u32, u32)) -> u32 {
            let mut nk = vec![0; 76];
            nk[..2].copy_from_slice(b"nk");
            nk[2] = 0x20;
            nk[20..24].copy_from_slice(&subkeys.0.to_le_bytes());
            nk[28..32].copy_from_slice(&subkeys.1.to_le_bytes());
            nk[36..40].copy_from_slice(&values.0.to_le_bytes());
            nk[40..44].copy_from_slice(&values.1.to_le_bytes());
            nk[72..74].copy_from_slice(&(name.len() as u16).to_le_bytes());
            nk.extend(name.as_bytes());
            self.cell(&nk)
        }

        fn list(&mut self, signature: &[u8; 2], stride: usize, elements: &[u32]) -> u32 {
            let mut list = signature.to_vec();
            list.extend((elements.len() as u16).to_le_bytes());
            for element in elements {
                list.extend(element.to_le_bytes());
                list.resize(list.len() + stride - 4, 0);
            }
            self.cell(&list)
        }

        fn open(mut self, root: u32) -> Hive {
            self.0[36..40].copy_from_slice(&root.to_le_bytes());
            Hive::new(self.0).unwrap()
        }
    }

    fn names(hive: &Hive) -> Result<Vec<String>, LoadError> {
        Ok(hive
            .subkeys(&hive.root())?
            .into_iter()
            .map(|(n, _)| n)
            .collect())
    }

    #[test]
    fn reads_every_kind_of_subkey_list() {
        for (signature, stride) in [(b"li", 4), (b"lf", 8), (b"lh", 8)] {
            let mut raw = Raw::new();
            let a = raw.key("A", (0, 0), (0, 0));
            let b = raw.key("B", (0, 0), (0, 0));
            let list = raw.list(signature, stride, &[a, b]);
            let root = raw.key("ROOT", (2, list), (0, 0));
            assert_eq!(names(&raw.open(root)).unwrap(), ["A", "B"]);
        }
        let mut raw = Raw::new();
        let a = raw.key("A", (0, 0), (0, 0));
        let b = raw.key("B", (0, 0), (0, 0));
        let first = raw.list(b"lh", 8, &[a]);
        let second = raw.list(b"li", 4, &[b]);
        let index = raw.list(b"ri", 4, &[first, second]);
        let root = raw.key("ROOT", (2, index), (0, 0));
        assert_eq!(names(&raw.open(root)).unwrap(), ["A", "B"]);
    }

    #[test]
    fn rejects_nested_index_roots() {
        let mut raw = Raw::new();
        let a = raw.key("A", (0, 0), (0, 0));
        let leaf = raw.list(b"li", 4, &[a]);
        let inner = raw.list(b"ri", 4, &[leaf]);
        let outer = raw.list(b"ri", 4, &[inner]);
        let root = raw.key("ROOT", (1, outer), (0, 0));
        assert_eq!(names(&raw.open(root)), Err(LoadError::Corrupt));
    }

    #[test]
    fn stops_when_an_index_root_repeats_the_same_leaf() {
        let mut raw = Raw::new();
        let a = raw.key("A", (0, 0), (0, 0));
        let leaf = raw.list(b"li", 4, &vec![a; 60_000]);
        let index = raw.list(b"ri", 4, &vec![leaf; 60_000]);
        let root = raw.key("ROOT", (1, index), (0, 0));
        assert_eq!(names(&raw.open(root)), Err(LoadError::Corrupt));
    }

    #[test]
    fn a_cycle_ends_at_the_depth_limit() {
        let mut raw = Raw::new();
        // ルート自身を子として持つキー。
        let list_offset = 4 + 76 + 4;
        let root = raw.key("ROOT", (1, list_offset as u32 + 4), (0, 0));
        let list = raw.list(b"li", 4, &[root]);
        assert_eq!(list as usize, list_offset + 4);
        let hive = raw.open(root);
        assert!(hive.descend(&hive.root(), &["ROOT"; 32]).unwrap().is_some());
        assert!(matches!(
            hive.descend(&hive.root(), &["ROOT"; 33]),
            Err(LoadError::Corrupt)
        ));
    }

    #[test]
    fn rejects_offsets_and_sizes_outside_the_file() {
        for bad in [0xffff_ffff, 0x7fff_fff8, 0x0010_0000] {
            let mut raw = Raw::new();
            let root = raw.key("ROOT", (1, bad), (0, 0));
            assert_eq!(names(&raw.open(root)), Err(LoadError::Corrupt));

            let mut raw = Raw::new();
            let root = raw.key("ROOT", (0, 0), (1, bad));
            let hive = raw.open(root);
            assert!(matches!(hive.values(&hive.root()), Err(LoadError::Corrupt)));
            assert_eq!(names(&Raw::new().open(bad)), Err(LoadError::Corrupt));
        }
        // 一覧の要素数だけが大きい。
        let mut raw = Raw::new();
        let list = raw.cell(&[0; 8]);
        let root = raw.key("ROOT", (0, 0), (u32::MAX, list));
        let hive = raw.open(root);
        assert!(matches!(hive.values(&hive.root()), Err(LoadError::Corrupt)));
        // 大きさがファイルの終わりを越えるセルと、未使用のセル。
        for size in [i32::MIN, -1_000_000, 0, 64] {
            let mut raw = Raw::new();
            let root = raw.key("ROOT", (0, 0), (0, 0));
            let at = BASE_BLOCK_LEN + root as usize;
            raw.0[at..at + 4].copy_from_slice(&size.to_le_bytes());
            assert_eq!(names(&raw.open(root)), Err(LoadError::Corrupt), "{size}");
        }
    }

    #[test]
    fn a_short_or_foreign_file_is_not_a_hive() {
        assert!(matches!(Hive::new(vec![]), Err(LoadError::NotAHive)));
        assert!(matches!(
            Hive::new(vec![0x4d; 8192]),
            Err(LoadError::NotAHive)
        ));
        let truncated = Raw::new().0[..1024].to_vec();
        assert!(matches!(Hive::new(truncated), Err(LoadError::Corrupt)));
    }

    #[test]
    fn checksum_avoids_the_two_reserved_values() {
        assert_eq!(checksum(&[0; 512]), 1);
        let mut header = [0; 512];
        header[..4].fill(0xff);
        assert_eq!(checksum(&header), 0xffff_fffe);
    }
}
