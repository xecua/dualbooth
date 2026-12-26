//! 書き込み中の画面と、結果の画面。

use dualbooth_core::protocol::{
    DeviceResult, PowerResult, ReconnectResult, Request, ServiceResult, StageName,
};
use dualbooth_core::{BdAddr, ConnectState, Source};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::page::{Page, Writer};
use crate::app::{App, Button, DeviceId, NextStep, Outcome, RestartNeed, Undo, Written};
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
    Page::new(app, TextId::TitleWriting, w.finish())
}

/// 80×24 の 1 画面目で、今すること、書けなかったデバイス、戻し方が分かる順に並べる。
pub(super) fn page(app: &App, mut w: Writer) -> Page {
    summary(app, &mut w);
    w.blank();
    connections(app, &mut w);
    service(app, &mut w);
    undo_first(app, &mut w);
    remarks(app, &mut w);
    undo_details(app, &mut w);
    devices(app, &mut w);
    reconnected(app, &mut w);
    Page::with_buttons(app, TextId::TitleResult, w)
}

/// 書けた台数と、書けなかった台数、その名前。
fn summary(app: &App, w: &mut Writer) {
    let lang = w.lang;
    let outcome = &app.outcome;
    let written = outcome.written_count();
    let unwritten = outcome.unwritten();
    let count = |label, n| format::label_value(lang, label, &format::device_count(lang, n));
    let mut line = Line::default();
    if written > 0 {
        let text = count(TextId::SummaryWritten, written);
        line.push_span(Span::styled(text, w.theme.success()));
    }
    if !unwritten.is_empty() {
        if written > 0 {
            line.push_span(Span::raw("   "));
        }
        let text = count(TextId::SummaryNotWritten, unwritten.len());
        line.push_span(Span::styled(format!("! {text}"), w.theme.warning()));
    }
    if !line.spans.is_empty() {
        w.line(line);
    }
    if !unwritten.is_empty() {
        let names: Vec<String> = unwritten
            .iter()
            .map(|&(id, _)| format::short_name(lang, app.result_name(id)))
            .collect();
        let line = format::names_line(lang, None, &names, w.columns - 2);
        w.styled(2, &line, Style::new());
    }
}

/// 使用中だったデバイスの再接続か、最初の接続の状態。
struct Connection<'a> {
    name: Option<&'a str>,
    address: BdAddr,
    state: TextId,
    progress: Progress,
}

/// 並べる順。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Progress {
    Trying,
    Unfinished,
    Done,
}

fn reconnect_state(result: ReconnectResult) -> (TextId, Progress) {
    match result {
        ReconnectResult::Trying => (TextId::Reconnecting, Progress::Trying),
        ReconnectResult::Connected => (TextId::Reconnected, Progress::Done),
        ReconnectResult::Failed | ReconnectResult::NotFound => {
            (TextId::WakeDevice, Progress::Unfinished)
        }
    }
}

fn first_state(app: &App, id: DeviceId) -> (TextId, Progress) {
    use Progress::{Done, Trying, Unfinished};
    match app.connect_state(id) {
        ConnectState::Waiting if app.is_queue_moving() => (TextId::ConnectWaiting, Unfinished),
        ConnectState::Waiting => (TextId::ConnectNotYet, Unfinished),
        ConnectState::Connecting => (TextId::Connecting, Trying),
        ConnectState::Connected => (TextId::Reconnected, Done),
        ConnectState::Ready => (TextId::ConnectReady, Done),
        ConnectState::Failed => (TextId::ConnectFailed, Unfinished),
        ConnectState::KeyRejected => (TextId::ConnectKeyRejected, Unfinished),
        ConnectState::PowerOff => (TextId::ConnectPowerOff, Unfinished),
        ConnectState::NotFound => (TextId::ConnectNotFound, Unfinished),
        ConnectState::Unavailable => (TextId::ConnectUnavailable, Unfinished),
    }
}

fn state_style(progress: Progress, w: &Writer) -> Style {
    match progress {
        Progress::Trying => w.theme.selected(),
        Progress::Unfinished => w.theme.warning(),
        Progress::Done => w.theme.success(),
    }
}

