//! 架空のレジストリ、ハイブ、ログ、.reg、sandbox を作るテスト用のクレート。
//!
//! 検査する側と同じ誤りをしないよう、`dualbooth-core` には依存しない。
//! 主ハイブは `regf` で作り、ログと .reg は設計書の形式に沿って組み立てる。

mod log;
mod reg;
mod registry;
mod sandbox;

pub use log::{HiveFiles, LogShape, dirty_hive, windows_drive};
pub use reg::{ControlSetName, Encoding, RegScope};
pub use registry::{Addr, FakeAdapter, FakeLe, FakeRegistry};
pub use sandbox::{FakeBluez, FakeBluezDevice, Sandbox};
