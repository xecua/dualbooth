//! 書き込み中の画面と、結果の画面。

use dualbooth_core::protocol::{
    DeviceResult, PowerResult, ReconnectResult, Request, ServiceResult, ServicesResult, StageName,
};
use ratatui::style::Style;

use super::page::{Page, Writer};
use crate::app::{App, DeviceId, Outcome, Written};
use crate::format;
use crate::text::TextId;

pub(super) fn writing(app: &App, mut w: Writer) -> Page {
    let Some(run) = &app.run else {
        return Page::new(app, TextId::TitleWriting, w.finish());
    };
    if run.is_authenticated {
        w.paragraph(TextId::WritingLead);
    } else {
        w.paragraph(TextId::AuthWaiting);
    }
    w.blank();
    let stages: &[Option<StageName>] = match &run.request {
        Request::Write { restart: true, .. } => &[
            None,
            Some(StageName::Stopping),
            Some(StageName::Writing),
            Some(StageName::Starting),
        ],
        Request::Write { .. } => &[None, Some(StageName::Writing)],
        Request::Restart { .. } => &[Some(StageName::Stopping), Some(StageName::Starting)],
    };
    let current = stages.iter().position(|&s| s == run.stage);
    let label = |stage| {
        w.text(match stage {
            None => TextId::StagePrepare,
            Some(StageName::Stopping) => TextId::StageStop,
            Some(StageName::Writing) => TextId::StageWrite,
            Some(StageName::Starting) => TextId::StageStart,
        })
    };
    let columns = stages.iter().map(|&s| format::width(label(s))).max();
    let rows: Vec<(String, Style)> = stages
        .iter()
        .enumerate()
        .map(|(i, &stage)| {
            let (state, style) = match current {
                Some(c) if run.is_authenticated && i < c => (TextId::StageDone, w.theme.success()),
                Some(c) if run.is_authenticated && i == c => {
                    (TextId::StageRunning, w.theme.selected())
                }
                _ => (TextId::StageWaiting, Style::new()),
            };
            let label = format::cell(label(stage), columns.unwrap_or(0));
            (format!("{label}  {}", w.text(state)), style)
        })
        .collect();
    for (row, style) in rows {
        w.styled(2, &row, style);
    }
    let mut page = Page::new(app, TextId::TitleWriting, w.finish());
    page.set_notice(app);
    page
}

pub(super) fn page(app: &App, mut w: Writer) -> Page {
    let outcome = &app.outcome;
    summary(outcome, &mut w);
    service(app, &mut w);
    first_connection(app, &mut w);
    undo(app, &mut w);

    if !outcome.devices.is_empty() {
        w.heading(w.text(TextId::HeadingWritten));
        for (&id, written) in &outcome.devices {
            device(app, id, written, &mut w);
        }
    }
    Page::with_buttons(app, TextId::TitleResult, w)
}

fn summary(outcome: &Outcome, w: &mut Writer) {
    let written = outcome.written_count();
    let unwritten = outcome.devices.len() - written;
    let count = |label, n| format::label_value(w.lang, label, &format::device_count(w.lang, n));
    let written_line = count(TextId::SummaryWritten, written);
    let unwritten_line = count(TextId::SummaryNotWritten, unwritten);
    if written > 0 {
        w.styled(0, &written_line, w.theme.success());
    }
    if unwritten > 0 {
        w.warning(&unwritten_line);
    }
    let already_exists = |(_, r): &(DeviceId, DeviceResult)| *r == DeviceResult::AlreadyExists;
    if outcome.unwritten().iter().any(already_exists) {
        w.styled(2, w.text(TextId::ResultRetryExists), Style::new());
    }
    if outcome.has_died {
        w.warning(w.text(TextId::ErrHelperDied));
    }
}

