//! 1 台分の、書き込みの進行と結果。

use dualbooth_core::protocol::{DeviceResult, ReconnectResult, Request, ServiceResult, StageName};
use dualbooth_core::{BdAddr, ConnectState};
use ratatui::style::Style;

use super::page::{Page, Writer};
use crate::app::{App, Button, DeviceId, NextStep, Record, RestartNeed, Undo};
use crate::format::{self, NAME_LIMIT};
use crate::text::TextId;

/// 補助コマンドが結果を返すまで。閉じられない。
pub(super) fn writing(app: &App, id: DeviceId, mut w: Writer) -> Page {
    title(app, id, &mut w);
    steps(&running_steps(app), &mut w);
    w.blank();
    if app.run.as_ref().is_some_and(|r| !r.is_authenticated) {
        w.paragraph(TextId::AuthWaiting);
    }
    w.paragraph(TextId::WritingNoInput);
    Page::new(app, TextId::TitleWriting, w.finish())
}

/// 80×24 でスクロールせずに、今することと戻し方が分かる順に並べる。
pub(super) fn page(app: &App, id: DeviceId, mut w: Writer) -> Page {
    title(app, id, &mut w);
    let Some(record) = app.records.get(id) else {
        return Page::with_buttons(app, TextId::TitleResult, w);
    };
    let progress = finished_steps(app, id, record);
    if let Some(progress) = &progress {
        steps(progress, &mut w);
    } else {
        outcome(app, id, record, false, &mut w);
        connection(app, id, &mut w);
    }
    let mut now = w.fresh();
    what_to_do(app, id, record, &mut now);
    w.section(now);

    // 再起動するコマンドは、要るときだけ先に出す。
    let is_restart_needed = app.restart_need(id) != RestartNeed::NotNeeded;
    let mut commands = w.fresh();
    if is_restart_needed {
        restart_command(app, id, &mut commands);
    }
    undo_first(app, record, &mut commands);
    w.section(commands);

    let mut rest = w.fresh();
    remarks(app, id, record, &mut rest);
    w.section(rest);
    let mut devices = w.fresh();
    // 結果では、この 1 台の状態は「接続」に出ている。
    let shown = progress.is_none().then_some(id.1);
    reconnected(app, record, shown, &mut devices);
    w.section(devices);
    let mut undos = w.fresh();
    undo_later(app, record, &mut undos);
    w.section(undos);
    let mut origin = w.fresh();
    source(app, id, record, &mut origin);
    w.section(origin);
    let title = if progress.is_some() {
        TextId::TitleWriting
    } else {
        TextId::TitleResult
    };
    Page::with_buttons(app, title, w)
}

/// 詳細ペインの「このアプリでの結果」。
pub(super) fn brief(app: &App, id: DeviceId, w: &mut Writer) {
    let is_writing = app
        .run
        .as_ref()
        .is_some_and(|r| r.device == id && !r.has_result);
    match app.records.get(id) {
        _ if is_writing => w.styled(0, w.text(TextId::WritingNow), w.theme.selected()),
        Some(record) => {
            outcome(app, id, record, true, w);
            connection(app, id, w);
        }
        None => {
            w.paragraph(TextId::NotWrittenYet);
            connection(app, id, w);
        }
    }
    if matches!(connection_state(app, id), Some((TextId::WakeDevice, _))) {
        w.warning(w.text(TextId::WakeDeviceHelp));
    }
    if let Some(record) = app.records.get(id) {
        let mut undo = w.fresh();
        undo_first(app, record, &mut undo);
        w.section(undo);
    }
}

fn title(app: &App, id: DeviceId, w: &mut Writer) {
    let name = format::short_name(w.lang, app.name(id));
    w.styled(0, &format!("{name}  {}", id.1), w.theme.heading());
}

// ---- 段階 ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    Waiting,
    Running,
    Finished,
}

type Step = (TextId, Progress);

/// 段階の一覧。状態の桁をそろえる。
fn steps(steps: &[Step], w: &mut Writer) {
    let columns = steps.iter().map(|&(id, _)| format::width(w.text(id)));
    let columns = columns.max().unwrap_or(0);
    for &(id, progress) in steps {
        let (state, style) = match progress {
            Progress::Waiting => (TextId::StageWaiting, Style::new()),
            Progress::Running => (TextId::StageRunning, w.theme.selected()),
            Progress::Finished => (TextId::StageDone, w.theme.success()),
        };
        let label = format::cell(w.text(id), columns);
        w.styled(0, &format!("{label}  {}", w.text(state)), style);
    }
}

