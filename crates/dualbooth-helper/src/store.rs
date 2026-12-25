//! `/var/lib/bluetooth` とバックアップ先への書き込み。
//!
//! ルートからディレクトリの fd をたどり、どの段でもシンボリックリンクを開かない。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use dualbooth_core::protocol::{
    DeviceRequest, DeviceResult, HelperEvent, PrepareCode, ServicesResult,
};
use dualbooth_core::{BdAddr, CarriedServices, carried_services, render_info};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, flock, fstat, fsync,
    mkdirat, openat, renameat, renameat_with, unlinkat,
};
use rustix::io::Errno;

use crate::service::Snapshot;
use crate::{BACKUPS, Layout, restore};

const TMP_PREFIX: &str = ".dualbooth-tmp-";
const INFO: &str = "info";
const RESTORE_SCRIPT: &str = "restore.sh";
/// 元の info の上限。BlueZ が書くものは数 KB に収まる。
const MAX_OLD_INFO: u64 = 16 * 1024 * 1024;
/// 自分の一時ディレクトリは 2 段。
const MAX_REMOVE_DEPTH: u32 = 4;

/// 何も書かずに終わる理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    /// シンボリックリンク、想定外の所有者や権限など。
    Unsafe,
    Failed(PrepareCode),
}

impl From<Errno> for StoreError {
    fn from(errno: Errno) -> Self {
        match errno {
            // O_NOFOLLOW か O_DIRECTORY に反した。
            Errno::LOOP | Errno::NOTDIR => Self::Unsafe,
            Errno::NOSPC | Errno::DQUOT => Self::Failed(PrepareCode::NoSpace),
            Errno::ROFS => Self::Failed(PrepareCode::ReadOnly),
            _ => Self::Failed(PrepareCode::Io),
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Errno::from_io_error(&error).map_or(Self::Failed(PrepareCode::Io), Self::from)
    }
}

type Result<T, E = StoreError> = std::result::Result<T, E>;

const DIR_MODE: Mode = Mode::RWXU;

fn open_dir(parent: BorrowedFd<'_>, name: impl rustix::path::Arg) -> Result<OwnedFd, Errno> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(parent, name, flags, Mode::empty())
}

/// なければ `None`。
fn try_open_dir(parent: BorrowedFd<'_>, name: &str) -> Result<Option<OwnedFd>, Errno> {
    match open_dir(parent, name) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::NOENT) => Ok(None),
        Err(errno) => Err(errno),
    }
}

/// なければ 0700 で作る。2 つ目の値は、作ったか。
fn open_or_create_dir(parent: BorrowedFd<'_>, name: &str) -> Result<(OwnedFd, bool), Errno> {
    if let Some(fd) = try_open_dir(parent, name)? {
        return Ok((fd, false));
    }
    mkdirat(parent, name, DIR_MODE)?;
    Ok((open_dir(parent, name)?, true))
}

fn create_file(dir: BorrowedFd<'_>, name: &str, mode: Mode, content: &[u8]) -> Result<()> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(openat(dir, name, flags, mode)?);
    file.write_all(content)?;
    file.sync_all()?;
    Ok(())
}

/// ほかの利用者が中身を差し替えられないディレクトリか。
fn check_private(dir: BorrowedFd<'_>) -> Result<()> {
    let stat = fstat(dir)?;
    let is_owned = stat.st_uid == rustix::process::geteuid().as_raw();
    if is_owned && stat.st_mode & 0o022 == 0 {
        Ok(())
    } else {
        Err(StoreError::Unsafe)
    }
}

/// 取得済みの排他ロック。`Drop` で解除する。
///
/// `flock` は fd ではなく、開いたファイルそのものに付く。fork の直後の子は、exec するまで
/// 同じファイルを開いているので、fd を閉じるだけではロックがすぐに外れないことがある。
#[derive(Debug)]
pub struct Lock(OwnedFd);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

/// 排他ロックを取る。別の補助コマンドが動作中なら `None`。
pub fn lock(state: &Path, name: &str) -> Result<Option<Lock>> {
    let dir = match open_dir(CWD, state) {
        Err(Errno::NOENT) => {
            mkdirat(CWD, state, DIR_MODE)?;
            open_dir(CWD, state)?
        }
        result => result?,
    };
    check_private(dir.as_fd())?;
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = openat(&dir, name, flags, Mode::RUSR | Mode::WUSR)?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(Lock(file))),
        Err(Errno::WOULDBLOCK) => Ok(None),
        Err(errno) => Err(errno.into()),
    }
}