fn service(app: &App, w: &mut Writer) {
    let outcome = &app.outcome;
    let Some((result, is_scheduled)) = outcome.service else {
        return;
    };
    w.heading(w.text(TextId::HeadingService));
    match result {
        ServiceResult::Restarted => w.paragraph(TextId::ServiceRestarted),
        ServiceResult::Skipped if outcome.written_count() == 0 => {
            w.paragraph(TextId::ServiceNotNeeded);
        }
        ServiceResult::Skipped => w.warning(w.text(TextId::ServiceSkipped)),
        ServiceResult::StopFailed if outcome.is_restart_only => {
            w.warning(w.text(TextId::ServiceStopFailedOnly));
        }
        ServiceResult::StopFailed => w.warning(w.text(TextId::ServiceStopFailed)),
        ServiceResult::StartFailed => {
            w.hanging("! ", w.text(TextId::ServiceStartFailed), w.theme.error());
            if is_scheduled {
                w.styled(2, w.text(TextId::StartRetryScheduled), Style::new());
            }
        }
    }
    let is_untouched = result == ServiceResult::Skipped && outcome.written_count() == 0;
    if result != ServiceResult::Restarted && !is_untouched {
        manual_restart(app, w);
    }
    if app.buttons().contains(&crate::app::Button::RestartNow) {
        w.note(TextId::RestartNowNote);
    }

    if outcome.power == Some(PowerResult::Timeout) {
        w.warning(w.text(TextId::PowerNotRestored));
    }
    for &(address, result) in &outcome.reconnect {
        // 名前は、BlueZ のもの、読み込んだものの順に探す。
        let linux_name = app
            .bluez
            .iter()
            .flat_map(|b| &b.devices)
            .find(|d| d.address == address)
            .and_then(|d| d.name.as_deref().map(format::display_name));
        let name = linux_name
            .or_else(|| {
                let (_, device) = app.devices().find(|(_, d)| d.address == address)?;
                device.name.as_deref().map(format::display_name)
            })
            .unwrap_or_else(|| address.to_string());
        let (state, style) = match result {
            ReconnectResult::Trying => (TextId::Reconnecting, Style::new()),
            ReconnectResult::Connected => (TextId::Reconnected, w.theme.success()),
            ReconnectResult::Failed | ReconnectResult::NotFound => {
                (TextId::WakeDevice, w.theme.warning())
            }
        };
        w.hanging("- ", &format!("{name}: {}", w.text(state)), style);
    }
    let is_settling = !outcome.is_finished && result == ServiceResult::Restarted;
    if is_settling
        && !outcome
            .reconnect
            .iter()
            .any(|(_, r)| *r == ReconnectResult::Trying)
    {
        w.note(TextId::PowerChecking);
    }
}

pub(super) fn manual_restart(app: &App, w: &mut Writer) {
    w.paragraph(TextId::RestartManually);
    let command = if app.env.systemd {
        "systemctl restart bluetooth"
    } else {
        "rc-service bluetooth restart"
    };
    w.command(&format::root_command(app.elevator(), command));
    if !app.env.systemd {
        w.paragraph(TextId::RestartManuallyOther);
    }
}

/// 自動では接続されないデバイスか。対応サービスの一覧がないと、待ち受けの対象にならない。
fn needs_first_connection(written: &Written) -> bool {
    match written.result {
        DeviceResult::Created => true,
        DeviceResult::Replaced => written.services != Some(ServicesResult::Kept),
        DeviceResult::AlreadyExists | DeviceResult::Failed => false,
    }
}

fn first_connection(app: &App, w: &mut Writer) {
    let targets: Vec<&DeviceId> = app
        .outcome
        .devices
        .iter()
        .filter(|(_, written)| needs_first_connection(written))
        .map(|(id, _)| id)
        .collect();
    if targets.is_empty() {
        return;
    }
    w.heading(w.text(TextId::HeadingFirstConnect));
    w.paragraph(TextId::FirstConnect);
    for id in targets {
        let name = app.device(*id).map(|d| format::device_name(w.lang, d));
        w.hanging("- ", &name.unwrap_or_default(), Style::new());
        w.command(&format!("bluetoothctl connect {}", id.1));
    }
}

fn undo(app: &App, w: &mut Writer) {
    // バックアップは <日時>/<アダプター>/<デバイス>/info にある。日時のディレクトリだけを示す。
    let mut backups: Vec<&str> = app
        .outcome
        .devices
        .values()
        .filter_map(|written| written.backup.as_deref())
        .map(|path| path.rsplitn(4, '/').last().unwrap_or(path))
        .collect();
    backups.sort_unstable();
    backups.dedup();
    if backups.is_empty() && app.outcome.scripts.is_empty() {
        return;
    }
    w.heading(w.text(TextId::HeadingUndo));
    if !app.outcome.scripts.is_empty() {
        w.paragraph(TextId::RestoreWith);
        for script in &app.outcome.scripts {
            let command = format!("sh {}", format::shell_path(script));
            w.command(&format::root_command(app.elevator(), &command));
        }
    }
    if !backups.is_empty() {
        w.paragraph(TextId::BackupAt);
        for backup in backups {
            w.command(backup);
        }
    }
}

/// 1 台の結果。
pub(super) fn device(app: &App, id: DeviceId, written: &Written, w: &mut Writer) {
    let name = app
        .device(id)
        .map_or_else(String::new, |d| format::device_name(w.lang, d));
    w.hanging("- ", &format!("{name}  {}", id.1), w.theme.heading());
    match written.result {
        DeviceResult::Created => w.styled(2, w.text(TextId::ResultCreated), w.theme.success()),
        DeviceResult::Replaced => w.styled(2, w.text(TextId::ResultReplaced), w.theme.success()),
        DeviceResult::AlreadyExists => w.warning_at(2, w.text(TextId::ResultAlreadyExists)),
        DeviceResult::Failed => {
            w.hanging("  ! ", w.text(TextId::ResultFailed), w.theme.error());
        }
    }
    if matches!(
        written.services,
        Some(ServicesResult::DroppedInvalid | ServicesResult::DroppedKind)
    ) {
        w.warning_at(2, w.text(TextId::ServicesNotKept));
    }
}
