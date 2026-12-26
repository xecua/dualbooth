//! トランザクションログの適用。主ファイルは変えず、メモリ上の写しに適用する。

use super::marvin32::marvin32;
use super::{BASE_BLOCK_LEN, HEADER_LEN, Header, u32_at, update_checksum};
use crate::source::{LoadError, MAX_FILE_LEN, StaleReason};

const SECTOR: usize = 512;
const PAGE: usize = 4096;
const ENTRY_HEADER_LEN: usize = 40;
const LOG_NEW_FORMAT: u32 = 6;
const LOG_OLD_FORMATS: [u32; 2] = [1, 2];

/// ログを適用した後の主ファイル。鍵を含むので `Debug` を実装しない。
pub(crate) struct Recovered {
    pub data: Vec<u8>,
    pub stale: Option<StaleReason>,
    pub applied: usize,
}

struct Entry<'a> {
    sequence: u32,
    size: usize,
    bins_size: usize,
    /// 主ファイルの中での位置と内容。
    pages: Vec<(usize, &'a [u8])>,
}

impl<'a> Entry<'a> {
    /// `data` の先頭にある正しいエントリ。`hashed` に、ハッシュを計算したバイト数を足す。
    fn parse(data: &'a [u8], hashed: &mut usize) -> Option<Self> {
        if !data.starts_with(b"HvLE") {
            return None;
        }
        let size = usize::try_from(u32_at(data, 4)?).ok()?;
        let bins_size = usize::try_from(u32_at(data, 16)?).ok()?;
        if size < ENTRY_HEADER_LEN
            || !size.is_multiple_of(SECTOR)
            || !bins_size.is_multiple_of(PAGE)
        {
            return None;
        }
        let entry = data.get(..size)?;
        let hash_at = |offset: usize| {
            Some(u64::from_le_bytes(
                entry.get(offset..offset + 8)?.try_into().ok()?,
            ))
        };
        if hash_at(32)? != marvin32(&entry[..32]) {
            return None;
        }
        *hashed = hashed.saturating_add(size);
        if hash_at(24)? != marvin32(&entry[ENTRY_HEADER_LEN..]) {
            return None;
        }

        let count = usize::try_from(u32_at(entry, 20)?).ok()?;
        let references = entry
            .get(ENTRY_HEADER_LEN..)?
            .get(..count.checked_mul(8)?)?;
        let mut position = ENTRY_HEADER_LEN + references.len();
        let mut pages = Vec::with_capacity(count);
        for reference in references.as_chunks::<8>().0 {
            let offset = usize::try_from(u32_at(reference, 0)?).ok()?;
            let len = usize::try_from(u32_at(reference, 4)?).ok()?;
            if offset.checked_add(len)? > bins_size {
                return None;
            }
            pages.push((
                BASE_BLOCK_LEN + offset,
                entry.get(position..position.checked_add(len)?)?,
            ));
            position += len;
        }
        Some(Self {
            sequence: u32_at(entry, 12)?,
            size,
            bins_size,
            pages,
        })
    }
}

struct Log<'a> {
    data: &'a [u8],
    header: Header,
}

impl<'a> Log<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        let header = Header::parse(data).filter(|h| h.checksum_ok)?;
        Some(Self { data, header })
    }

    /// 先頭から連続する正しいエントリと、読み終えた位置。
    fn entries(&self) -> (Vec<Entry<'a>>, usize) {
        let mut entries: Vec<Entry<'a>> = Vec::new();
        let mut position = HEADER_LEN;
        let mut expected = self.header.primary;
        while let Some(rest) = self.data.get(position..) {
            match Entry::parse(rest, &mut 0) {
                Some(entry) if entry.sequence == expected => {
                    expected = expected.wrapping_add(1);
                    position += entry.size;
                    entries.push(entry);
                }
                _ => break,
            }
        }
        (entries, position)
    }

    /// `position` に、番号は `sequence` だが正しくないエントリ（書きかけ）があるか。
    fn is_torn_at(&self, position: usize, sequence: u32) -> bool {
        let rest = self.data.get(position..).unwrap_or_default();
        rest.starts_with(b"HvLE")
            && u32_at(rest, 12) == Some(sequence)
            && Entry::parse(rest, &mut 0).is_none()
    }

    /// `sequence` より大きい番号の正しいエントリが、どこかに残っているか。
    fn has_entry_after(&self, sequence: u32) -> bool {
        // ハッシュだけが誤った巨大なエントリを並べた入力で、計算量が膨らまないようにする。
        let budget = self.data.len().saturating_mul(4);
        let mut hashed = 0;
        let mut position = HEADER_LEN;
        while let Some(rest) = self.data.get(position..).filter(|r| !r.is_empty()) {
            if hashed > budget {
                return true;
            }
            position += match Entry::parse(rest, &mut hashed) {
                Some(entry) if entry.sequence > sequence => return true,
                Some(entry) => entry.size,
                None => SECTOR,
            };
        }
        false
    }
}