/// 補助コマンドが再接続を試した結果。
fn reconnect_of(app: &App, address: BdAddr) -> Option<(TextId, Progress)> {
    let mut results = app.outcome.reconnect.iter();
    let result = results.find(|(a, _)| *a == address)?.1;
    Some(reconnect_state(result))
}

/// 最初の接続の対象の状態。始まるまでは、補助コマンドの再接続の経過を示す。
fn target_state(app: &App, id: DeviceId) -> (TextId, Progress) {
    let is_before_start = app.run.is_some();
    is_before_start
        .then(|| reconnect_of(app, id.1))
        .flatten()
        .unwrap_or_else(|| first_state(app, id))
}

/// 使用中だったデバイスと最初の接続の対象を、まとめて並べたもの。
fn all_connections(app: &App) -> Vec<Connection<'_>> {
    let mut connections: Vec<Connection<'_>> = app
        .connection_targets()
        .map(|id| {
            let (state, progress) = target_state(app, id);
            Connection {
                name: app.result_name(id),
                address: id.1,
                state,
                progress,
            }
        })
        .collect();
    for &(address, result) in &app.outcome.reconnect {
        if connections.iter().all(|c| c.address != address) {
            let (state, progress) = reconnect_state(result);
            connections.push(Connection {
                name: app.reconnected_name(address),
                address,
                state,
                progress,
            });
        }
    }
    connections.sort_by_key(|c| c.progress);
    connections
}

/// 今することと、デバイスごとの状態。
fn connections(app: &App, w: &mut Writer) {
    /// 1 画面目に並べる台数。
    const SHOWN: usize = 3;
    let step = app.next_step();
    let connections = all_connections(app);
    let is_settling = app.run.is_some() && app.outcome.reconnect.is_empty() && step.is_none();
    if step.is_none() && connections.is_empty() && !is_settling {
        return;
    }
    w.styled(0, w.text(TextId::HeadingFirstConnect), w.theme.heading());
    if let Some(step) = step.filter(|&s| s != NextStep::Done) {
        next_step(app, step, w);
    }
    if is_settling {
        w.note(TextId::PowerChecking);
    }
    if connections.iter().any(|c| c.state == TextId::WakeDevice) {
        w.warning(w.text(TextId::WakeDeviceHelp));
    }
    // 読み飛ばされないよう、利用者がすることの後に出す。
    if step == Some(NextStep::Done) {
        w.styled(0, w.text(TextId::FirstConnectDone), w.theme.success());
    }
    // 再起動するまでは、何台あっても同じ状態なので出さない。
    if step == Some(NextStep::Restart) {
        return;
    }
    let shown = if connections.len() > SHOWN {
        SHOWN
    } else {
        connections.len()
    };
    connection_rows(&connections[..shown], &connections, w);
    if shown < connections.len() {
        let others = (connections.len() - shown).to_string();
        let line = format::fill(w.lang, TextId::OtherDevices, &[&others]);
        w.styled(2, &line, Style::new());
    }
}

/// 1 台 1 行。`all` の中に同じ名前があるか、名前がなければ、アドレスを添える。
fn connection_rows(rows: &[Connection<'_>], all: &[Connection<'_>], w: &mut Writer) {
    for row in rows {
        let is_unique = all.iter().filter(|c| c.name == row.name).count() == 1;
        let address = (row.name.is_none() || !is_unique).then_some(row.address);
        let line = format::state_row(w.lang, row.name, address, row.state);
        w.styled(0, &line, state_style(row.progress, w));
    }
}