/// デバイスのディレクトリにある info の内容。なければ `None`。
fn read_info(adapter: BorrowedFd<'_>, device: &str) -> Result<Option<Vec<u8>>> {
    let Some(dir) = try_open_dir(adapter, device)? else {
        return Ok(None);
    };
    // 名前付きパイプでも止まらないように開き、種類を確かめてから読む。
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match openat(&dir, INFO, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(errno) => return Err(errno.into()),
    };
    let stat = fstat(&file)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
        return Err(StoreError::Unsafe);
    }
    let mut content = Vec::new();
    file.take(MAX_OLD_INFO + 1).read_to_end(&mut content)?;
    if content.len() as u64 > MAX_OLD_INFO {
        return Err(StoreError::Unsafe);
    }
    Ok(Some(content))
}

/// 中身ごと消す。シンボリックリンクはたどらず、リンク自体を消す。
fn remove_tree(parent: BorrowedFd<'_>, name: &str, depth: u32) {
    if depth == 0 {
        return;
    }
    let Ok(dir) = open_dir(parent, name) else {
        return;
    };
    for entry in entries(dir.as_fd()) {
        if unlinkat(&dir, entry.as_str(), AtFlags::empty()).is_err() {
            remove_tree(dir.as_fd(), &entry, depth - 1);
        }
    }
    let _ = unlinkat(parent, name, AtFlags::REMOVEDIR);
}

fn entries(dir: BorrowedFd<'_>) -> Vec<String> {
    let Ok(dir) = Dir::read_from(dir) else {
        return Vec::new();
    };
    dir.filter_map(|entry| Some(entry.ok()?.file_name().to_str().ok()?.to_owned()))
        .filter(|name| name != "." && name != "..")
        .collect()
}

pub(crate) fn random_hex() -> Option<String> {
    let mut bytes = [0_u8; 8];
    let filled = rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty()).ok()?;
    (filled == bytes.len()).then(|| format!("{:016x}", u64::from_ne_bytes(bytes)))
}

/// 置き換えなしに移す。`renameat2` を使えないファイルシステムでは、確かめてから移す。
fn rename_new(
    from: BorrowedFd<'_>,
    from_name: &str,
    to: BorrowedFd<'_>,
    to_name: &str,
) -> Result<(), Errno> {
    match renameat_with(from, from_name, to, to_name, RenameFlags::NOREPLACE) {
        Err(Errno::INVAL | Errno::NOSYS) => {
            match rustix::fs::statat(to, to_name, AtFlags::SYMLINK_NOFOLLOW) {
                Err(Errno::NOENT) => renameat(from, from_name, to, to_name),
                Ok(_) => Err(Errno::EXIST),
                Err(errno) => Err(errno),
            }
        }
        result => result,
    }
}

/// BlueZ の保存場所。
pub struct Store {
    root: OwnedFd,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let root = open_dir(CWD, path)?;
        check_private(root.as_fd())?;
        Ok(Self { root })
    }

    /// 書き込む前に、対象の全段を開いて確かめる。1 つでも安全でなければ全体をやめる。
    pub fn check(&self, devices: &[DeviceRequest]) -> Result<()> {
        for device in devices {
            let Some(adapter) = try_open_dir(self.root.as_fd(), &device.adapter.to_string())?
            else {
                continue;
            };
            read_info(adapter.as_fd(), &device.address.to_string())?;
        }
        Ok(())
    }

    /// 前回の異常終了で残った一時ディレクトリを消す。鍵を含むため。
    pub fn clean_leftovers(&self) {
        for adapter in entries(self.root.as_fd()) {
            if BdAddr::parse_strict(&adapter).is_err() {
                continue;
            }
            let Ok(dir) = open_dir(self.root.as_fd(), adapter.as_str()) else {
                continue;
            };
            for name in entries(dir.as_fd()) {
                if name.starts_with(TMP_PREFIX) {
                    remove_tree(dir.as_fd(), &name, MAX_REMOVE_DEPTH);
                }
            }
        }
    }

    /// すべてのデバイスの info を、書き込み先と同じファイルシステムの一時ディレクトリに作る。
    ///
    /// 失敗したら、作ったものを消してから返す。
    pub fn prepare<'a>(&'a self, devices: &'a [DeviceRequest]) -> Result<Prepared<'a>> {
        let mut prepared = Prepared {
            store: self,
            adapters: BTreeMap::new(),
            targets: Vec::new(),
        };
        for request in devices {
            let old = match try_open_dir(self.root.as_fd(), &request.adapter.to_string())? {
                Some(adapter) => read_info(adapter.as_fd(), &request.address.to_string())?,
                None => None,
            };
            let plan = match old {
                Some(_) if !request.replace => Plan::AlreadyExists,
                old => {
                    let content = Content::new(request, old.as_deref());
                    prepared.stage(request, &content.info)?;
                    Plan::Write {
                        replaces: old.is_some(),
                        staged: content.info,
                    }
                }
            };
            prepared.targets.push(Target { request, plan });
        }
        for adapter in prepared.adapters.values() {
            fsync(&adapter.tmp)?;
        }
        Ok(prepared)
    }
}

