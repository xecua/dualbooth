//! AC-19: マウント済みの Windows の検出（QA 所有）。期待値は設計書 §3.12、§5.1 による。
//!
//! 一時ディレクトリに置いた偽の `mountinfo` だけを渡す。実機の `/proc/self/mountinfo` を読む
//! `mounted_windows_drives` は、実物の C ドライブに触れるので呼ばない。

use std::fs;
use std::path::{Path, PathBuf};

use dualbooth_core::source::windows_drives_in;
use dualbooth_testkit::{FakeRegistry, HiveFiles, Sandbox, windows_drive};

/// `mountinfo` の 1 行（proc_pid_mountinfo(5)）。空白は `\040` と書く。
fn line(fs_type: &str, point: &Path) -> String {
    let point = point.to_str().unwrap().replace(' ', "\\040");
    format!("36 35 98:0 / {point} ro,relatime shared:1 master:2 - {fs_type} /dev/sda1 ro\n")
}

struct Mounts {
    dir: Sandbox,
    drive: HiveFiles,
}

impl Mounts {
    fn new() -> Self {
        let drive = HiveFiles {
            primary: FakeRegistry::typical().hive(),
            log1: None,
            log2: None,
        };
        Self {
            dir: Sandbox::new(),
            drive,
        }
    }

    /// SYSTEM ハイブのあるドライブを置く。
    fn windows(&self, name: &str) -> PathBuf {
        let root = self.dir.path().join(name);
        windows_drive(&root, &self.drive, false, None);
        root
    }

    /// Windows の入っていないディスク。
    fn data(&self, name: &str) -> PathBuf {
        let root = self.dir.path().join(name);
        fs::create_dir_all(root.join("Users")).unwrap();
        root
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join("mountinfo")
    }

    /// `mountinfo` を書き換えて調べる。順は問わない。
    fn find(&self, lines: &[String]) -> Vec<PathBuf> {
        fs::write(self.file(), lines.concat()).unwrap();
        let mut found = windows_drives_in(&self.file());
        found.sort();
        found
    }
}

// T-1901
#[test]
fn only_ntfs_mounts_with_a_system_hive_are_found() {
    let mounts = Mounts::new();
    let kernel = mounts.windows("a-ntfs3");
    let fuse = mounts.windows("b-fuseblk");
    let spaced = mounts.windows("c My Windows 日本語");
    // 同じ中身でも、NTFS でなければ触らない。autofs は、まだマウントされていない automount
    let others = ["autofs", "ext4", "nfs4"].map(|t| line(t, &mounts.windows(&format!("x-{t}"))));
    let mut lines = vec![
        line("ntfs3", &kernel),
        line("fuseblk", &fuse),
        line("ntfs3", &spaced),
        line("ntfs3", &mounts.data("y-data")),
        line("ntfs3", &mounts.dir.path().join("z-missing")),
    ];
    lines.extend(others);
    assert_eq!(mounts.find(&lines), [kernel, fuse, spaced]);
}

// T-1902
#[test]
fn a_later_call_sees_what_was_mounted_and_unmounted() {
    let mounts = Mounts::new();
    let [first, second] = ["first", "second"].map(|name| mounts.windows(name));
    let automount = line("autofs", &first);
    assert!(mounts.find(std::slice::from_ref(&automount)).is_empty());
    // automount が働くと、同じ場所に autofs と ntfs3 の 2 行が並ぶ
    let mounted = [automount.clone(), line("ntfs3", &first)];
    assert_eq!(mounts.find(&mounted), std::slice::from_ref(&first));
    let both = [line("ntfs3", &first), line("ntfs3", &second)];
    assert_eq!(mounts.find(&both), [first, second.clone()]);
    assert_eq!(mounts.find(&both[1..]), [second]);
    assert!(mounts.find(&[automount]).is_empty());
}

// T-1903
#[test]
fn an_unreadable_list_means_no_drives() {
    let mounts = Mounts::new();
    let missing = mounts.file();
    for path in [missing.as_path(), mounts.dir.path()] {
        assert!(windows_drives_in(path).is_empty(), "{}", path.display());
    }
    assert!(mounts.find(&[]).is_empty());
    // 途中で切れた行や形の違う行は飛ばし、正しい行は使う
    let drive = mounts.windows("drive");
    let broken = [
        "\n".to_owned(),
        "36 35 98:0 /\n".to_owned(),
        "36 35 98:0 / /mnt ro -\n".to_owned(),
        line("ntfs3", &drive),
        "36 35 98:0 / \\0".to_owned(),
    ];
    assert_eq!(mounts.find(&broken), [drive]);
}