/// 補助コマンドが結果を返すまでの段階。
fn running_steps(app: &App) -> Vec<Step> {
    let Some(run) = &app.run else {
        return vec![];
    };
    let stop = (TextId::StageStop, Some(StageName::Stopping));
    let write = (TextId::StageWrite, Some(StageName::Writing));
    let start = (TextId::StageStart, Some(StageName::Starting));
    let mut stages = vec![(TextId::StepAuth, None)];
    let restarts = match &run.request {
        Request::Write { restart: true, .. } => {
            stages.extend([stop, write, start]);
            true
        }
        Request::Write { .. } => {
            stages.push(write);
            false
        }
        Request::Restart { .. } => {
            stages.extend([stop, start]);
            true
        }
    };
    let position = stages.iter().position(|&(_, stage)| stage == run.stage);
    // 認証が済んでから最初の段階が届くまでは、次の段階の準備をしている。
    let is_preparing = run.is_authenticated && run.stage.is_none();
    let current = position.unwrap_or(0) + usize::from(is_preparing);
    let mut steps: Vec<Step> = stages
        .iter()
        .enumerate()
        .map(|(i, &(id, _))| {
            let progress = match i.cmp(&current) {
                std::cmp::Ordering::Less => Progress::Finished,
                std::cmp::Ordering::Equal => Progress::Running,
                std::cmp::Ordering::Greater => Progress::Waiting,
            };
            (id, progress)
        })
        .collect();
    if restarts {
        steps.push((TextId::StepConnect, Progress::Waiting));
    }
    steps
}

/// サービスの結果が届いてから、すべて終わるまでの段階。順調に進んでいるときだけ示し、
/// 失敗があれば結果のほうを示す。
fn finished_steps(app: &App, id: DeviceId, record: &Record) -> Option<Vec<Step>> {
    let is_finishing = app.run.as_ref().is_some_and(|r| r.device == id);
    let is_connecting = app.attempted() == Some(id);
    let is_restarted = record.service_result() == Some(ServiceResult::Restarted);
    let is_clean = record.is_written()
        && !record.has_died
        && (is_restarted
            || (is_connecting && record.service_result() != Some(ServiceResult::StartFailed)));
    if !(is_finishing || is_connecting) || !is_clean {
        return None;
    }
    let mut stages = vec![TextId::StepAuth];
    if is_restarted {
        stages.push(TextId::StageStop);
    }
    if !record.was_restart_only {
        stages.push(TextId::StageWrite);
    }
    if is_restarted {
        stages.push(TextId::StageStart);
    }
    let done = stages.into_iter().map(|id| (id, Progress::Finished));
    let mut steps: Vec<Step> = done.collect();
    if record.is_target() {
        let is_trying = matches!(reconnect_of(app, id.1), Some(ReconnectResult::Trying));
        let progress = if record.connect.is_done() {
            Progress::Finished
        } else if is_connecting || is_trying {
            Progress::Running
        } else {
            Progress::Waiting
        };
        steps.push((TextId::StepConnect, progress));
    }
    Some(steps)
}

// ---- 結果 ----

