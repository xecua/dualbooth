//! Windows のレジストリから Bluetooth の接続情報を読み、BlueZ の `info` に変換するためのロジック。
//!
//! 端末への入出力は行わない。進捗、確認、エラーは型で返し、表示方法はフロントエンドが決める。

pub mod bluez;
pub mod command;
pub mod connect;
pub mod convert;
pub mod elevate;
pub mod hive;
pub mod keyboard;
pub mod model;
pub mod protocol;
pub mod regfile;
pub mod registry;
pub mod source;

pub use bluez::{BluezAdapter, BluezDevice, BluezState, LinuxStatus, query_bluez};
pub use connect::{ConnectState, connect_devices};
pub use convert::{
    CarriedServices, IRK_BYTE_ORDER, IrkByteOrder, ServiceUuid, carried_services, render_info,
};
pub use hive::marvin32::marvin32;
pub use keyboard::{BtKeyboard, bluetooth_keyboards};
pub use model::{
    Adapter, AddressType, BdAddr, Device, DeviceKeys, DeviceKind, LeKeys, Reason, Secret16, Side,
    Unwritable,
};
pub use source::{
    LoadError, Loaded, Source, StaleReason, load, mounted_windows_drives, windows_drives_in,
};