/// 書き込む info と、`Services` の扱い。鍵を含むので `Debug` を実装しない。
struct Content {
    info: String,
    services: ServicesResult,
}

impl Content {
    fn new(request: &DeviceRequest, old: Option<&[u8]>) -> Self {
        let keys = request.keys();
        let carried = old.map_or(CarriedServices::None, |old| carried_services(old, &keys));
        Self {
            info: render_info(request.name.as_deref(), &keys, carried.uuids()),
            services: match carried {
                CarriedServices::Kept(_) => ServicesResult::Kept,
                CarriedServices::None => ServicesResult::None,
                CarriedServices::DroppedInvalid => ServicesResult::DroppedInvalid,
                CarriedServices::DroppedKind => ServicesResult::DroppedKind,
            },
        }
    }
}

struct AdapterDir {
    dir: OwnedFd,
    is_created: bool,
    tmp_name: String,
    tmp: OwnedFd,
}

/// 鍵を含むので `Debug` を実装しない。
enum Plan {
    AlreadyExists,
    Write { replaces: bool, staged: String },
}

struct Target<'a> {
    request: &'a DeviceRequest,
    plan: Plan,
}

/// 一時ディレクトリに用意した info。`Drop` で一時ディレクトリを消す。
pub struct Prepared<'a> {
    store: &'a Store,
    adapters: BTreeMap<BdAddr, AdapterDir>,
    targets: Vec<Target<'a>>,
}

impl Drop for Prepared<'_> {
    fn drop(&mut self) {
        for (address, adapter) in &self.adapters {
            remove_tree(adapter.dir.as_fd(), &adapter.tmp_name, MAX_REMOVE_DEPTH);
            if adapter.is_created {
                // 空のときだけ消える。
                let name = address.to_string();
                let _ = unlinkat(&self.store.root, name.as_str(), AtFlags::REMOVEDIR);
            }
        }
    }
}