fn next_step(app: &App, step: NextStep, w: &mut Writer) {
    let lang = w.lang;
    let text = |id| crate::text::text(lang, id).to_owned();
    let mut lines = match step {
        NextStep::Restart => {
            let how = if app.env.systemd {
                TextId::RestartToConnect
            } else {
                TextId::RestartManuallyToConnect
            };
            let parts = [text(TextId::FirstConnectAfterRestart), text(how)];
            vec![format::sentences(lang, &parts)]
        }
        NextStep::TurnPowerOn => vec![text(TextId::FirstConnectPowerOff)],
        NextStep::WaitForHelper => vec![text(TextId::FirstConnectSoon)],
        NextStep::TurnDevicesOn(id, left) => {
            let now = id.map(|id| {
                let name = format::short_name(lang, app.result_name(id));
                let left = format::device_count(lang, left);
                format::fill(lang, TextId::FirstConnectNow, &[&name, &left])
            });
            [text(TextId::FirstConnect)]
                .into_iter()
                .chain(now)
                .collect()
        }
        NextStep::WaitForHelperOnly => vec![text(TextId::FirstConnectWait)],
        NextStep::Fix { key, adapter } => {
            if key {
                let ids = [TextId::FirstConnectKeyRejected, TextId::KeyRejectedHelp];
                w.warning(&format::sentences(lang, &ids.map(text)));
            }
            if adapter {
                w.warning(&text(if app.env.systemd {
                    TextId::FirstConnectNotFound
                } else {
                    TextId::FirstConnectNotFoundManual
                }));
            }
            return;
        }
        NextStep::ConnectManually => vec![text(TextId::FirstConnectManually)],
        NextStep::ConnectAgain => vec![
            text(TextId::FirstConnectPending),
            text(TextId::FirstConnectHelp),
        ],
        NextStep::Done => return,
    }
    .into_iter();
    if let Some(first) = lines.next() {
        w.warning(&first);
    }
    for line in lines {
        w.styled(2, &line, Style::new());
    }
}

fn service(app: &App, w: &mut Writer) {
    let outcome = &app.outcome;
    // systemd がなければ、接続を試した後は、手動で再起動したかもしれない。
    match app.restart_need() {
        RestartNeed::Unknown => {
            w.paragraph(TextId::RestartIfNotDone);
            restart_command(app, w);
            return;
        }
        RestartNeed::NotNeeded if outcome.needs_restart => return,
        RestartNeed::Needed | RestartNeed::NotNeeded => {}
    }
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
    if outcome.power == Some(PowerResult::Timeout) {
        w.warning(w.text(TextId::PowerNotRestored));
    }
}

/// 要約の補足。1 画面目に要るものではないので、戻し方の後に置く。
fn remarks(app: &App, w: &mut Writer) {
    let outcome = &app.outcome;
    let still_written = outcome.still_written_count();
    if still_written > 0 {
        let count = format::device_count(w.lang, still_written);
        let line = format::label_value(w.lang, TextId::SummaryStillWritten, &count);
        w.hanging("- ", &line, Style::new());
    }
    let already_exists = |(_, r): &(DeviceId, DeviceResult)| *r == DeviceResult::AlreadyExists;
    if outcome.unwritten().iter().any(already_exists) {
        w.note(TextId::ResultRetryExists);
    }
    if app.buttons().contains(&Button::RestartNow) {
        w.note(TextId::RestartNowNote);
    }
    if outcome.has_died {
        w.warning(w.text(TextId::ErrHelperDied));
    }
}

/// デバイスごとの結果を、読み込み元ごとにまとめて並べる。
fn devices(app: &App, w: &mut Writer) {
    let outcome = &app.outcome;
    if outcome.devices.is_empty() {
        return;
    }
    w.heading(w.text(TextId::HeadingWritten));
    let targets: Vec<DeviceId> = app.connection_targets().collect();
    let step = app.next_step();
    // 再起動するまでは、どれも始まっていない。
    let has_started = step != Some(NextStep::Restart);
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
                let state = if targets.contains(&id) {
                    has_started.then(|| target_state(app, id))
                } else {
                    reconnect_of(app, id.1)
                };
                if let Some((state, progress)) = state {
                    device_connection(id, state, progress, step, w);
                }
            }
        }
    }
}

/// 書き込んだデバイスの接続の状態。電源を入れても変わらないものには、対処も添える。
fn device_connection(
    id: DeviceId,
    state: TextId,
    progress: Progress,
    step: Option<NextStep>,
    w: &mut Writer,
) {
    let line = format::label_value(w.lang, TextId::ConnectionLabel, w.text(state));
    w.styled(2, &line, state_style(progress, w));
    // 同じ対処が「今すること」に出ていれば、繰り返さない。
    let is_told = matches!(step, Some(NextStep::Fix { .. }));
    match state {
        TextId::ConnectKeyRejected if !is_told => {
            w.styled(2, w.text(TextId::KeyRejectedHelp), Style::new());
        }
        TextId::ConnectNotFound if !is_told => {
            w.styled(2, w.text(TextId::NotFoundHelp), Style::new());
        }
        TextId::ConnectUnavailable => {
            w.styled(2, w.text(TextId::ConnectCommand), Style::new());
            w.command(&format!("bluetoothctl connect {}", id.1));
        }
        _ => {}
    }
}

