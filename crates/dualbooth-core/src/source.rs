//! 接続情報の入力元。どの入力も読み取り専用で開く。

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use crate::hive::{Hive, log, u32_at};
use crate::model::Adapter;
use crate::regfile::RegFile;
use crate::registry::{Tree, extract};

/// 入力ファイルと、ログの適用で伸ばした後の主ファイルの上限。
pub(crate) const MAX_FILE_LEN: usize = 512 * 1024 * 1024;

const HIVE_PATH: [&str; 4] = ["Windows", "System32", "config", "SYSTEM"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// マウント済みの C ドライブのルート。
    WindowsDrive(PathBuf),
    /// SYSTEM ハイブのファイル。
    SystemHive(PathBuf),
    /// .reg ファイル。
    RegFile(PathBuf),
}

impl Source {
    pub fn path(&self) -> &Path {
        match self {
            Self::WindowsDrive(p) | Self::SystemHive(p) | Self::RegFile(p) => p,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    /// アドレス順。
    pub adapters: Vec<Adapter>,
    /// 最新でない可能性の理由。空なら警告は要らない。
    pub stale: Vec<StaleReason>,
    pub applied_log_entries: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StaleReason {
    /// 主ファイルが未反映なのに、ログがないか空。
    LogsMissing,
    /// ログの途中までしか適用できなかった。
    LogsIncomplete,
    /// ログが古い形式で、適用できない。
    LogFormatUnsupported,
    /// Windows が休止状態か、高速スタートアップで終了している。
    Hibernated,
    /// `hiberfil.sys` はあるが、読めない。
    HibernationUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    NotFound(PathBuf),
    PermissionDenied(PathBuf),
    Io(PathBuf, ErrorKind),
    NotAWindowsDrive(PathBuf),
    NotAHive,
    NotARegFile,
    Corrupt,
    TooLarge,
    NoControlSet,
    AmbiguousControlSet,
    /// `BTHPORT\Parameters\Keys` がないか、デバイスが 0 件。
    NoBluetoothKeys,
}

impl LoadError {
    fn from_io(path: &Path, error: &std::io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::NotFound(path.to_owned()),
            ErrorKind::PermissionDenied => Self::PermissionDenied(path.to_owned()),
            kind => Self::Io(path.to_owned(), kind),
        }
    }
}

pub fn load(source: &Source) -> Result<Loaded, LoadError> {
    match source {
        Source::WindowsDrive(root) => {
            let metadata = fs::metadata(root).map_err(|e| LoadError::from_io(root, &e))?;
            if !metadata.is_dir() {
                return Err(LoadError::NotAWindowsDrive(root.clone()));
            }
            let hive = resolve(root, &HIVE_PATH)?
                .ok_or_else(|| LoadError::NotAWindowsDrive(root.clone()))?;
            load_hive(&hive, Some(root))
        }
        Source::SystemHive(path) => {
            let root = windows_root(path);
            load_hive(path, root.as_deref())
        }
        Source::RegFile(path) => {
            let bytes = read_file(path, LoadError::NotARegFile)?;
            let file = RegFile::parse(&bytes)?;
            Ok(Loaded {
                adapters: extract(&file, &file.control_set()?)?,
                stale: Vec::new(),
                applied_log_entries: 0,
            })
        }
    }
}

fn load_hive(path: &Path, windows_root: Option<&Path>) -> Result<Loaded, LoadError> {
    let primary = read_file(path, LoadError::NotAHive)?;
    if !primary.starts_with(b"regf") {
        return Err(LoadError::NotAHive);
    }
    let mut logs = Vec::new();
    for extension in ["LOG1", "LOG2"] {
        if let Some(log) = sibling_log(path, extension)? {
            logs.push(read_file(&log, LoadError::Corrupt)?);
        }
    }
    let recovered = log::recover(primary, &logs)?;
    let mut stale: Vec<StaleReason> = recovered.stale.into_iter().collect();
    stale.extend(windows_root.and_then(hibernation));

    let hive = Hive::new(recovered.data)?;
    let control_set = current_control_set(&hive)?;
    Ok(Loaded {
        adapters: extract(&hive, &control_set)?,
        stale,
        applied_log_entries: recovered.applied,
    })
}

fn current_control_set(hive: &Hive) -> Result<<Hive as Tree>::Key, LoadError> {
    let root = hive.root();
    let select = hive.subkey(&root, "Select")?;
    let select = select.ok_or(LoadError::NoControlSet)?;
    let current = hive
        .values(&select)?
        .iter()
        .find(|v| v.name.eq_ignore_ascii_case("Current"))
        .and_then(|v| u32_at(v.data, 0))
        .ok_or(LoadError::NoControlSet)?;
    hive.subkey(&root, &format!("ControlSet{current:03}"))?
        .ok_or(LoadError::NoControlSet)
}

/// 通常のファイルを上限まで読む。ディレクトリなどは `not_a_file` とする。
fn read_file(path: &Path, not_a_file: LoadError) -> Result<Vec<u8>, LoadError> {
    let io_error = |e: std::io::Error| LoadError::from_io(path, &e);
    // 名前付きパイプは開くだけで止まるので、先に種類を確かめる。
    let metadata = fs::metadata(path).map_err(io_error)?;
    if !metadata.is_file() {
        return Err(not_a_file);
    }
    if metadata.len() > MAX_FILE_LEN as u64 {
        return Err(LoadError::TooLarge);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_FILE_LEN as u64 + 1).read_to_end(&mut bytes))
        .map_err(io_error)?;
    if bytes.len() > MAX_FILE_LEN {
        return Err(LoadError::TooLarge);
    }
    Ok(bytes)
}

/// 大文字・小文字を区別せずに 1 段たどる。同じ綴りのものがあれば優先する。
fn find_entry(dir: &Path, name: &str) -> std::io::Result<Option<PathBuf>> {
    let exact = dir.join(name);
    if fs::symlink_metadata(&exact).is_ok() {
        return Ok(Some(exact));
    }
    let mut found: Vec<OsString> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?.file_name();
        if entry.eq_ignore_ascii_case(name) {
            found.push(entry);
        }
    }
    found.sort();
    Ok(found.first().map(|n| dir.join(n)))
}