impl Prepared<'_> {
    /// 書くものがあるか。
    pub fn has_work(&self) -> bool {
        self.targets
            .iter()
            .any(|t| matches!(t.plan, Plan::Write { .. }))
    }

    pub fn has_replacement(&self) -> bool {
        self.targets
            .iter()
            .any(|t| matches!(t.plan, Plan::Write { replaces: true, .. }))
    }

    /// 一時ディレクトリに `<デバイス>/info` を作る。
    fn stage(&mut self, request: &DeviceRequest, info: &str) -> Result<()> {
        if !self.adapters.contains_key(&request.adapter) {
            let root = self.store.root.as_fd();
            let name = request.adapter.to_string();
            let (dir, is_created) = open_or_create_dir(root, &name)?;
            let suffix = random_hex().ok_or(StoreError::Failed(PrepareCode::Io))?;
            let tmp_name = format!("{TMP_PREFIX}{suffix}");
            let tmp = mkdirat(&dir, tmp_name.as_str(), DIR_MODE)
                .and_then(|()| open_dir(dir.as_fd(), tmp_name.as_str()));
            let tmp = match tmp {
                Ok(tmp) => tmp,
                Err(errno) => {
                    let _ = unlinkat(&dir, tmp_name.as_str(), AtFlags::REMOVEDIR);
                    if is_created {
                        let _ = unlinkat(root, name.as_str(), AtFlags::REMOVEDIR);
                    }
                    return Err(errno.into());
                }
            };
            self.adapters.insert(
                request.adapter,
                AdapterDir {
                    dir,
                    is_created,
                    tmp_name,
                    tmp,
                },
            );
        }
        let tmp = &self.adapters[&request.adapter].tmp;
        stage_info(tmp.as_fd(), &request.address.to_string(), info)
    }

    /// 書かずに終わるときの、デバイスごとの結果。
    pub fn abandon(self) -> Vec<HelperEvent> {
        self.targets
            .iter()
            .map(|t| {
                let result = match t.plan {
                    Plan::AlreadyExists => DeviceResult::AlreadyExists,
                    Plan::Write { .. } => DeviceResult::Failed,
                };
                device_event(t.request, result)
            })
            .collect()
    }

    /// バックアップを取ってから、デバイスごとに置き換える。1 台の失敗では止めない。
    ///
    /// 戻り値は、置き換えたデバイスがあるときの `restore.sh` のパス。
    pub fn commit(
        self,
        layout: &Layout,
        snapshot: Option<&Snapshot>,
        emit: &mut dyn FnMut(HelperEvent),
    ) -> Option<String> {
        // 停止時に bluetoothd が info を書くことがあるので、読み直してから決める。
        let current: Vec<Result<Option<Vec<u8>>>> = self
            .targets
            .iter()
            .map(|t| match &t.plan {
                Plan::AlreadyExists => Ok(None),
                Plan::Write { .. } => {
                    let adapter = &self.adapters[&t.request.adapter];
                    read_info(adapter.dir.as_fd(), &t.request.address.to_string())
                }
            })
            .collect();

        let to_back_up: Vec<(&DeviceRequest, &[u8])> = self
            .targets
            .iter()
            .zip(&current)
            .filter(|(t, _)| t.request.replace)
            .filter_map(|(t, old)| Some((t.request, old.as_ref().ok()?.as_deref()?)))
            .collect();
        let backup = (!to_back_up.is_empty())
            .then(|| Backup::create(layout, &to_back_up, snapshot).ok())
            .flatten();

        let mut has_replaced = false;
        for (target, old) in self.targets.iter().zip(&current) {
            let request = target.request;
            let Plan::Write { staged, .. } = &target.plan else {
                emit(device_event(request, DeviceResult::AlreadyExists));
                continue;
            };
            let event = match old {
                Err(_) => device_event(request, DeviceResult::Failed),
                Ok(Some(_)) if !request.replace => {
                    device_event(request, DeviceResult::AlreadyExists)
                }
                Ok(None) => device_event(request, self.create(request, staged)),
                Ok(Some(old)) => {
                    let saved = backup.as_ref().and_then(|b| b.path_of(request));
                    let content = Content::new(request, Some(old));
                    match saved {
                        Some(path) if self.replace(request, staged, &content.info).is_ok() => {
                            has_replaced = true;
                            HelperEvent::Device {
                                adapter: request.adapter,
                                address: request.address,
                                result: DeviceResult::Replaced,
                                backup: Some(path),
                                services: Some(content.services),
                            }
                        }
                        // バックアップを取れなかったものは置き換えない。
                        _ => device_event(request, DeviceResult::Failed),
                    }
                }
            };
            emit(event);
        }
        backup.filter(|_| has_replaced).map(|b| b.script)
    }

    fn create(&self, request: &DeviceRequest, staged: &str) -> DeviceResult {
        let adapter = &self.adapters[&request.adapter];
        let device = request.address.to_string();
        let result = self
            .restage(request, staged, &Content::new(request, None).info)
            .and_then(|()| {
                match rename_new(adapter.tmp.as_fd(), &device, adapter.dir.as_fd(), &device) {
                    // ディレクトリはあるが info がない。info だけを置く。
                    Err(Errno::EXIST | Errno::NOTEMPTY) => {
                        let from = open_dir(adapter.tmp.as_fd(), device.as_str())?;
                        let to = open_dir(adapter.dir.as_fd(), device.as_str())?;
                        rename_new(from.as_fd(), INFO, to.as_fd(), INFO)?;
                        Ok(fsync(&to)?)
                    }
                    result => Ok(result?),
                }
            });
        match result {
            Ok(()) => {
                let _ = fsync(&adapter.dir);
                DeviceResult::Created
            }
            Err(_) => match read_info(adapter.dir.as_fd(), &device) {
                Ok(Some(_)) => DeviceResult::AlreadyExists,
                _ => DeviceResult::Failed,
            },
        }
    }

    fn replace(&self, request: &DeviceRequest, staged: &str, info: &str) -> Result<()> {
        self.restage(request, staged, info)?;
        let adapter = &self.adapters[&request.adapter];
        let device = request.address.to_string();
        let from = open_dir(adapter.tmp.as_fd(), device.as_str())?;
        let to = open_dir(adapter.dir.as_fd(), device.as_str())?;
        renameat(&from, INFO, &to, INFO)?;
        let _ = fsync(&to);
        Ok(())
    }

    /// 停止の後で内容が変わっていれば、一時ファイルを作り直す。
    fn restage(&self, request: &DeviceRequest, staged: &str, info: &str) -> Result<()> {
        if staged == info {
            return Ok(());
        }
        let tmp = self.adapters[&request.adapter].tmp.as_fd();
        let device = request.address.to_string();
        remove_tree(tmp, &device, MAX_REMOVE_DEPTH);
        stage_info(tmp, &device, info)
    }
}