/// 書き込みの結果とサービスについての文。`is_brief` なら、問題のないサービスには触れない。
fn outcome(app: &App, id: DeviceId, record: &Record, is_brief: bool, w: &mut Writer) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Tone {
        Good,
        Warning,
        Error,
    }
    // 途中で終わったときは、成功だけが目立たないよう、続きの警告と 1 つの段落にする。
    let written = if record.has_died {
        Tone::Warning
    } else {
        Tone::Good
    };
    let (result, tone) = match record.result {
        Some(DeviceResult::Created) => (TextId::ResultCreated, written),
        Some(DeviceResult::Replaced) => (TextId::ResultReplaced, written),
        Some(DeviceResult::AlreadyExists) => (TextId::ResultAlreadyExists, Tone::Warning),
        Some(DeviceResult::Failed) => (TextId::ResultFailed, Tone::Error),
        None => (TextId::ErrHelperDied, Tone::Error),
    };
    let mut parts = vec![(result, tone)];
    if record.has_died && result != TextId::ErrHelperDied {
        parts.push((TextId::ErrHelperDied, Tone::Warning));
    }
    for text in app.records.service_texts(id, app.env.systemd) {
        let tone = match text {
            TextId::ServiceRestarted | TextId::RestartedLater | TextId::ServiceNotNeeded => {
                Tone::Good
            }
            TextId::ServiceStartFailed => Tone::Error,
            _ => Tone::Warning,
        };
        // 次のコマンドを指す文なので、コマンドの見出しにする。
        if text != TextId::RestartIfNotDone && !(is_brief && tone == Tone::Good) {
            parts.push((text, tone));
        }
    }
    // 良い知らせと悪い知らせは、別の段落にする。
    for group in parts.chunk_by(|a, b| (a.1 == Tone::Good) == (b.1 == Tone::Good)) {
        let texts: Vec<String> = match group {
            // 1 つの項目としてだけ出すときは、句点を付けない。
            [(id, Tone::Good)] if is_brief => vec![w.text(*id).to_owned()],
            _ => group
                .iter()
                .map(|&(id, _)| format::sentence(w.lang, id))
                .collect(),
        };
        let text = format::sentences(w.lang, &texts);
        let has_error = group.iter().any(|&(_, tone)| tone == Tone::Error);
        if group[0].1 == Tone::Good {
            // 書けなかった後の補足は、成功に見せない。
            let style = if tone == Tone::Good {
                w.theme.success()
            } else {
                Style::new()
            };
            w.styled(0, &text, style);
        } else if has_error {
            w.hanging("! ", &text, w.theme.error());
        } else {
            w.warning(&text);
        }
    }
    if !record.is_written() && record.success.is_some() {
        w.paragraph(TextId::ResultStillWritten);
    }
}

/// 使用中だったデバイスの復帰。戻っていないという結果があれば、それを優先する。
fn reconnect_of(app: &App, address: BdAddr) -> Option<ReconnectResult> {
    let results = app.records.iter().flat_map(|(_, r)| &r.reconnect);
    let results = results.filter(|(a, _)| *a == address).map(|&(_, r)| r);
    results.min_by_key(|r| *r == ReconnectResult::Connected)
}

fn reconnect_state(result: ReconnectResult) -> (TextId, Progress) {
    match result {
        ReconnectResult::Trying => (TextId::Reconnecting, Progress::Running),
        ReconnectResult::Connected => (TextId::Reconnected, Progress::Finished),
        ReconnectResult::Failed | ReconnectResult::NotFound => {
            (TextId::WakeDevice, Progress::Waiting)
        }
    }
}

fn first_state(app: &App, id: DeviceId, state: ConnectState) -> (TextId, Progress) {
    use Progress::{Finished, Running, Waiting};
    match state {
        ConnectState::Waiting if app.is_waiting(id) => (TextId::ConnectWaiting, Waiting),
        ConnectState::Waiting if app.attempted() == Some(id) => (TextId::Connecting, Running),
        ConnectState::Waiting => (TextId::ConnectNotYet, Waiting),
        ConnectState::Connecting => (TextId::Connecting, Running),
        ConnectState::Connected => (TextId::Reconnected, Finished),
        ConnectState::Ready => (TextId::ConnectReady, Finished),
        ConnectState::Failed => (TextId::ConnectFailed, Waiting),
        ConnectState::KeyRejected => (TextId::ConnectKeyRejected, Waiting),
        ConnectState::PowerOff => (TextId::ConnectPowerOff, Waiting),
        ConnectState::NotFound => (TextId::ConnectNotFound, Waiting),
        ConnectState::Unavailable => (TextId::ConnectUnavailable, Waiting),
    }
}

/// 接続の状態。最初の接続の対象でも、始まるまでは、補助コマンドの再接続の経過を示す。
fn connection_state(app: &App, id: DeviceId) -> Option<(TextId, Progress)> {
    // サービスが止まっているか、再起動していない間は、つながっているように見せない。
    let is_restart_needed = app.restart_need(id) == RestartNeed::Needed;
    let is_stale = is_restart_needed || app.records.service_down.is_some();
    let returned = || {
        let result = reconnect_of(app, id.1)?;
        (result != ReconnectResult::Connected || !is_stale).then(|| reconnect_state(result))
    };
    let Some(record) = app.records.get(id).filter(|r| r.is_target()) else {
        return returned();
    };
    // 再起動するまでは、始まらない。
    if is_restart_needed {
        return None;
    }
    let state = first_state(app, id, record.connect);
    if app.run.is_some() && !record.connect.is_done() {
        return returned().or(Some(state));
    }
    Some(state)
}

