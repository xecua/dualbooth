//! 未反映の主ファイルとトランザクションログの生成。

use std::fs;
use std::path::{Path, PathBuf};

use crate::registry::FakeRegistry;

const PAGE: usize = 4096;
const SECTOR: usize = 512;
/// 主ファイルに反映が終わっている番号。
const FLUSHED: u32 = 10;
/// ログの最初のエントリの番号。
const FIRST: u32 = 11;

#[derive(Clone)]
pub struct HiveFiles {
    pub primary: Vec<u8>,
    pub log1: Option<Vec<u8>>,
    pub log2: Option<Vec<u8>>,
}

impl HiveFiles {
    /// `<path>`、`<path>.LOG1`、`<path>.LOG2` に書く。
    pub fn write_to(&self, path: &Path) {
        self.write_with_suffixes(path, [".LOG1", ".LOG2"]);
    }

    fn write_with_suffixes(&self, path: &Path, suffixes: [&str; 2]) {
        fs::write(path, &self.primary).expect("主ファイルを書ける");
        for (log, suffix) in [&self.log1, &self.log2].into_iter().zip(suffixes) {
            if let Some(log) = log {
                let mut name = path.as_os_str().to_owned();
                name.push(suffix);
                fs::write(PathBuf::from(name), log).expect("ログを書ける");
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogShape {
    /// 変更は LOG1 の 2 エントリだけにある。LOG2 には、適用済みのエントリだけがある。
    OneLog,
    /// 2 つのログに分かれる。先に適用するのは LOG2 のほう。
    SplitAcrossTwo,
    /// 新しいエントリの後ろに、適用済みの古いエントリが残っている。
    WithOldEntries,
    /// 主ファイルの base block が壊れている。
    BadPrimaryChecksum,
    /// ログのファイルがない。
    Missing,
    /// ログのファイルはあるが空。
    Empty,
    /// 最後のエントリが書きかけ。それより前のエントリで `after` の内容になる。
    TornLastEntry,
    /// 途中の番号のエントリがない。それより前のエントリで `after` の内容になる。
    Gap,
    /// Windows 8 以前の形式のログ。
    OldFormat,
}

/// 変更したページの、hive bins data の中での位置と内容。
type Page<'a> = (usize, &'a [u8]);

/// 主ファイルは `before` のまま、`after` までの変更がログにだけある状態を作る。
pub fn dirty_hive(before: &FakeRegistry, after: &FakeRegistry, shape: LogShape) -> HiveFiles {
    let before = before.hive();
    let after = after.hive();
    // 主ファイルの base block は変えないので、ルートの位置は同じでなければならない。
    assert_eq!(before[36..40], after[36..40], "ルートの位置が違う");

    let bins = &after[PAGE..];
    let pages: Vec<Page<'_>> = bins
        .chunks(PAGE)
        .enumerate()
        .map(|(i, page)| (i * PAGE, page))
        .filter(|&(offset, page)| before.get(PAGE + offset..PAGE + offset + PAGE) != Some(page))
        .collect();
    assert!(pages.len() >= 2, "変更が 1 ページに収まっている");
    let (front, back) = pages.split_at(pages.len() / 2);

    let entry = |sequence, pages: &[Page<'_>]| log_entry(sequence, bins.len(), pages);
    let log = |first: u32, entries: &[Vec<u8>]| {
        let mut log = base_block(&after, first, first, 6);
        log.extend(entries.concat());
        log
    };
    let full = || log(FIRST, &[entry(FIRST, front), entry(FIRST + 1, back)]);
    // 適用済みの内容。適用すると `before` に戻ってしまう。
    let old_page: Page<'_> = (0, &before[PAGE..2 * PAGE]);
    let old = |sequence| entry(sequence, &[old_page]);
    // 正しい形式だが、適用済みのエントリしかないログ。Windows も適用しない。
    let flushed = || log(FIRST - 3, &[old(FIRST - 3), old(FIRST - 2)]);

    let mut primary = before.clone();
    primary[..SECTOR].copy_from_slice(&base_block(&before, FIRST, FLUSHED, 0));

    let (log1, log2) = match shape {
        LogShape::OneLog => (Some(full()), Some(flushed())),
        LogShape::SplitAcrossTwo => (
            Some(log(FIRST + 1, &[entry(FIRST + 1, back)])),
            Some(log(FIRST, &[entry(FIRST, front)])),
        ),
        LogShape::WithOldEntries => (
            Some([full(), old(FIRST - 5), old(FIRST - 4)].concat()),
            Some(flushed()),
        ),
        LogShape::BadPrimaryChecksum => {
            primary[36..40].fill(0xff);
            (
                Some(log(FIRST - 2, &[old(FIRST - 2), old(FIRST - 1)])),
                Some(full()),
            )
        }
        LogShape::Missing => (None, None),
        LogShape::Empty => (Some(vec![]), Some(vec![])),
        LogShape::TornLastEntry => {
            let mut torn = entry(FIRST + 1, back);
            let half = torn.len() / 2;
            torn[half..].fill(0);
            (
                Some(log(FIRST, &[entry(FIRST, &pages), torn])),
                Some(flushed()),
            )
        }
        LogShape::Gap => (
            Some(log(FIRST, &[entry(FIRST, &pages)])),
            Some(log(FIRST + 2, &[entry(FIRST + 2, back)])),
        ),
        LogShape::OldFormat => (Some(old_format_log(&after, &pages)), Some(vec![])),
    };
    HiveFiles {
        primary,
        log1,
        log2,
    }
}

/// `hive` の base block の先頭 512 バイトを、番号と種別を変えて写す。
fn base_block(hive: &[u8], primary: u32, secondary: u32, file_type: u32) -> Vec<u8> {
    let mut block = hive[..SECTOR].to_vec();
    block[4..8].copy_from_slice(&primary.to_le_bytes());
    block[8..12].copy_from_slice(&secondary.to_le_bytes());
    block[28..32].copy_from_slice(&file_type.to_le_bytes());
    let mut sum = 0_u32;
    for word in block[..508].chunks(4) {
        sum ^= u32::from_le_bytes(word.try_into().expect("4 バイト"));
    }
    if sum == 0 {
        sum = 1;
    } else if sum == u32::MAX {
        sum = u32::MAX - 1;
    }
    block[508..].copy_from_slice(&sum.to_le_bytes());
    block
}

fn log_entry(sequence: u32, bins_size: usize, pages: &[Page<'_>]) -> Vec<u8> {
    let mut body = Vec::new();
    for (offset, page) in pages {
        body.extend((*offset as u32).to_le_bytes());
        body.extend((page.len() as u32).to_le_bytes());
    }
    for (_, page) in pages {
        body.extend(*page);
    }
    let size = (40 + body.len()).next_multiple_of(SECTOR);
    body.resize(size - 40, 0);

    let mut entry = b"HvLE".to_vec();
    for field in [
        size as u32,
        0,
        sequence,
        bins_size as u32,
        pages.len() as u32,
    ] {
        entry.extend(field.to_le_bytes());
    }
    entry.extend(marvin32(&body).to_le_bytes());
    let header_hash = marvin32(&entry);
    entry.extend(header_hash.to_le_bytes());
    entry.extend(body);
    entry
}

/// base block、変更したセクターを示すビット列（`DIRT`）、変更したセクター。
fn old_format_log(after: &[u8], pages: &[Page<'_>]) -> Vec<u8> {
    let mut log = base_block(after, FIRST, FIRST, 1);
    let mut bitmap = vec![0_u8; (after.len() - PAGE) / SECTOR / 8];
    for (offset, _) in pages {
        bitmap[offset / SECTOR / 8] = 0xff;
    }
    log.extend(b"DIRT");
    log.extend(bitmap);
    log.resize(log.len().next_multiple_of(SECTOR), 0);
    for (_, page) in pages {
        log.extend(*page);
    }
    log
}

/// `Windows/System32/config/SYSTEM` を作る。`upper_case` なら `WINDOWS/SYSTEM32/CONFIG/system`。
pub fn windows_drive(dir: &Path, files: &HiveFiles, upper_case: bool, hiberfil: Option<&[u8]>) {
    let (config, hive, suffixes) = if upper_case {
        ("WINDOWS/SYSTEM32/CONFIG", "system", [".log1", ".log2"])
    } else {
        ("Windows/System32/config", "SYSTEM", [".LOG1", ".LOG2"])
    };
    let config = dir.join(config);
    fs::create_dir_all(&config).expect("ディレクトリを作れる");
    files.write_with_suffixes(&config.join(hive), suffixes);
    if let Some(content) = hiberfil {
        fs::write(dir.join("hiberfil.sys"), content).expect("hiberfil.sys を書ける");
    }
}

/// core とは別に書いた Marvin32。期待値は core と同じ設計書の表。
fn marvin32(data: &[u8]) -> u64 {
    let mut padded = data.to_vec();
    padded.push(0x80);
    while !padded.len().is_multiple_of(4) {
        padded.push(0);
    }
    let words = padded
        .chunks(4)
        .map(|w| w.iter().rev().fold(0_u32, |n, &b| n << 8 | u32::from(b)))
        .chain([0]);
    let (low, high) = words.fold((0x7a4e_55c5_u32, 0x82ef_4d88_u32), |(p0, p1), word| {
        let a = p0.wrapping_add(word);
        let b = p1 ^ a;
        let c = a.rotate_left(20).wrapping_add(b);
        let d = b.rotate_left(9) ^ c;
        let e = c.rotate_left(27).wrapping_add(d);
        (e, d.rotate_left(19))
    });
    (u64::from(high) << 32) + u64::from(low)
}

#[cfg(test)]
mod tests {
    use super::marvin32;

    #[test]
    fn marvin32_matches_the_documented_values() {
        assert_eq!(marvin32(&[]), 0xb39e_fca4_0396_6e08);
        assert_eq!(marvin32(&[0, 1, 2, 3, 4]), 0x8733_f5fc_9359_f08c);
        let bytes: Vec<u8> = (0..32).collect();
        assert_eq!(marvin32(&bytes), 0xc64f_eee4_25c2_e24c);
    }
}