fn stage_info(tmp: BorrowedFd<'_>, device: &str, info: &str) -> Result<()> {
    mkdirat(tmp, device, DIR_MODE)?;
    let dir = open_dir(tmp, device)?;
    create_file(dir.as_fd(), INFO, Mode::RUSR | Mode::WUSR, info.as_bytes())?;
    Ok(fsync(&dir)?)
}

fn device_event(request: &DeviceRequest, result: DeviceResult) -> HelperEvent {
    HelperEvent::Device {
        adapter: request.adapter,
        address: request.address,
        result,
        backup: None,
        services: None,
    }
}

/// 1 回の実行で取ったバックアップ。
struct Backup {
    /// 日時のディレクトリの絶対パス。
    path: String,
    saved: Vec<(BdAddr, BdAddr)>,
    script: String,
}

impl Backup {
    /// 元の info を写し、`restore.sh` を作る。写せなかったデバイスは `saved` に入れない。
    fn create(
        layout: &Layout,
        devices: &[(&DeviceRequest, &[u8])],
        snapshot: Option<&Snapshot>,
    ) -> Result<Self> {
        let state = open_dir(CWD, &layout.state)?;
        let (root, _) = open_or_create_dir(state.as_fd(), BACKUPS)?;
        let (name, dir) = create_dated_dir(root.as_fd())?;
        // 置き換え先のパスは引用して埋め込むので、UTF-8 で表せなければならない。
        let path = layout.backups().join(&name);
        let path = path.to_str().ok_or(StoreError::Unsafe)?.to_owned();

        let mut saved = Vec::new();
        for (request, old) in devices {
            if save(dir.as_fd(), request, old).is_ok() {
                saved.push((request.adapter, request.address));
            }
        }
        let script = restore::script(layout, &path, &saved, snapshot).ok_or(StoreError::Unsafe)?;
        create_file(dir.as_fd(), RESTORE_SCRIPT, DIR_MODE, script.as_bytes())?;
        fsync(&dir)?;
        fsync(&root)?;
        fsync(&state)?;
        Ok(Self {
            script: format!("{path}/{RESTORE_SCRIPT}"),
            path,
            saved,
        })
    }

    fn path_of(&self, request: &DeviceRequest) -> Option<String> {
        let (adapter, address) = (request.adapter, request.address);
        self.saved
            .contains(&(adapter, address))
            .then(|| format!("{}/{adapter}/{address}/{INFO}", self.path))
    }
}

fn save(dir: BorrowedFd<'_>, request: &DeviceRequest, old: &[u8]) -> Result<()> {
    let (adapter, _) = open_or_create_dir(dir, &request.adapter.to_string())?;
    let (device, _) = open_or_create_dir(adapter.as_fd(), &request.address.to_string())?;
    create_file(device.as_fd(), INFO, Mode::RUSR | Mode::WUSR, old)?;
    fsync(&device)?;
    Ok(fsync(&adapter)?)
}

/// `20261224T093000Z` のようなディレクトリを新しく作る。既にあれば番号を足す。
fn create_dated_dir(root: BorrowedFd<'_>) -> Result<(String, OwnedFd)> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let base = utc_timestamp(seconds);
    for number in 1..=100 {
        let name = if number == 1 {
            base.clone()
        } else {
            format!("{base}-{number}")
        };
        match mkdirat(root, name.as_str(), DIR_MODE) {
            Ok(()) => {
                let dir = open_dir(root, name.as_str())?;
                return Ok((name, dir));
            }
            Err(Errno::EXIST) => {}
            Err(errno) => return Err(errno.into()),
        }
    }
    Err(StoreError::Failed(PrepareCode::Io))
}

