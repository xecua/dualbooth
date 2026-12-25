//! 書き込み中の画面と、結果の画面。

use dualbooth_core::Source;
use dualbooth_core::protocol::{
    DeviceResult, PowerResult, ReconnectResult, Request, ServiceResult, StageName,
};
use ratatui::style::Style;

use super::page::{Page, Writer};
use crate::app::{App, Button, DeviceId, Outcome, Written};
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
    summary(&app.outcome, &mut w);
    service(app, &mut w);
    first_connection(app, &mut w);
    undo(app, &mut w);
    devices(&app.outcome, &mut w);
    Page::with_buttons(app, TextId::TitleResult, w)
}

/// デバイスごとの結果を、読み込み元ごとにまとめて並べる。
fn devices(outcome: &Outcome, w: &mut Writer) {
    if outcome.devices.is_empty() {
        return;
    }
    w.heading(w.text(TextId::HeadingWritten));
    let mut sources: Vec<&Option<Source>> = Vec::new();
    for written in outcome.devices.values() {
        if !sources.contains(&&written.source) {
            sources.push(&written.source);
        }
    }
    for source in sources {
        if let Some(source) = source {
            let path = source.path().to_string_lossy();
            let line = format::label_value(w.lang, TextId::LoadingFrom, &path);
            w.styled(0, &line, Style::new());
        }
        for (&id, written) in &outcome.devices {
            if written.source == *source {
                device(outcome, id, written, w);
            }
        }
    }
}

