//! 1 台分の、書き込む内容の確認。

use dualbooth_core::LinuxStatus;
use ratatui::style::Style;

use super::page::{Page, Writer};
use crate::app::{App, DeviceId};
use crate::format::{self, NAME_LIMIT};
use crate::text::TextId;

/// 80×24 でスクロールせずに読めるよう、先に知らないと困る順に置く。
pub(super) fn page(app: &App, id: DeviceId, mut w: Writer) -> Page {
    let lang = w.lang;
    let status = app.status(id);
    let kind = app.kind(id).map_or("", |kind| format::kind(lang, kind));
    let name = format::short_name(lang, app.name(id));
    let title = format!("{name}  {}  {kind}", id.1);
    w.styled(0, &title, w.theme.heading());

    match status {
        LinuxStatus::NotPaired => w.paragraph(TextId::ConfirmCreate),
        LinuxStatus::Paired => w.warning(w.text(TextId::ConfirmReplace)),
        LinuxStatus::Unknown => w.warning(w.text(TextId::ConfirmReplaceIfExists)),
    }
    let mut premises = vec![w.text(TextId::ChooseWorkingInWindows)];
    if status != LinuxStatus::NotPaired {
        premises.push(w.text(TextId::RepairedInLinux));
    }
    w.warning(&format::sentences(lang, &premises));
    others(app, id, &mut w);
    if app.env.systemd {
        restart(app, id, &mut w);
    } else {
        w.warning(w.text(TextId::NoSystemd));
    }
    let facts = [TextId::NeedsAuth, TextId::WillTrust].map(|id| w.text(id));
    w.hanging("- ", &format::sentences(lang, &facts), Style::new());

    if let Some(path) = &app.env.untrusted_helper {
        w.warning(w.text(TextId::UntrustedHelperNote));
        w.command(&path.to_string_lossy());
    }
    for problem in app
        .device(id)
        .iter()
        .flat_map(|d| format::problems(lang, d))
    {
        w.warning(&problem);
    }
    if app.is_adapter_missing(id.0) {
        let adapter = format::label_value(lang, TextId::Adapter, &id.0.to_string());
        w.styled(0, &adapter, Style::new());
        let missing = format::sentence(lang, TextId::AdapterMissing);
        let effect = w.text(TextId::AdapterMissingEffect);
        w.warning(&format::sentences(lang, &[missing.as_str(), effect]));
    }
    let full = format::device_name(lang, app.name(id));
    if full != name {
        w.styled(
            0,
            &format::label_value(lang, TextId::ColumnName, &full),
            Style::new(),
        );
    }
    Page::with_buttons(app, TextId::TitleConfirm, w)
}

/// 書き込みで中止する接続か、書き込めるようになるのを待つ処理。
fn others(app: &App, id: DeviceId, w: &mut Writer) {
    let lang = w.lang;
    let named = |text, device| format::fill(lang, text, &[&app.label(device, NAME_LIMIT)]);
    if let Some(run) = &app.run {
        w.warning(&named(TextId::ConfirmWaits, run.device));
    } else if let Some(attempt) = app.attempted() {
        let mut parts = vec![named(TextId::ConfirmAborts, attempt)];
        if app.has_queue_besides(id) {
            parts.push(w.text(TextId::ConfirmAbortsQueue).to_owned());
        }
        w.warning(&format::sentences(lang, &parts));
    }
}

/// 再起動による切断と、つながり直すまで使えないキーボード。
fn restart(app: &App, id: DeviceId, w: &mut Writer) {
    let mut parts = vec![w.text(TextId::WillDisconnectAll).to_owned()];
    if app.is_keyboard(id) {
        parts.push(w.text(TextId::KeyboardIsTarget).to_owned());
    }
    let others = app.keyboards.iter().filter(|k| k.address != Some(id.1));
    let others: Vec<&str> = others.map(|k| k.name.as_str()).collect();
    if !others.is_empty() {
        parts.push(format::keyboards_in_use(w.lang, &others));
        parts.push(w.text(TextId::KeyboardInUse).to_owned());
    }
    w.warning(&format::sentences(w.lang, &parts));
}