fn utc_timestamp(seconds: u64) -> String {
    let (days, time) = (seconds / 86400, seconds % 86400);
    // 3 月 1 日を年の始まりとして、閏日を年末に置く。
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mode as RunMode, Output, run};
    use dualbooth_testkit::Sandbox;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const ADAPTER: &str = "0A:1B:2C:00:00:01";
    const A: &str = "0A:1B:2C:00:00:02";
    const B: &str = "0A:1B:2C:00:00:03";
    const HID: &str = "00001124-0000-1000-8000-00805f9b34fb";
    const KEY: &str = "202122232425262728292A2B2C2D2E2F";

    fn device(address: &str, replace: bool) -> String {
        format!(
            r#"{{"adapter":"{ADAPTER}","address":"{address}","name":"New","replace":{replace},"link_key":"{KEY}","le":null}}"#
        )
    }

    /// 補助コマンドの本体を実行し、終了コードと応答を返す。
    fn write(sandbox: &Sandbox, restart: bool, devices: &[String]) -> (i32, Vec<HelperEvent>) {
        let layout = Layout::new(&RunMode::Sandbox(sandbox.path().to_owned())).unwrap();
        let request = format!(
            r#"{{"version":1,"action":"write","restart":{restart},"devices":[{}]}}"#,
            devices.join(",")
        );
        let mut out = Vec::new();
        let code = run(&layout, &mut request.as_bytes(), &mut Output::new(&mut out));
        let out = String::from_utf8(out).unwrap();
        assert!(!out.contains(KEY));
        let events = out.lines().map(|l| HelperEvent::parse(l).unwrap());
        (code, events.collect())
    }

    fn results(events: &[HelperEvent]) -> Vec<(String, DeviceResult)> {
        events
            .iter()
            .filter_map(|e| match e {
                HelperEvent::Device {
                    address, result, ..
                } => Some((address.to_string(), *result)),
                _ => None,
            })
            .collect()
    }

    fn info(sandbox: &Sandbox, device: &str) -> std::path::PathBuf {
        let bluetooth = sandbox.path().join("bluetooth");
        bluetooth.join(ADAPTER).join(device).join("info")
    }

    fn old_info() -> String {
        format!(
            "[General]\nName=Old\nAlias=Mine\nSupportedTechnologies=BR/EDR;\nServices={HID};\n\n[LinkKey]\nKey=00\n"
        )
    }

    /// 一時ディレクトリが残っていないこと。
    fn assert_clean(sandbox: &Sandbox) {
        let bluetooth = sandbox.path().join("bluetooth");
        for adapter in fs::read_dir(bluetooth).unwrap() {
            for entry in fs::read_dir(adapter.unwrap().path()).unwrap() {
                let name = entry.unwrap().file_name().into_string().unwrap();
                assert!(BdAddr::parse_strict(&name).is_ok(), "{name}");
            }
        }
    }

    #[test]
    fn creates_a_private_info_for_a_new_device() {
        let sandbox = Sandbox::new();
        let (code, events) = write(&sandbox, false, &[device(A, false)]);
        assert_eq!(code, 0);
        assert_eq!(results(&events), [(A.to_owned(), DeviceResult::Created)]);
        let path = info(&sandbox, A);
        let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert_eq!(mode(path.parent().unwrap().parent().unwrap()), 0o700);
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.starts_with("[General]\nName=New\nSupportedTechnologies=BR/EDR;\n"));
        assert!(content.contains(&format!("Key={KEY}\n")));
        assert_clean(&sandbox);
        assert!(!sandbox.path().join("backups").exists());
    }

    #[test]
    fn replaces_after_a_backup_and_keeps_only_the_services() {
        let sandbox = Sandbox::new();
        sandbox.existing(ADAPTER, A, &old_info());
        sandbox.existing(ADAPTER, B, "untouched");
        let attributes = info(&sandbox, A).with_file_name("attributes");
        fs::write(&attributes, "keep").unwrap();
        let (code, events) = write(&sandbox, true, &[device(A, true)]);
        assert_eq!(code, 0);
        let backup = events.iter().find_map(|e| match e {
            HelperEvent::Device {
                backup, services, ..
            } => Some((backup.clone().unwrap(), services.unwrap())),
            _ => None,
        });
        let (backup, services) = backup.unwrap();
        assert_eq!(services, ServicesResult::Kept);
        assert_eq!(fs::read_to_string(backup).unwrap(), old_info());
        let content = fs::read_to_string(info(&sandbox, A)).unwrap();
        assert!(content.contains(&format!("Services={HID};\n")));
        assert!(!content.contains("Alias") && !content.contains("Old"));
        assert_eq!(fs::read_to_string(info(&sandbox, B)).unwrap(), "untouched");
        assert_eq!(fs::read_to_string(attributes).unwrap(), "keep");
        assert_clean(&sandbox);
    }

    /// 結果画面に示す順（新しいものから）に実行すると、最初の設定に戻る。
    #[test]
    fn running_the_newest_restore_script_first_returns_to_the_original() {
        let sandbox = Sandbox::new();
        sandbox.existing(ADAPTER, A, &old_info());
        let mut scripts: Vec<String> = Vec::new();
        for _ in 0..3 {
            let (_, events) = write(&sandbox, true, &[device(A, true)]);
            scripts.extend(events.into_iter().filter_map(|e| match e {
                HelperEvent::Restore { script } => Some(script),
                _ => None,
            }));
        }
        assert_eq!(scripts.len(), 3);
        for script in scripts.iter().rev() {
            assert_ne!(fs::read_to_string(info(&sandbox, A)).unwrap(), old_info());
            let output = std::process::Command::new("/bin/sh")
                .arg(script)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        assert_eq!(fs::read_to_string(info(&sandbox, A)).unwrap(), old_info());
    }

    #[test]
    fn services_written_during_the_stop_are_kept() {
        let sandbox = Sandbox::new();
        sandbox.existing(ADAPTER, A, "[General]\nSupportedTechnologies=BR/EDR;\n");
        let path = info(&sandbox, A);
        let late = path.with_file_name("late");
        fs::write(&late, old_info()).unwrap();
        sandbox.script(
            "systemctl",
            &format!(
                "[ \"$1\" != stop ] || cp '{}' '{}'",
                late.display(),
                path.display()
            ),
        );
        write(&sandbox, true, &[device(A, true)]);
        let content = fs::read_to_string(path).unwrap();
        assert!(content.contains(&format!("Services={HID};\n")));
        assert_clean(&sandbox);
    }

    #[test]
    fn an_unexpected_registration_is_left_alone() {
        let sandbox = Sandbox::new();
        sandbox.existing(ADAPTER, A, "old");
        sandbox.script("systemctl", "exit 0");
        let (code, events) = write(&sandbox, true, &[device(A, false)]);
        assert_eq!(code, 0);
        assert_eq!(
            results(&events),
            [(A.to_owned(), DeviceResult::AlreadyExists)]
        );
        assert_eq!(fs::read_to_string(info(&sandbox, A)).unwrap(), "old");
        assert!(
            sandbox.calls("systemctl").is_empty(),
            "書くものがなければ接続を切らない"
        );
        let (code, events) = write(&sandbox, true, &[device(A, false), device(B, false)]);
        assert_eq!(code, 0, "{events:?}");
        assert_eq!(
            results(&events),
            [
                (A.to_owned(), DeviceResult::AlreadyExists),
                (B.to_owned(), DeviceResult::Created)
            ]
        );
    }

    #[test]
    fn a_directory_without_info_counts_as_new() {
        let sandbox = Sandbox::new();
        sandbox.existing(ADAPTER, A, "x");
        let path = info(&sandbox, A);
        fs::rename(&path, path.with_file_name("attributes")).unwrap();
        let (_, events) = write(&sandbox, false, &[device(A, false)]);
        assert_eq!(results(&events), [(A.to_owned(), DeviceResult::Created)]);
        assert!(path.exists() && path.with_file_name("attributes").exists());
        assert_clean(&sandbox);
    }

    #[test]
    fn one_failure_does_not_stop_the_others() {
        let sandbox = Sandbox::new();
        sandbox.existing(ADAPTER, A, "old");
        sandbox.existing(ADAPTER, B, "old");
        let read_only = info(&sandbox, A).parent().unwrap().to_owned();
        fs::set_permissions(&read_only, fs::Permissions::from_mode(0o500)).unwrap();
        let (code, events) = write(&sandbox, true, &[device(A, true), device(B, true)]);
        fs::set_permissions(&read_only, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            results(&events),
            [
                (A.to_owned(), DeviceResult::Failed),
                (B.to_owned(), DeviceResult::Replaced)
            ]
        );
        assert_eq!(fs::read_to_string(info(&sandbox, A)).unwrap(), "old");
        assert_clean(&sandbox);
    }

    #[test]
    fn nothing_is_replaced_without_a_backup() {
        let sandbox = Sandbox::new();
        sandbox.existing(ADAPTER, A, "old");
        fs::write(sandbox.path().join("backups"), "ディレクトリでない").unwrap();
        let (_, events) = write(&sandbox, false, &[device(A, true), device(B, false)]);
        assert_eq!(
            results(&events),
            [
                (A.to_owned(), DeviceResult::Failed),
                (B.to_owned(), DeviceResult::Created)
            ]
        );
        assert_eq!(fs::read_to_string(info(&sandbox, A)).unwrap(), "old");
    }

    #[test]
    fn a_failed_preparation_leaves_nothing_behind() {
        let sandbox = Sandbox::new();
        sandbox.script("systemctl", "exit 0");
        let bluetooth = sandbox.path().join("bluetooth");
        fs::set_permissions(&bluetooth, fs::Permissions::from_mode(0o500)).unwrap();
        let (code, events) = write(&sandbox, true, &[device(A, false)]);
        fs::set_permissions(&bluetooth, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            events[1..],
            [HelperEvent::PrepareFailed {
                code: PrepareCode::Io
            }]
        );
        assert_eq!(fs::read_dir(&bluetooth).unwrap().count(), 0);
        assert!(sandbox.calls("systemctl").is_empty());
    }

    #[test]
    fn symbolic_links_and_hard_links_are_refused_everywhere() {
        use dualbooth_core::protocol::RejectCode;
        let outside = Sandbox::new();
        outside.existing(ADAPTER, A, "outside");
        let target = outside.path().join("bluetooth");
        let cases: [&dyn Fn(&Path); 5] = [
            &|b| {
                fs::remove_dir(b).unwrap();
                symlink(&target, b).unwrap();
            },
            &|b| symlink(target.join(ADAPTER), b.join(ADAPTER)).unwrap(),
            &|b| {
                fs::create_dir(b.join(ADAPTER)).unwrap();
                symlink(target.join(ADAPTER).join(A), b.join(ADAPTER).join(A)).unwrap();
            },
            &|b| {
                fs::create_dir_all(b.join(ADAPTER).join(A)).unwrap();
                let info = target.join(ADAPTER).join(A).join("info");
                symlink(info, b.join(ADAPTER).join(A).join("info")).unwrap();
            },
            &|b| {
                fs::create_dir_all(b.join(ADAPTER).join(A)).unwrap();
                let info = target.join(ADAPTER).join(A).join("info");
                fs::hard_link(info, b.join(ADAPTER).join(A).join("info")).unwrap();
            },
        ];
        for (i, prepare) in cases.iter().enumerate() {
            let sandbox = Sandbox::new();
            prepare(&sandbox.path().join("bluetooth"));
            // 先に並ぶ安全なデバイスも書かない。
            let (code, events) = write(&sandbox, false, &[device(B, false), device(A, true)]);
            assert_eq!(code, 1, "{i}");
            assert_eq!(
                events[1..],
                [HelperEvent::Rejected {
                    code: RejectCode::UnsafePath
                }],
                "{i}"
            );
            assert!(!target.join(ADAPTER).join(B).exists(), "{i}");
            assert_eq!(fs::read_to_string(info(&outside, A)).unwrap(), "outside");
        }
    }

    #[test]
    fn a_root_that_others_can_write_is_refused() {
        let sandbox = Sandbox::new();
        let bluetooth = sandbox.path().join("bluetooth");
        fs::set_permissions(&bluetooth, fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(write(&sandbox, false, &[device(A, false)]).0, 1);
        assert_eq!(fs::read_dir(&bluetooth).unwrap().count(), 0);
    }

    #[test]
    fn leftovers_with_keys_are_removed_first() {
        let sandbox = Sandbox::new();
        let left = format!("{TMP_PREFIX}0123");
        sandbox.existing(ADAPTER, &left, "key");
        let other = "0A:1B:2C:00:00:F1";
        sandbox.existing(other, &left, "key");
        write(&sandbox, false, &[device(A, false)]);
        assert_clean(&sandbox);
    }

    #[test]
    fn a_second_helper_is_told_to_wait() {
        let sandbox = Sandbox::new();
        let held = lock(sandbox.path(), "lock").unwrap();
        assert!(held.is_some());
        let (code, events) = write(&sandbox, false, &[device(A, false)]);
        assert_eq!((code, &events[1..]), (1, &[HelperEvent::Busy][..]));
        assert!(!info(&sandbox, A).exists());
    }

    #[test]
    fn releasing_the_lock_also_covers_inherited_descriptors() {
        let sandbox = Sandbox::new();
        let lock = || super::lock(sandbox.path(), "lock").unwrap();
        let held = lock().unwrap();
        // fork した直後の子が持つものと同じ、開いたファイルを共有する fd。
        let inherited = held.0.try_clone().unwrap();
        assert!(lock().is_none());
        drop(held);
        assert!(lock().is_some(), "複製が残っていても、次の実行を妨げない");
        drop(inherited);
    }

    #[test]
    fn timestamps_are_utc() {
        assert_eq!(utc_timestamp(0), "19700101T000000Z");
        assert_eq!(utc_timestamp(951_782_399), "20000228T235959Z");
        assert_eq!(utc_timestamp(951_782_400), "20000229T000000Z");
        assert_eq!(utc_timestamp(1_798_104_600), "20261224T093000Z");
    }

    #[test]
    fn dated_directories_never_collide() {
        let sandbox = Sandbox::new();
        let root = open_dir(CWD, sandbox.path()).unwrap();
        let names: Vec<String> = (0..3)
            .map(|_| create_dated_dir(root.as_fd()).unwrap().0)
            .collect();
        assert!(names[0] != names[1] && names[1] != names[2] && names[0] != names[2]);
    }
}
