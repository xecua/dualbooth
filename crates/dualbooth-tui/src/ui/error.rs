//! 失敗の原因と、次にできることを示す画面。

use dualbooth_core::LoadError;
use dualbooth_core::protocol::{PrepareCode, Request};
use ratatui::style::Style;

use super::page::{Page, Writer};
use super::result;
use crate::app::{App, Failure};
use crate::format;
use crate::text::TextId;

/// 原因と、次にできること。コードやエラー番号は出さない。
fn messages(failure: &Failure) -> (TextId, TextId) {
    use TextId::*;
    match failure {
        Failure::Load(error) => match error {
            LoadError::NotFound(_) => (ErrNotFound, HintCheckPath),
            LoadError::PermissionDenied(_) => (ErrPermission, HintPermission),
            LoadError::Io(..) => (ErrIo, HintIo),
            LoadError::NotAWindowsDrive(_) => (ErrNotAWindowsDrive, HintDrive),
            LoadError::NotAHive => (ErrNotAHive, HintOtherMethod),
            LoadError::NotARegFile => (ErrNotARegFile, HintOtherMethod),
            LoadError::Corrupt => (ErrCorrupt, HintRecreate),
            LoadError::TooLarge => (ErrTooLarge, HintOtherMethod),
            LoadError::NoControlSet | LoadError::AmbiguousControlSet => {
                (ErrControlSet, HintControlSet)
            }
            LoadError::NoBluetoothKeys => (ErrNoKeys, HintNoKeys),
        },
        Failure::AuthCancelled => (ErrAuthCancelled, HintAuth),
        Failure::AuthFailed => (ErrAuthFailed, HintAuth),
        Failure::NoElevator => (ErrNoElevator, HintNoElevator),
        Failure::HelperMissing => (ErrHelperMissing, HintHelper),
        Failure::HelperVersion => (ErrHelperVersion, HintHelper),
        Failure::HelperDied => (ErrHelperDied, HintDied),
        Failure::Busy => (ErrBusy, HintBusy),
        Failure::Rejected => (ErrRejected, HintRejected),
        Failure::UnsafePath => (ErrUnsafePath, HintUnsafePath),
        Failure::Prepare(PrepareCode::NoSpace) => (ErrPrepare, HintNoSpace),
        Failure::Prepare(PrepareCode::ReadOnly) => (ErrPrepare, HintReadOnly),
        Failure::Prepare(PrepareCode::Io) => (ErrPrepare, HintPrepare),
    }
}

pub(super) fn page(app: &App, mut w: Writer) -> Page {
    let Some(error) = &app.error else {
        return Page::with_buttons(app, TextId::TitleError, w);
    };
    let (cause, hint) = messages(&error.failure);
    w.hanging("! ", w.text(cause), w.theme.error());
    let path = match &error.failure {
        Failure::Load(
            LoadError::NotFound(path)
            | LoadError::PermissionDenied(path)
            | LoadError::Io(path, _)
            | LoadError::NotAWindowsDrive(path),
        ) => Some(path.as_path()),
        Failure::Load(_) => error.load_path(),
        _ => None,
    };
    if let Some(path) = path {
        w.blank();
        w.paragraph(TextId::ErrorTarget);
        w.command(&path.to_string_lossy());
    }
    w.heading(w.text(TextId::HeadingNext));
    w.paragraph(hint);

    if matches!(error.failure, Failure::AuthCancelled | Failure::AuthFailed)
        && let Some(name) = app.elevator().and_then(|e| e.command_name())
    {
        w.blank();
        let line = format::label_value(w.lang, TextId::ElevatorInUse, name);
        w.styled(0, &line, Style::new());
    }
    if error.failure == Failure::HelperDied {
        if app.env.systemd {
            w.blank();
            w.paragraph(TextId::CheckService);
            w.command("systemctl status bluetooth");
        }
        result::manual_restart(app, &mut w);
        partial_results(app, error.request(), &mut w);
    }
    Page::with_buttons(app, TextId::TitleError, w)
}

/// 途中で終わるまでに届いた結果。
fn partial_results(app: &App, request: Option<&Request>, w: &mut Writer) {
    let Some(Request::Write { devices, .. }) = request else {
        return;
    };
    let received: Vec<_> = devices
        .iter()
        .map(|d| (d.adapter, d.address))
        .filter_map(|id| Some((id, app.outcome.devices.get(&id)?)))
        .collect();
    if received.is_empty() {
        return;
    }
    w.heading(w.text(TextId::PartialResults));
    for (id, written) in received {
        result::device(app, id, written, w);
    }
}