/// 書き込んでいない、使用中だったデバイスの全台。
fn reconnected(app: &App, w: &mut Writer) {
    let written: Vec<BdAddr> = app.outcome.devices.keys().map(|id| id.1).collect();
    let mut connections = all_connections(app);
    connections.retain(|c| !written.contains(&c.address));
    if connections.is_empty() {
        return;
    }
    w.heading(w.text(TextId::HeadingReconnected));
    for connection in connections {
        let line = format::named_device(w.lang, connection.name, connection.address);
        w.hanging("- ", &line, w.theme.heading());
        let state = w.text(connection.state);
        w.styled(2, state, state_style(connection.progress, w));
    }
}

pub(super) fn manual_restart(app: &App, w: &mut Writer) {
    w.paragraph(TextId::RestartManually);
    restart_command(app, w);
}

fn restart_command(app: &App, w: &mut Writer) {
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

fn undo_command(app: &App, undo: &Undo) -> String {
    let command = format!("sh {}", format::shell_path(&undo.script));
    format::root_command(app.elevator(), &command)
}

/// 1 画面目に出す戻し方。コマンドが複数あるときは、一部だけを実行されないよう、
/// 個数と実行の仕方だけを示す。
fn undo_first(app: &App, w: &mut Writer) {
    let undos = &app.outcome.undos;
    let [undo] = &undos[..] else {
        if !undos.is_empty() {
            w.blank();
            let count = undos.len().to_string();
            let line = format::fill(w.lang, TextId::RestoreManyBelow, &[&count]);
            w.styled(0, &line, w.theme.heading());
        }
        return;
    };
    w.blank();
    w.styled(0, w.text(TextId::RestoreWith), w.theme.heading());
    w.command(&undo_command(app, undo));
}

/// 複数のときのコマンドの全部と、バックアップの場所。
fn undo_details(app: &App, w: &mut Writer) {
    if app.outcome.undos.is_empty() {
        return;
    }
    if app.outcome.undos.len() > 1 {
        w.heading(w.text(TextId::HeadingUndo));
        undo_commands(app, w);
    } else {
        // コマンドは先に出しているので、バックアップを手で戻す方法と読まれないよう、見出しを付けない。
        w.blank();
    }
    backups(app, w);
}

/// 置き換える前の設定への戻し方と、そのバックアップの場所のすべて。
pub(super) fn undo(app: &App, w: &mut Writer) {
    if app.outcome.undos.is_empty() {
        return;
    }
    w.heading(w.text(TextId::HeadingUndo));
    undo_commands(app, w);
    backups(app, w);
}

/// 1 回しか置き換えていなければ、対象はデバイスごとの結果と同じなので書かない。
fn undo_targets(app: &App, devices: &mut dyn Iterator<Item = &DeviceId>, w: &mut Writer) {
    if app.outcome.undos.len() > 1 {
        let names: Vec<String> = devices
            .map(|id| format::device_name(w.lang, app.result_name(*id)))
            .collect();
        w.styled(2, &format::targets(w.lang, &names), Style::new());
    }
}

fn undo_commands(app: &App, w: &mut Writer) {
    let undos = &app.outcome.undos;
    w.paragraph(TextId::RestoreWith);
    if undos.len() > 1 {
        w.paragraph(TextId::RestoreInOrder);
    }
    // 新しいものから戻すと、最後に最初のバックアップの内容になる。
    for undo in undos.iter().rev() {
        w.command(&undo_command(app, undo));
        undo_targets(app, &mut undo.devices.iter(), w);
    }
}

fn backups(app: &App, w: &mut Writer) {
    for (label, is_original) in [(TextId::BackupAt, true), (TextId::BackupOfWritten, false)] {
        let backups = app.outcome.first_backups(is_original);
        if !backups.is_empty() {
            w.paragraph(label);
        }
        for (directory, devices) in backups {
            w.command(directory);
            undo_targets(app, &mut devices.iter(), w);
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