fn connection(app: &App, id: DeviceId, w: &mut Writer) {
    if let Some((state, progress)) = connection_state(app, id) {
        let line = format::label_value(w.lang, TextId::ConnectionLabel, w.text(state));
        w.styled(0, &line, state_style(progress, w));
    }
}

fn state_style(progress: Progress, w: &Writer) -> Style {
    match progress {
        Progress::Running => w.theme.selected(),
        Progress::Waiting => w.theme.warning(),
        Progress::Finished => w.theme.success(),
    }
}

// ---- 今すること ----

fn what_to_do(app: &App, id: DeviceId, record: &Record, w: &mut Writer) {
    let step = app.next_step(id);
    if let Some(step) = step {
        next_step(app, id, step, w);
    } else if record.success.is_none() {
        if record.is_unsettled() {
            w.warning(w.text(TextId::HintDied));
        }
        let is_own_run = app.run.as_ref().is_some_and(|r| r.device == id);
        if is_own_run && record.reconnect.is_empty() {
            w.note(TextId::PowerChecking);
        }
    }
    let buttons = app.result_buttons(id);
    if record.result == Some(DeviceResult::AlreadyExists) && buttons.contains(&Button::Retry) {
        w.note(TextId::ResultRetryExists);
    }
    // 順番待ちの案内には、同じことが書いてある。
    let is_told = matches!(step, Some(NextStep::WaitInLine(_)));
    if let Some(attempt) = app.attempted()
        && attempt != id
        && !is_told
        && (buttons.contains(&Button::ConnectAgain) || buttons.contains(&Button::RestartNow))
    {
        w.warning(&named(app, TextId::OtherConnecting, attempt));
    }
    if app.records.is_power_lost() {
        w.warning(w.text(TextId::PowerNotRestored));
    }
    let is_away =
        |r: &ReconnectResult| matches!(r, ReconnectResult::Failed | ReconnectResult::NotFound);
    if record.reconnect.iter().any(|(_, result)| is_away(result)) {
        w.warning(w.text(TextId::WakeDeviceHelp));
    }
}

/// 文の中に、デバイスの名前を入れる。
fn named(app: &App, text: TextId, id: DeviceId) -> String {
    format::fill(app.config.lang, text, &[&app.label(id, NAME_LIMIT)])
}

fn next_step(app: &App, id: DeviceId, step: NextStep, w: &mut Writer) {
    let lang = w.lang;
    match step {
        NextStep::Restart => {
            let how = if app.env.systemd {
                TextId::RestartToConnect
            } else {
                TextId::RestartManuallyToConnect
            };
            let parts = [TextId::FirstConnectAfterRestart, how].map(|id| w.text(id));
            w.warning(&format::sentences(lang, &parts));
        }
        NextStep::RestartOnly => w.warning(w.text(TextId::RestartAfterConnect)),
        NextStep::NoFirstConnect => w.paragraph(TextId::NoFirstConnect),
        NextStep::Done => w.styled(0, w.text(TextId::FirstConnectDone), w.theme.success()),
        NextStep::TurnDeviceOn => {
            w.warning(w.text(TextId::FirstConnect));
            w.note(TextId::ConnectingClose);
            if app.has_queue_besides(id) {
                w.note(TextId::StopStopsQueue);
            }
        }
        NextStep::WaitForHelper => {
            w.warning(w.text(TextId::FirstConnectSoon));
            w.note(TextId::ConnectingClose);
        }
        NextStep::WaitInLine(attempt) => {
            w.warning(&named(app, TextId::FirstConnectQueued, attempt));
        }
        NextStep::WaitForOwnRun => w.warning(w.text(TextId::FirstConnectWait)),
        NextStep::WaitForOtherRun(run) => w.warning(&named(app, TextId::OtherProcessing, run)),
        NextStep::TurnPowerOn => w.warning(w.text(TextId::FirstConnectPowerOff)),
        NextStep::ConnectManually => {
            w.warning(w.text(TextId::FirstConnectManually));
            w.paragraph(TextId::ConnectCommand);
            w.command(&format!("bluetoothctl connect {}", id.1));
        }
        NextStep::FixKey => {
            let parts = [TextId::FirstConnectKeyRejected, TextId::KeyRejectedHelp];
            w.warning(&format::sentences(lang, &parts.map(|id| w.text(id))));
        }
        NextStep::FixAdapter => w.warning(w.text(match app.restart_need(id) {
            RestartNeed::Unknown => TextId::FirstConnectNotFoundManual,
            RestartNeed::Needed | RestartNeed::NotNeeded => TextId::FirstConnectNotFound,
        })),
        NextStep::ConnectAgain => {
            w.warning(w.text(TextId::FirstConnectPending));
            w.styled(2, w.text(TextId::FirstConnectHelp), Style::new());
        }
    }
}