fn summary(outcome: &Outcome, w: &mut Writer) {
    let written = outcome.written_count();
    let unwritten = outcome.devices.len() - written;
    let lang = w.lang;
    let count = |label, n| format::label_value(lang, label, &format::device_count(lang, n));
    let written_line = count(TextId::SummaryWritten, written);
    let unwritten_line = count(TextId::SummaryNotWritten, unwritten);
    if written > 0 {
        w.styled(0, &written_line, w.theme.success());
    }
    if unwritten > 0 {
        w.warning(&unwritten_line);
    }
    let still_written = outcome.still_written_count();
    if still_written > 0 {
        let line = count(TextId::SummaryStillWritten, still_written);
        w.styled(2, &line, Style::new());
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
    w.heading(w.text(TextId::HeadingService));
    let result = outcome.service.map(|(result, _)| result);
    match result {
        None => w.warning(w.text(TextId::ServiceUnknown)),
        Some(ServiceResult::Restarted) => w.paragraph(TextId::ServiceRestarted),
        Some(ServiceResult::Skipped) if outcome.needs_restart => {
            w.warning(w.text(TextId::ServiceSkipped));
        }
        Some(ServiceResult::Skipped) => w.paragraph(TextId::ServiceNotNeeded),
        Some(ServiceResult::StopFailed) if outcome.is_restart_only => {
            w.warning(w.text(TextId::ServiceStopFailedOnly));
        }
        Some(ServiceResult::StopFailed) => w.warning(w.text(TextId::ServiceStopFailed)),
        Some(ServiceResult::StartFailed) => {
            w.hanging("! ", w.text(TextId::ServiceStartFailed), w.theme.error());
        }
    }
    if let Some((ServiceResult::StartFailed, true)) = outcome.service {
        w.styled(2, w.text(TextId::StartRetryScheduled), Style::new());
    }
    if outcome.needs_restart || result == Some(ServiceResult::StopFailed) {
        manual_restart(app, w);
    }
    if app.buttons().contains(&Button::RestartNow) {
        w.note(TextId::RestartNowNote);
    }

    if outcome.power == Some(PowerResult::Timeout) {
        w.warning(w.text(TextId::PowerNotRestored));
    }
    for &(address, result) in &outcome.reconnect {
        let (state, style) = match result {
            ReconnectResult::Trying => (TextId::Reconnecting, Style::new()),
            ReconnectResult::Connected => (TextId::Reconnected, w.theme.success()),
            ReconnectResult::Failed | ReconnectResult::NotFound => {
                (TextId::WakeDevice, w.theme.warning())
            }
        };
        let name = app.reconnected_name(address);
        let line = format::device_state(w.lang, name, address, state);
        w.hanging("- ", &line, style);
    }
    let is_trying = |(_, r): &(_, ReconnectResult)| *r == ReconnectResult::Trying;
    let is_settling = !outcome.is_finished && result == Some(ServiceResult::Restarted);
    if is_settling && !outcome.reconnect.iter().any(is_trying) {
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

fn first_connection(app: &App, w: &mut Writer) {
    let is_connected = |id: &DeviceId| {
        let connected = (id.1, ReconnectResult::Connected);
        app.outcome.reconnect.contains(&connected)
    };
    let targets: Vec<&DeviceId> = app
        .outcome
        .successes
        .iter()
        .filter(|(id, success)| success.needs_first_connection() && !is_connected(id))
        .map(|(id, _)| id)
        .collect();
    if targets.is_empty() {
        return;
    }
    w.heading(w.text(TextId::HeadingFirstConnect));
    w.paragraph(TextId::FirstConnect);
    for id in targets {
        let name = format::device_name(w.lang, app.result_name(*id));
        w.hanging("- ", &name, Style::new());
        w.command(&format!("bluetoothctl connect {}", id.1));
    }
}

/// 置き換える前の設定への戻し方と、そのバックアップの場所。
pub(super) fn undo(app: &App, w: &mut Writer) {
    let undos = &app.outcome.undos;
    if undos.is_empty() {
        return;
    }
    // 1 回しか置き換えていなければ、対象はデバイスごとの結果と同じなので書かない。
    let has_many = undos.len() > 1;
    let lang = w.lang;
    let targets = |w: &mut Writer, devices: &mut dyn Iterator<Item = &DeviceId>| {
        if has_many {
            let names: Vec<String> = devices
                .map(|id| format::device_name(lang, app.result_name(*id)))
                .collect();
            w.styled(2, &format::targets(lang, &names), Style::new());
        }
    };

    w.heading(w.text(TextId::HeadingUndo));
    w.paragraph(TextId::RestoreWith);
    if has_many {
        w.paragraph(TextId::RestoreInOrder);
    }
    // 新しいものから戻すと、最後に最初のバックアップの内容になる。
    for undo in undos.iter().rev() {
        let command = format!("sh {}", format::shell_path(&undo.script));
        w.command(&format::root_command(app.elevator(), &command));
        targets(w, &mut undo.devices.iter());
    }
    for (label, is_original) in [(TextId::BackupAt, true), (TextId::BackupOfWritten, false)] {
        let backups = app.outcome.first_backups(is_original);
        if !backups.is_empty() {
            w.paragraph(label);
        }
        for (directory, devices) in backups {
            w.command(directory);
            targets(w, &mut devices.iter());
        }
    }
}

/// 1 台の結果。
pub(super) fn device(outcome: &Outcome, id: DeviceId, written: &Written, w: &mut Writer) {
    let line = format::named_device(w.lang, written.name.as_deref(), id.1);
    w.hanging("- ", &line, w.theme.heading());
    match written.result {
        DeviceResult::Created => w.styled(2, w.text(TextId::ResultCreated), w.theme.success()),
        DeviceResult::Replaced => w.styled(2, w.text(TextId::ResultReplaced), w.theme.success()),
        DeviceResult::AlreadyExists => w.warning_at(2, w.text(TextId::ResultAlreadyExists)),
        DeviceResult::Failed => {
            w.hanging("  ! ", w.text(TextId::ResultFailed), w.theme.error());
        }
    }
    let Some(success) = outcome.successes.get(&id) else {
        return;
    };
    if !written.is_written() {
        w.styled(2, w.text(TextId::ResultStillWritten), Style::new());
    }
    if success.has_dropped_services() {
        w.warning_at(2, w.text(TextId::ServicesNotKept));
    }
}