/// 途中の段がなければ `None`。
fn resolve(root: &Path, components: &[&str]) -> Result<Option<PathBuf>, LoadError> {
    let mut path = root.to_owned();
    for name in components {
        path = match find_entry(&path, name) {
            Ok(Some(next)) => next,
            Ok(None) => return Ok(None),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                return Ok(None);
            }
            Err(e) => return Err(LoadError::from_io(&path, &e)),
        };
    }
    Ok(Some(path))
}

/// 同じディレクトリの `<ファイル名>.LOG1` など。
fn sibling_log(path: &Path, extension: &str) -> Result<Option<PathBuf>, LoadError> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    // UTF-8 でない名前でも、綴りの同じものは探せる。
    let Some(name) = name.to_str() else {
        let mut log = path.as_os_str().to_owned();
        log.push(format!(".{extension}"));
        let log = PathBuf::from(log);
        return Ok(log.exists().then_some(log));
    };
    find_entry(dir, &format!("{name}.{extension}")).map_err(|e| LoadError::from_io(dir, &e))
}

/// `<ルート>/Windows/System32/config/SYSTEM` の形なら、そのルート。
fn windows_root(hive: &Path) -> Option<PathBuf> {
    let mut path = fs::canonicalize(hive).ok()?;
    for name in HIVE_PATH.iter().rev() {
        if !path.file_name()?.eq_ignore_ascii_case(name) {
            return None;
        }
        path.pop();
    }
    Some(path)
}

fn hibernation(root: &Path) -> Option<StaleReason> {
    let path = find_entry(root, "hiberfil.sys").ok().flatten()?;
    let mut signature = Vec::new();
    let is_file = fs::metadata(&path).is_ok_and(|m| m.is_file());
    let read = is_file
        && File::open(&path)
            .and_then(|f| f.take(4).read_to_end(&mut signature))
            .is_ok();
    if !read {
        return Some(StaleReason::HibernationUnknown);
    }
    matches!(signature.as_slice(), b"hibr" | b"HIBR").then_some(StaleReason::Hibernated)
}

/// マウント済みのファイルシステムのうち、SYSTEM ハイブがあるもの。
pub fn mounted_windows_drives() -> Vec<PathBuf> {
    windows_drives_in(Path::new("/proc/self/mountinfo"))
}

/// `/proc/self/mountinfo` と同じ書式のファイルに並ぶもののうち、SYSTEM ハイブがあるもの。
///
/// ファイルを読めなければ空。
pub fn windows_drives_in(mountinfo: &Path) -> Vec<PathBuf> {
    let Ok(mountinfo) = fs::read(mountinfo) else {
        return Vec::new();
    };
    ntfs_mount_points(&mountinfo)
        .into_iter()
        .filter(|root| matches!(resolve(root, &HIVE_PATH), Ok(Some(_))))
        .collect()
}

