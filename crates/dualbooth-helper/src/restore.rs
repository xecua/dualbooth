//! 元の設定に戻す `restore.sh` の生成。
//!
//! Bluetooth キーボードでも実行できるよう、Enter を 1 回押せば最後まで進むようにする。

use std::path::Path;
use std::time::Duration;

use dualbooth_core::BdAddr;
use dualbooth_core::command::SYSTEM_PATH;

use crate::Layout;
use crate::service::{SERVICE_LIMIT, START_ATTEMPTS, START_PAUSE, Snapshot, UNIT, schedule_args};

/// `backup` は、日時のディレクトリの絶対パス。埋め込む値はすべて引用する。
///
/// パスを文字列にできなければ `None`。
pub fn script(
    layout: &Layout,
    backup: &str,
    devices: &[(BdAddr, BdAddr)],
    snapshot: Option<&Snapshot>,
) -> Option<String> {
    let clock = &layout.clock;
    let tool = |path: &Option<std::path::PathBuf>| {
        let path = path.as_deref().unwrap_or(Path::new(""));
        path.to_str().map(quote)
    };
    let seconds = |duration: Duration| clock.scaled(duration).as_secs_f64().to_string();
    let limit = |duration| clock.command_limit(duration).as_secs_f64().to_string();

    let schedule: Vec<String> = schedule_args("\u{0}")
        .iter()
        .map(|arg| match arg.strip_suffix('\u{0}') {
            // ユニット名だけは、実行するたびに変える。
            Some(prefix) => format!("\"{prefix}$unit\""),
            None => quote(arg),
        })
        .collect();
    let bluetooth = layout.bluetooth.to_str()?;
    let restores: String = devices
        .iter()
        .map(|(adapter, address)| {
            format!(
                "  restore_one {} {}\n",
                quote(&format!("{backup}/{adapter}/{address}/info")),
                quote(&format!("{bluetooth}/{adapter}/{address}")),
            )
        })
        .collect();
    let powers: String = snapshot
        .iter()
        .flat_map(|s| &s.powered)
        .map(|(_, path)| format!("  power_on {}\n", quote(path)))
        .collect();

    Some(format!(
        r#"#!/bin/sh
# dualbooth が置き換える前の Bluetooth の設定に戻す。
# Restores the Bluetooth settings that dualbooth replaced.
PATH={SYSTEM_PATH}
export PATH
trap '' HUP INT TERM QUIT TSTP
umask 077

systemctl={systemctl}
systemd_run={systemd_run}
busctl={busctl}
unit="dualbooth-restore-$$"
scheduled=0
failed=0

# 無視するシグナルは子にも引き継がれるので、時間切れは KILL で止める。
limited() {{
  limit=$1
  shift
  timeout -k 1 "$limit" "$@" </dev/null >/dev/null 2>&1
}}

# systemctl がなければ、サービスの操作を省いてファイルだけを戻す。
service() {{
  [ -x "$systemctl" ] || return 0
  limited {service_limit} "$systemctl" "$@"
}}

restore_one() {{
  tmp="$2/.info.dualbooth-restore"
  if cp -- "$1" "$tmp" && mv -f -- "$tmp" "$2/info"; then
    return 0
  fi
  rm -f -- "$tmp"
  failed=1
}}

power_on() {{
  try=0
  while [ "$try" -lt 20 ]; do
    if limited {query_limit} "$busctl" --system --auto-start=no --timeout=5 set-property org.bluez "$1" org.bluez.Adapter1 Powered b true; then
      return 0
    fi
    try=$((try + 1))
    sleep {poll}
  done
}}

if [ -x "$systemd_run" ] && limited {schedule_limit} "$systemd_run" {schedule} "$systemctl" start {UNIT}; then
  scheduled=1
fi

if service stop {UNIT}; then
  :
{restores}else
  failed=1
fi

try=1
started=0
while :; do
  if service restart {UNIT}; then
    started=1
    break
  fi
  [ "$try" -lt {START_ATTEMPTS} ] || break
  try=$((try + 1))
  sleep {start_pause}
done

if [ "$started" = 1 ]; then
  if [ "$scheduled" = 1 ]; then
    service stop "$unit.timer"
  fi
  if [ -x "$busctl" ]; then
    :
{powers}  fi
else
  echo 'bluetooth サービスを起動できませんでした。'
  echo 'The bluetooth service could not be started.'
  failed=1
fi
if [ ! -x "$systemctl" ]; then
  echo 'bluetooth サービスを再起動してください。'
  echo 'Restart the bluetooth service.'
fi
if [ "$failed" = 1 ]; then
  echo '元に戻せなかったものがあります。'
  echo 'Some settings could not be restored.'
  exit 1
fi
echo '元の設定に戻しました。'
echo 'The previous settings have been restored.'
"#,
        systemctl = tool(&layout.tools.systemctl)?,
        systemd_run = tool(&layout.tools.systemd_run)?,
        busctl = tool(&layout.tools.busctl)?,
        service_limit = limit(SERVICE_LIMIT),
        query_limit = limit(Duration::from_secs(10)),
        schedule_limit = limit(Duration::from_secs(5)),
        schedule = schedule.join(" "),
        poll = seconds(Duration::from_secs(1)),
        start_pause = seconds(START_PAUSE),
    ))
}

