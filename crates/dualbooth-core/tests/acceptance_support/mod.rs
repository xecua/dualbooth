//! core の受け入れテストで共有する部品（QA 所有）。
//! 公開パスが設計と違うときは、下の `pub use` だけを直す。
#![allow(dead_code, unused_imports)]

use std::path::Path;

pub use dualbooth_core::convert::{CarriedServices, ServiceUuid, carried_services, render_info};
pub use dualbooth_core::model::{
    Adapter, AddressType, BdAddr, Device, DeviceKeys, DeviceKind, LeKeys, Reason, Secret16, Side,
    Unwritable,
};
pub use dualbooth_core::source::{LoadError, Loaded, Source, StaleReason, load};

/// 失敗の種類の名前。中のパスは含めない。
pub fn error_name(error: &LoadError) -> &'static str {
    match error {
        LoadError::NotFound(_) => "NotFound",
        LoadError::PermissionDenied(_) => "PermissionDenied",
        LoadError::Io(..) => "Io",
        LoadError::NotAWindowsDrive(_) => "NotAWindowsDrive",
        LoadError::NotAHive => "NotAHive",
        LoadError::NotARegFile => "NotARegFile",
        LoadError::Corrupt => "Corrupt",
        LoadError::TooLarge => "TooLarge",
        LoadError::NoControlSet => "NoControlSet",
        LoadError::AmbiguousControlSet => "AmbiguousControlSet",
        LoadError::NoBluetoothKeys => "NoBluetoothKeys",
    }
}

#[track_caller]
pub fn load_ok(source: &Source) -> Loaded {
    match load(source) {
        Ok(loaded) => loaded,
        Err(error) => panic!("読み込めるはずの入力が失敗した: {}", error_name(&error)),
    }
}

#[track_caller]
pub fn load_err(source: &Source) -> &'static str {
    match load(source) {
        Ok(_) => panic!("失敗するはずの入力が読み込めた"),
        Err(error) => error_name(&error),
    }
}

pub fn stale_name(reason: &StaleReason) -> &'static str {
    match reason {
        StaleReason::LogsMissing => "LogsMissing",
        StaleReason::LogsIncomplete => "LogsIncomplete",
        StaleReason::LogFormatUnsupported => "LogFormatUnsupported",
        StaleReason::Hibernated => "Hibernated",
        StaleReason::HibernationUnknown => "HibernationUnknown",
    }
}

pub fn stale_names(loaded: &Loaded) -> Vec<&'static str> {
    loaded.stale.iter().map(stale_name).collect()
}

pub fn kind_name(kind: &DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Classic => "Classic",
        DeviceKind::Le => "Le",
        DeviceKind::Dual => "Dual",
    }
}

/// 一覧に出る 1 台分。`info` は書き込まれる内容。
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Row {
    pub adapter: String,
    pub device: String,
    pub kind: &'static str,
    pub name: Option<String>,
    pub info: Option<String>,
}

pub fn rows(loaded: &Loaded) -> Vec<Row> {
    let mut rows = Vec::new();
    for adapter in &loaded.adapters {
        for device in &adapter.devices {
            rows.push(Row {
                adapter: adapter.address.to_string(),
                device: device.address.to_string(),
                kind: kind_name(&device.kind),
                name: device.name.clone(),
                info: device
                    .is_writable()
                    .then(|| render_info(device.name.as_deref(), &device.keys, &[])),
            });
        }
    }
    rows
}

/// 名前を除いた一覧。`Devices` を含まない .reg との比較に使う（設計書 §3.4）。
pub fn rows_without_names(loaded: &Loaded) -> Vec<Row> {
    let mut rows = rows(loaded);
    for row in &mut rows {
        row.name = None;
        if let Some(info) = &mut row.info {
            *info = info
                .lines()
                .filter(|line| !line.starts_with("Name="))
                .map(|line| format!("{line}\n"))
                .collect();
        }
    }
    rows
}

/// "0a1b2c000001" を "0A:1B:2C:00:00:01" にする。
pub fn colon(address: &str) -> String {
    let upper = address.to_ascii_uppercase();
    upper
        .as_bytes()
        .chunks(2)
        .map(|pair| String::from_utf8_lossy(pair).into_owned())
        .collect::<Vec<_>>()
        .join(":")
}

/// 権限で読めないことを確かめるテストは、root では意味をなさない。
pub fn assert_not_root() {
    let status = std::fs::read_to_string("/proc/self/status").expect("/proc を読めない");
    let uids = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .expect("Uid の行がない");
    assert!(
        uids.split_whitespace().all(|uid| uid != "0"),
        "受け入れテストは一般ユーザーで実行する"
    );
}

pub fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod に失敗");
}