/// NTFS らしいもののマウント先。応答しないネットワークのものを触らないよう、種類で絞る。
fn ntfs_mount_points(mountinfo: &[u8]) -> Vec<PathBuf> {
    let mut points = Vec::new();
    for line in mountinfo.split(|&b| b == b'\n') {
        let fields: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
        let Some(separator) = fields.iter().position(|f| *f == b"-") else {
            continue;
        };
        let (Some(point), Some(fs_type)) = (fields.get(4), fields.get(separator + 1)) else {
            continue;
        };
        let is_ntfs = fs_type.starts_with(b"ntfs")
            || fs_type.starts_with(b"fuse.ntfs")
            || matches!(*fs_type, b"fuseblk" | b"ufsd");
        let point = PathBuf::from(OsString::from_vec(unescape_octal(point)));
        if is_ntfs && !points.contains(&point) {
            points.push(point);
        }
    }
    points
}

/// mountinfo は空白などを `\040` のように書く。
fn unescape_octal(field: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&b, tail)) = rest.split_first() {
        let escaped = (b == b'\\')
            .then(|| tail.get(..3))
            .flatten()
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| u8::from_str_radix(d, 8).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                rest = &tail[3..];
            }
            None => {
                out.push(b);
                rest = tail;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::render_info;
    use dualbooth_testkit::{
        ControlSetName, Encoding, FakeRegistry, HiveFiles, LogShape, RegScope, Sandbox, dirty_hive,
        windows_drive,
    };

    fn clean(registry: &FakeRegistry) -> HiveFiles {
        HiveFiles {
            primary: registry.hive(),
            log1: None,
            log2: None,
        }
    }

    fn infos(loaded: &Loaded) -> Vec<String> {
        let devices = loaded.adapters.iter().flat_map(|a| {
            a.devices.iter().map(|d| {
                let info = render_info(d.name.as_deref(), &d.keys, &[]);
                format!("{}/{} {:?}\n{info}", a.address, d.address, d.kind)
            })
        });
        devices.collect()
    }

    #[test]
    fn the_three_sources_give_the_same_devices() {
        let dir = Sandbox::new();
        for registry in [
            FakeRegistry::typical(),
            FakeRegistry::dual(),
            FakeRegistry::secure_connections(),
            FakeRegistry::unwritable(),
            FakeRegistry::long_names(),
            FakeRegistry::many(),
        ] {
            let hive = dir.path().join("SYSTEM");
            clean(&registry).write_to(&hive);
            let from_hive = load(&Source::SystemHive(hive)).unwrap();
            let reg = dir.path().join("bt.reg");
            fs::write(
                &reg,
                registry.reg(
                    RegScope::Parameters,
                    Encoding::Utf16LeBom,
                    ControlSetName::Current,
                ),
            )
            .unwrap();
            let from_reg = load(&Source::RegFile(reg)).unwrap();
            assert_eq!(from_hive, from_reg);
            assert_eq!(infos(&from_hive), infos(&from_reg));
            assert_eq!(from_hive.stale, []);
        }
    }

    #[test]
    fn finds_the_hive_regardless_of_case() {
        for upper_case in [false, true] {
            let dir = Sandbox::new();
            windows_drive(
                dir.path(),
                &clean(&FakeRegistry::typical()),
                upper_case,
                None,
            );
            let loaded = load(&Source::WindowsDrive(dir.path().to_owned())).unwrap();
            assert_eq!(loaded.adapters.len(), 1);
            assert_eq!(loaded.stale, []);
        }
    }

    #[test]
    fn logs_beside_the_file_are_found_regardless_of_case() {
        let dir = Sandbox::new();
        let files = dirty_hive(
            &FakeRegistry::empty(),
            &FakeRegistry::typical(),
            LogShape::OneLog,
        );
        fs::write(dir.path().join("copy"), &files.primary).unwrap();
        fs::write(dir.path().join("COPY.log1"), files.log1.unwrap()).unwrap();
        fs::write(dir.path().join("Copy.LOG2"), files.log2.unwrap()).unwrap();
        let loaded = load(&Source::SystemHive(dir.path().join("copy"))).unwrap();
        assert_eq!(loaded.stale, []);
        assert!(loaded.applied_log_entries >= 2);
    }

    #[test]
    fn hibernation_is_detected_from_the_drive_and_from_the_file() {
        for (signature, expected) in [
            (&b"hibr rest"[..], vec![StaleReason::Hibernated]),
            (b"HIBR", vec![StaleReason::Hibernated]),
            (b"\0\0\0\0", vec![]),
            (b"wake", vec![]),
            (b"", vec![]),
        ] {
            let dir = Sandbox::new();
            let files = clean(&FakeRegistry::typical());
            windows_drive(dir.path(), &files, true, Some(signature));
            let drive = load(&Source::WindowsDrive(dir.path().to_owned())).unwrap();
            assert_eq!(drive.stale, expected);
            let hive = resolve(dir.path(), &HIVE_PATH).unwrap().unwrap();
            assert_eq!(load(&Source::SystemHive(hive)).unwrap().stale, expected);
        }
        let dir = Sandbox::new();
        windows_drive(dir.path(), &clean(&FakeRegistry::typical()), false, None);
        fs::create_dir(dir.path().join("hiberfil.sys")).unwrap();
        let drive = load(&Source::WindowsDrive(dir.path().to_owned())).unwrap();
        assert_eq!(drive.stale, [StaleReason::HibernationUnknown]);
    }

    #[test]
    fn errors_say_what_is_wrong() {
        let dir = Sandbox::new();
        let path = |name: &str| dir.path().join(name);
        fs::write(path("text"), "text").unwrap();
        fs::write(path("empty"), FakeRegistry::empty().hive()).unwrap();
        let missing = path("missing");
        assert_eq!(
            load(&Source::SystemHive(missing.clone())),
            Err(LoadError::NotFound(missing))
        );
        assert_eq!(
            load(&Source::SystemHive(path("text"))),
            Err(LoadError::NotAHive)
        );
        assert_eq!(
            load(&Source::SystemHive(dir.path().to_owned())),
            Err(LoadError::NotAHive)
        );
        assert_eq!(
            load(&Source::RegFile(path("text"))),
            Err(LoadError::NotARegFile)
        );
        assert_eq!(
            load(&Source::SystemHive(path("empty"))),
            Err(LoadError::NoBluetoothKeys)
        );
        assert_eq!(
            load(&Source::WindowsDrive(dir.path().to_owned())),
            Err(LoadError::NotAWindowsDrive(dir.path().to_owned()))
        );
        let sparse = File::create(path("huge")).unwrap();
        sparse.set_len(MAX_FILE_LEN as u64 + 1).unwrap();
        assert_eq!(
            load(&Source::RegFile(path("huge"))),
            Err(LoadError::TooLarge)
        );
    }

    /// 壊れた入力や細工された入力でも、パニックせずにエラーか一覧を返す。
    #[test]
    fn damaged_input_never_panics() {
        // 再現できるよう、固定の種から作る乱数を使う。
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % limit as u64) as usize
        };
        let dirty = dirty_hive(
            &FakeRegistry::empty(),
            &FakeRegistry::typical(),
            LogShape::SplitAcrossTwo,
        );
        let hive = FakeRegistry::typical().hive();
        let reg = FakeRegistry::typical().reg(
            RegScope::Parameters,
            Encoding::Utf8,
            ControlSetName::Current,
        );
        let logs = [dirty.log1.unwrap(), dirty.log2.unwrap()];
        for _ in 0..300 {
            let mut damage = |bytes: &[u8]| {
                let mut bytes = bytes.to_vec();
                for _ in 0..=random(24) {
                    let at = random(bytes.len());
                    bytes[at] = [0, 0xff, 0x80, random(256) as u8][random(4)];
                }
                let cut = random(4) * random(600);
                bytes.truncate(bytes.len().saturating_sub(cut).max(1));
                bytes
            };
            let open = |bytes: Vec<u8>| {
                let hive = Hive::new(bytes)?;
                let control_set = current_control_set(&hive)?;
                extract(&hive, &control_set)
            };
            let _ = open(damage(&hive));
            let logs = [damage(&logs[0]), damage(&logs[1])];
            let _ = log::recover(dirty.primary.clone(), &logs).map(|r| open(r.data));
            let _ = RegFile::parse(&damage(&reg)).map(|f| extract(&f, &f.control_set()?));
        }
    }

    #[test]
    fn mount_points_are_unescaped_and_filtered() {
        let mountinfo = b"29 1 8:2 / / rw shared:1 - ext4 /dev/sda2 rw\n\
            40 29 8:3 / /mnt/my\\040disk ro,relatime shared:2 master:3 - ntfs3 /dev/sda3 ro\n\
            41 29 8:4 / /mnt/c rw - fuseblk /dev/sda4 rw\n\
            42 29 8:4 / /mnt/c rw - fuseblk /dev/sda4 rw\n\
            43 29 0:50 / /mnt/net rw - nfs4 host:/ rw\n\
            44 29 0:51 / /mnt/auto rw - autofs systemd-1 rw,direct\n\
            broken line\n";
        assert_eq!(
            ntfs_mount_points(mountinfo),
            [PathBuf::from("/mnt/my disk"), PathBuf::from("/mnt/c")]
        );
    }
}