/// 単一引用符で囲む。
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;
    use dualbooth_testkit::{FakeBluez, Sandbox};
    use std::fs;
    use std::process::{Command, Output};

    const ADAPTER: &str = "0A:1B:2C:00:00:01";
    const A: &str = "0A:1B:2C:00:00:02";
    const B: &str = "0A:1B:2C:00:00:03";

    /// 新しい info がある状態で、`old` に戻すスクリプトを作る。
    fn prepare(sandbox: &Sandbox) -> std::path::PathBuf {
        let layout = Layout::new(&Mode::Sandbox(sandbox.path().to_owned())).unwrap();
        let backup = layout.backups().join("20261224T093000Z");
        let parse = |s: &str| s.parse::<BdAddr>().unwrap();
        for device in [A, B] {
            sandbox.existing(ADAPTER, device, "new");
            let dir = backup.join(ADAPTER).join(device);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("info"), "old").unwrap();
        }
        let snapshot = Snapshot {
            powered: vec![(parse(ADAPTER), "/org/bluez/hci0".into())],
            connected: vec![],
        };
        let devices = [(parse(ADAPTER), parse(A)), (parse(ADAPTER), parse(B))];
        let text = script(&layout, backup.to_str().unwrap(), &devices, Some(&snapshot));
        let path = backup.join("restore.sh");
        fs::write(&path, text.unwrap()).unwrap();
        path
    }

    fn run(script: &Path) -> Output {
        Command::new("/bin/sh")
            .arg(script)
            .env_clear()
            .env("PATH", "")
            .output()
            .unwrap()
    }

    fn info(sandbox: &Sandbox, device: &str) -> String {
        let dir = sandbox.path().join("bluetooth").join(ADAPTER).join(device);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "一時ファイルが残る");
        fs::read_to_string(dir.join("info")).unwrap()
    }

    #[test]
    fn restores_every_device_and_turns_the_power_on() {
        let sandbox = Sandbox::new();
        sandbox.bluez(&FakeBluez {
            adapters: vec![(ADAPTER.into(), true)],
            ..FakeBluez::default()
        });
        sandbox.script("systemd-run", "exit 0");
        let script = prepare(&sandbox);
        // 起動の直後は、まだアダプターが現れていない。
        let output = run(&script);
        assert!(!sandbox.calls("busctl").is_empty());
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(info(&sandbox, A), "old");
        assert_eq!(info(&sandbox, B), "old");
        let calls = sandbox.calls("systemctl");
        assert_eq!(calls[0], "stop bluetooth.service");
        assert_eq!(calls[1], "restart bluetooth.service");
        assert!(calls[2].starts_with("stop dualbooth-restore-"));
        let scheduled = &sandbox.calls("systemd-run")[0];
        assert!(
            scheduled.contains("--unit=dualbooth-restore-"),
            "{scheduled}"
        );
        assert!(scheduled.ends_with("/systemctl start bluetooth.service"));
    }

    #[test]
    fn a_missing_backup_leaves_that_device_alone() {
        let sandbox = Sandbox::new();
        sandbox.script("systemctl", "exit 0");
        let script = prepare(&sandbox);
        let lost = script.with_file_name(ADAPTER).join(A).join("info");
        fs::remove_file(lost).unwrap();
        let output = run(&script);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(info(&sandbox, A), "new");
        assert_eq!(info(&sandbox, B), "old");
        assert_eq!(sandbox.calls("systemctl").len(), 2, "restart まで進む");
    }

    #[test]
    fn a_failed_stop_changes_nothing_and_a_failed_start_is_retried() {
        let sandbox = Sandbox::new();
        sandbox.script("systemctl", "exit 1");
        let output = run(&prepare(&sandbox));
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(info(&sandbox, A), "new");
        let calls = sandbox.calls("systemctl");
        assert_eq!(calls.iter().filter(|c| c.starts_with("restart")).count(), 3);
    }

    #[test]
    fn values_are_quoted() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's $x"), r"'it'\''s $x'");
    }
}