/// Windows 8.1 以降の SYSTEM には、.LOG1 と .LOG2 の両方がある。
const LOG_COUNT: usize = 2;

/// 主ファイルが未反映（dirty）なら、隣のログを適用する。
///
/// `logs` は .LOG1 と .LOG2 のうち、あるものの内容。足りなければ、写し忘れとみなす。
pub(crate) fn recover(primary: Vec<u8>, logs: &[Vec<u8>]) -> Result<Recovered, LoadError> {
    recover_with_limit(primary, logs, MAX_FILE_LEN)
}

fn recover_with_limit(
    mut data: Vec<u8>,
    logs: &[Vec<u8>],
    max_len: usize,
) -> Result<Recovered, LoadError> {
    let header = Header::parse(&data).ok_or(LoadError::NotAHive)?;
    // 種別 0 が主ファイル。base block が壊れているときは、種別も当てにならない。
    if header.checksum_ok && header.file_type != 0 {
        return Err(LoadError::NotAHive);
    }
    if data.len() < BASE_BLOCK_LEN {
        return Err(LoadError::Corrupt);
    }
    let unchanged = |data, stale| {
        Ok(Recovered {
            data,
            stale,
            applied: 0,
        })
    };
    if !header.is_dirty() {
        return unchanged(data, None);
    }

    let parsed: Vec<Log<'_>> = logs.iter().filter_map(|l| Log::parse(l)).collect();
    let mut usable: Vec<&Log<'_>> = parsed
        .iter()
        .filter(|l| l.header.file_type == LOG_NEW_FORMAT)
        .collect();
    usable.sort_by_key(|l| l.header.primary);
    let new_logs = usable.clone();

    if header.checksum_ok {
        if logs.iter().all(Vec::is_empty) {
            return unchanged(data, Some(StaleReason::LogsMissing));
        }
        let has_old = parsed
            .iter()
            .any(|l| LOG_OLD_FORMATS.contains(&l.header.file_type));
        if usable.is_empty() && has_old {
            return unchanged(data, Some(StaleReason::LogFormatUnsupported));
        }
        // 主ファイルに反映済みのログを外す。
        usable.retain(|l| l.header.primary >= header.secondary);
    } else {
        // base block が壊れているので、最も新しいログの写しで補う。
        let latest = usable.pop().ok_or(LoadError::Corrupt)?;
        data[..HEADER_LEN].copy_from_slice(&latest.data[..HEADER_LEN]);
        data[28..32].copy_from_slice(&0u32.to_le_bytes());
        usable = vec![latest];
    }

    // 使えないログに何が入っていたかは分からないので、もう片方を適用できても知らせる。
    // 0 バイトのログは未使用とみなす。ただし base block を補ったときは、残ったログが最新の
    // ものか確かめられないので、0 バイトでも知らせる。
    let empty_logs = logs.iter().filter(|l| l.is_empty()).count();
    let ignorable_logs = if header.checksum_ok { empty_logs } else { 0 };
    let has_unusable_log = new_logs.len() + ignorable_logs < LOG_COUNT;
    // 番号がつながらずに適用しないログも含めて、先に全部を読む。
    let usable: Vec<_> = usable.into_iter().map(|l| (l, l.entries())).collect();
    let has_unreadable_log = usable.iter().any(|(_, (entries, _))| entries.is_empty());

    let mut applied = 0;
    let mut last = None;
    let mut ends = Vec::new();
    for (log, (entries, end)) in &usable {
        if last.is_some_and(|last: u32| log.header.primary != last.wrapping_add(1)) {
            break;
        }
        ends.push((log, *end));
        for entry in entries {
            apply(&mut data, entry, max_len)?;
            last = Some(entry.sequence);
            applied += 1;
        }
        if entries.is_empty() {
            break;
        }
    }

    let incomplete = has_unusable_log
        || has_unreadable_log
        || match last {
            None => true,
            Some(last) => {
                ends.iter()
                    .any(|(log, end)| log.is_torn_at(*end, last.wrapping_add(1)))
                    || new_logs.iter().any(|log| log.has_entry_after(last))
            }
        };
    if let Some(last) = last {
        data[4..8].copy_from_slice(&last.to_le_bytes());
        data[8..12].copy_from_slice(&last.to_le_bytes());
    }
    update_checksum(&mut data);
    Ok(Recovered {
        data,
        stale: incomplete.then_some(StaleReason::LogsIncomplete),
        applied,
    })
}