// ---- コマンド ----

/// 手動で再起動するコマンド。
fn restart_command(app: &App, id: DeviceId, w: &mut Writer) {
    w.paragraph(match app.restart_need(id) {
        RestartNeed::Unknown => TextId::RestartIfNotDone,
        RestartNeed::Needed | RestartNeed::NotNeeded => TextId::RestartManually,
    });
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

fn undo_command(app: &App, undo: &Undo, w: &mut Writer) {
    let command = format!("sh {}", format::shell_path(&undo.script));
    w.command(&format::root_command(app.elevator(), &command));
}

/// 最初に置き換える前の設定への戻し方。何度置き換えていても、これだけで戻る。
fn undo_first(app: &App, record: &Record, w: &mut Writer) {
    let Some(undo) = record.undos.first() else {
        return;
    };
    w.styled(0, w.text(TextId::RestoreWith), w.theme.heading());
    undo_command(app, undo, w);
    w.paragraph(if record.was_created_here {
        TextId::BackupOfWritten
    } else {
        TextId::BackupAt
    });
    w.command(&undo.directory);
}

/// 2 回目以降の置き換えの前への戻し方。新しい順。
fn undo_later(app: &App, record: &Record, w: &mut Writer) {
    let later = record.undos.get(1..).unwrap_or_default();
    if later.is_empty() {
        return;
    }
    w.paragraph(TextId::RestoreLater);
    for undo in later.iter().rev() {
        undo_command(app, undo, w);
    }
}

// ---- 補足 ----

fn remarks(app: &App, id: DeviceId, record: &Record, w: &mut Writer) {
    let is_restart_needed = app.restart_need(id) != RestartNeed::NotNeeded;
    if !is_restart_needed && record.service_result() == Some(ServiceResult::StopFailed) {
        restart_command(app, id, w);
    }
    if app.result_buttons(id).contains(&Button::RestartNow) {
        w.note(TextId::RestartNowNote);
    }
    if record.success.is_some_and(|s| s.has_dropped_services()) {
        w.warning(w.text(TextId::ServicesNotKept));
    }
    if record.is_unsettled() {
        if record.success.is_some() {
            w.warning(w.text(TextId::HintDied));
        }
        if app.env.systemd {
            w.paragraph(TextId::CheckService);
            w.command("systemctl status bluetooth");
        }
    }
}

/// この回に使用中だったデバイス。`shown` は、ほかで示しているもの。
fn reconnected(app: &App, record: &Record, shown: Option<BdAddr>, w: &mut Writer) {
    let rows = record.reconnect.iter();
    let mut rows = rows
        .filter(|(address, _)| Some(*address) != shown)
        .peekable();
    if rows.peek().is_none() {
        return;
    }
    w.styled(0, w.text(TextId::HeadingReconnected), w.theme.heading());
    for &(address, result) in rows {
        let (state, progress) = reconnect_state(result);
        let name = app.reconnected_name(address);
        let line = format::state_row(w.lang, name, address, state);
        w.styled(0, &line, state_style(progress, w));
    }
}

/// 書き込んだ内容の読み込み元。
fn source(app: &App, id: DeviceId, record: &Record, w: &mut Writer) {
    let Some(source) = &record.source else {
        return;
    };
    // 鍵は記録に残さないので、一覧になければ、読み直すまで書き込めない。
    w.paragraph(if app.device(id).is_some() {
        TextId::LoadingFrom
    } else {
        TextId::WriteFromSource
    });
    w.command(&source.path().to_string_lossy());
}