fn apply(data: &mut Vec<u8>, entry: &Entry<'_>, max_len: usize) -> Result<(), LoadError> {
    let len = BASE_BLOCK_LEN + entry.bins_size;
    if len > max_len {
        return Err(LoadError::TooLarge);
    }
    if data.len() < len {
        data.resize(len, 0);
    }
    for (offset, page) in &entry.pages {
        data[*offset..*offset + page.len()].copy_from_slice(page);
    }
    let bins_size = u32::try_from(entry.bins_size).map_err(|_| LoadError::TooLarge)?;
    data[40..44].copy_from_slice(&bins_size.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive::Hive;
    use crate::model::Adapter;
    use crate::registry::{Tree, extract};
    use dualbooth_testkit::{FakeRegistry, HiveFiles, LogShape, dirty_hive};

    fn files(shape: LogShape) -> HiveFiles {
        dirty_hive(&FakeRegistry::empty(), &FakeRegistry::typical(), shape)
    }

    fn adapters(data: Vec<u8>) -> Vec<Adapter> {
        let hive = Hive::new(data).unwrap();
        let control_set = hive.subkey(&hive.root(), "ControlSet001").unwrap();
        extract(&hive, &control_set.unwrap()).unwrap()
    }

    fn recover_files(files: &HiveFiles) -> Result<Recovered, LoadError> {
        let logs: Vec<Vec<u8>> = [&files.log1, &files.log2]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        recover(files.primary.clone(), &logs)
    }

    #[test]
    fn applies_every_complete_shape_without_a_warning() {
        let expected = adapters(FakeRegistry::typical().hive());
        for shape in [
            LogShape::OneLog,
            LogShape::SplitAcrossTwo,
            LogShape::WithOldEntries,
            LogShape::BadPrimaryChecksum,
        ] {
            let recovered = recover_files(&files(shape)).unwrap();
            assert_eq!(recovered.stale, None, "{shape:?}");
            assert!(recovered.applied >= 2, "{shape:?}");
            assert!(!Header::parse(&recovered.data).unwrap().is_dirty());
            assert_eq!(adapters(recovered.data), expected, "{shape:?}");
        }
    }

    #[test]
    fn reports_why_the_content_may_be_old() {
        for (shape, reason) in [
            (LogShape::Missing, StaleReason::LogsMissing),
            (LogShape::Empty, StaleReason::LogsMissing),
            (LogShape::TornLastEntry, StaleReason::LogsIncomplete),
            (LogShape::Gap, StaleReason::LogsIncomplete),
            (LogShape::OldFormat, StaleReason::LogFormatUnsupported),
        ] {
            let recovered = recover_files(&files(shape)).unwrap();
            assert_eq!(recovered.stale, Some(reason), "{shape:?}");
        }
    }

    /// 設計書 §3.8 の「片方のログだけを使えない場合」のうち、警告するもの。
    #[test]
    fn one_unusable_log_is_reported_even_if_the_other_is_applied() {
        type Damage = fn(Vec<u8>) -> Option<Vec<u8>>;
        let damages: [(&str, Damage); 5] = [
            ("ファイルがない", |_| None),
            ("512 バイト未満", |log| {
                Some(log[..HEADER_LEN - 1].to_vec())
            }),
            ("チェックサムの誤り", |mut log| {
                log[100] ^= 1;
                Some(log)
            }),
            ("種別が 6 以外", |mut log| {
                log[28] = 1;
                update_checksum(&mut log);
                Some(log)
            }),
            (
                "先頭は正しいがエントリを読めない",
                |mut log| {
                    log[HEADER_LEN..].fill(0);
                    Some(log)
                },
            ),
        ];
        for (name, damage) in damages {
            for is_log1 in [true, false] {
                let mut files = files(LogShape::SplitAcrossTwo);
                let log = if is_log1 {
                    &mut files.log1
                } else {
                    &mut files.log2
                };
                *log = damage(log.take().unwrap());
                let recovered = recover_files(&files).unwrap();
                let case = format!("{name}、LOG1 が使えない: {is_log1}");
                assert_eq!(recovered.stale, Some(StaleReason::LogsIncomplete), "{case}");
                // 番号の小さい LOG2 が読めないときは、続きも適用しない。
                let stops = name.starts_with("先頭は正しい") && !is_log1;
                assert_eq!(recovered.applied, usize::from(!stops), "{case}");
            }
        }
    }

    /// 実機の Windows では、正常な状態でも片方が 0 バイトのことがある。
    #[test]
    fn an_empty_log_alone_is_not_a_reason_to_warn() {
        for is_log1 in [true, false] {
            let mut files = files(LogShape::SplitAcrossTwo);
            let log = if is_log1 {
                &mut files.log1
            } else {
                &mut files.log2
            };
            *log = Some(vec![]);
            let recovered = recover_files(&files).unwrap();
            assert_eq!((recovered.applied, recovered.stale), (1, None));
        }
        // もう片方に別の問題があれば、その理由で知らせる。
        let mut torn = files(LogShape::TornLastEntry);
        torn.log2 = Some(vec![]);
        let recovered = recover_files(&torn).unwrap();
        assert_eq!(recovered.stale, Some(StaleReason::LogsIncomplete));
        // 補う記録が 1 つもなければ、片方がファイルごとなくても同じ。
        for log2 in [Some(vec![]), None] {
            let mut empty = files(LogShape::Empty);
            empty.log2 = log2;
            let recovered = recover_files(&empty).unwrap();
            assert_eq!(recovered.stale, Some(StaleReason::LogsMissing));
        }
    }

    #[test]
    fn an_unusable_log_is_reported_after_the_base_block_is_recovered() {
        for log1 in [None, Some(vec![]), Some(vec![0; 4096])] {
            let mut files = files(LogShape::BadPrimaryChecksum);
            files.log1 = log1;
            let recovered = recover_files(&files).unwrap();
            assert_eq!(recovered.stale, Some(StaleReason::LogsIncomplete));
            assert_eq!(recovered.applied, 2);
        }
    }

    /// 番号がつながらず、適用の対象にならなかったログも調べる。
    #[test]
    fn an_unreadable_log_beyond_a_gap_is_reported() {
        let mut files = files(LogShape::Gap);
        files.log2.as_mut().unwrap().truncate(HEADER_LEN);
        let recovered = recover_files(&files).unwrap();
        assert_eq!(recovered.applied, 1);
        assert_eq!(recovered.stale, Some(StaleReason::LogsIncomplete));
    }

    /// Windows も適用しないログ。後ろに新しい番号のエントリが続いていても同じ。
    #[test]
    fn a_log_older_than_the_primary_file_is_not_reported() {
        let mut files = files(LogShape::WithOldEntries);
        let log1 = files.log1.clone().unwrap();
        let first = Entry::parse(&log1[HEADER_LEN..], &mut 0).unwrap();
        let old = files.log2.as_mut().unwrap();
        old.extend(&log1[HEADER_LEN..HEADER_LEN + first.size]);
        let recovered = recover_files(&files).unwrap();
        assert_eq!((recovered.applied, recovered.stale), (2, None));
    }

    #[test]
    fn a_clean_hive_ignores_its_logs() {
        let mut files = files(LogShape::OneLog);
        files.primary = FakeRegistry::empty().hive();
        let recovered = recover_files(&files).unwrap();
        assert_eq!((recovered.applied, recovered.stale), (0, None));
        assert!(recovered.data == files.primary);
    }

    #[test]
    fn a_broken_base_block_without_a_usable_log_is_corrupt() {
        let mut files = files(LogShape::BadPrimaryChecksum);
        files.log1 = None;
        files.log2 = None;
        assert!(matches!(recover_files(&files), Err(LoadError::Corrupt)));
    }

    #[test]
    fn a_log_whose_first_entry_is_broken_applies_nothing() {
        let mut files = files(LogShape::OneLog);
        let log = files.log1.as_mut().unwrap();
        log[HEADER_LEN + 100] ^= 1;
        let recovered = recover_files(&files).unwrap();
        assert_eq!(recovered.applied, 0);
        assert_eq!(recovered.stale, Some(StaleReason::LogsIncomplete));
    }

    #[test]
    fn growth_beyond_the_limit_is_refused() {
        let files = files(LogShape::OneLog);
        let logs = [files.log1.unwrap()];
        let result = recover_with_limit(files.primary, &logs, 8192);
        assert!(matches!(result, Err(LoadError::TooLarge)));
    }

    #[test]
    fn a_log_file_is_not_a_hive() {
        let log = files(LogShape::OneLog).log1.unwrap();
        assert!(matches!(recover(log, &[]), Err(LoadError::NotAHive)));
    }

    /// 実物のログでの確認。`notatin` のリポジトリの `test_data` を
    /// `DUALBOOTH_REAL_HIVE_DIR` で指定して実行する。
    #[test]
    #[ignore = "実物のハイブが必要"]
    fn applies_a_real_log() {
        let dir = std::env::var_os("DUALBOOTH_REAL_HIVE_DIR").expect("DUALBOOTH_REAL_HIVE_DIR");
        let read = |name: &str| std::fs::read(std::path::Path::new(&dir).join(name)).unwrap();
        let logs = [read("system.LOG1"), read("system.LOG2")];
        let recovered = recover(read("system"), &logs).unwrap();
        assert_eq!(recovered.applied, 10);
        assert_eq!(Header::parse(&recovered.data).unwrap().primary, 4073);
        assert_eq!(recovered.stale, None);
    }
}
