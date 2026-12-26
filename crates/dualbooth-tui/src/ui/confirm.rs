//! 書き込む内容を確かめる画面。

use dualbooth_core::{BdAddr, LinuxStatus};
use ratatui::style::Style;

use super::page::{Page, Writer};
use crate::app::{App, DeviceId};
use crate::format::{self, width};
use crate::text::TextId;

pub(super) fn page(app: &App, mut w: Writer) -> Page {
    let lang = w.lang;
    let selected = app.selected();

    // 80×24 の 1 画面目に入るよう、先に知らないと困る順に置き、注意は対象ごとにまとめる。
    let statuses: Vec<LinuxStatus> = selected.iter().map(|&id| app.status(id)).collect();
    w.styled(0, &format::plan_summary(lang, &statuses), w.theme.heading());
    names(app, &selected, &mut w);
    let mut premises = vec![w.text(TextId::ChooseWorkingInWindows)];
    if app.may_replace() {
        premises.push(w.text(TextId::RepairedInLinux));
    }
    w.warning(&format::sentences(lang, &premises));
    if let Some(path) = &app.env.untrusted_helper {
        w.warning(w.text(TextId::UntrustedHelperNote));
        let path = path.to_string_lossy();
        w.command(&format::label_value(lang, TextId::UntrustedHelper, &path));
    }
    if app.env.systemd {
        keyboards(app, &mut w);
    }
    if app.may_replace() {
        let losses = [TextId::ReplaceLoses, TextId::KeepsServices].map(|id| w.text(id));
        w.warning(&format::sentences(lang, &losses));
    }
    w.note(TextId::WillTrust);
    if app.env.systemd {
        w.note(TextId::WillDisconnectAll);
    } else {
        w.warning(w.text(TextId::NoSystemd));
    }

    w.heading(&format::heading_count(
        lang,
        TextId::HeadingDevices,
        selected.len(),
    ));
    let mut adapter: Option<BdAddr> = None;
    for id in selected {
        let Some(device) = app.device(id) else {
            continue;
        };
        if adapter != Some(id.0) {
            adapter = Some(id.0);
            let line = format::label_value(lang, TextId::Adapter, &id.0.to_string());
            w.styled(0, &line, Style::new());
            if app.is_adapter_missing(id.0) {
                w.warning_at(2, w.text(TextId::AdapterMissing));
                w.styled(4, w.text(TextId::AdapterMissingEffect), Style::new());
            }
        }
        let name = format::device_name(lang, app.name(id));
        w.hanging("  - ", &name, w.theme.heading());
        let facts = format!("{}  {}", device.address, format::kind(lang, device.kind));
        let (plan, style) = match app.status(id) {
            LinuxStatus::NotPaired => (TextId::WillCreate, Style::new()),
            LinuxStatus::Paired => (TextId::WillReplace, w.theme.warning()),
            LinuxStatus::Unknown => (TextId::WillReplaceIfExists, w.theme.warning()),
        };
        let plan = w.text(plan);
        // 名前の下に、アドレスと種別、書き込み方を並べる。
        if 4 + width(&facts) + 2 + width(plan) <= w.columns {
            let mut line = ratatui::text::Line::raw(format!("    {facts}  "));
            line.push_span(ratatui::text::Span::styled(plan, style));
            w.line(line);
        } else {
            w.styled(4, &facts, Style::new());
            w.styled(4, plan, style);
        }
        for problem in format::problems(lang, device) {
            w.warning_at(4, &problem);
        }
    }
    Page::with_buttons(app, TextId::TitleConfirm, w)
}

/// 対象の名前を、置き換えと新規に分けて 1 行ずつ並べる。全台は下の一覧に出す。
fn names(app: &App, selected: &[DeviceId], w: &mut Writer) {
    for (status, label) in [
        (LinuxStatus::Paired, TextId::NamesReplace),
        (LinuxStatus::Unknown, TextId::NamesReplaceIfExists),
        (LinuxStatus::NotPaired, TextId::NamesCreate),
    ] {
        let names: Vec<String> = selected
            .iter()
            .filter(|&&id| app.status(id) == status)
            .map(|&id| format::short_name(w.lang, app.name(id)))
            .collect();
        if !names.is_empty() {
            let line = format::names_line(w.lang, Some(label), &names, w.columns);
            w.styled(0, &line, Style::new());
        }
    }
}

/// 使用中のキーボードは、再起動してつながり直すまで使えない。
fn keyboards(app: &App, w: &mut Writer) {
    if app.keyboards.is_empty() {
        return;
    }
    let names: Vec<&str> = app.keyboards.iter().map(|k| k.name.as_str()).collect();
    let in_use = format::keyboards_in_use(w.lang, &names);
    let effect = w.text(TextId::KeyboardInUse);
    w.warning(&format::sentences(w.lang, &[in_use.as_str(), effect]));
    if app.is_keyboard_selected() {
        w.warning(w.text(TextId::KeyboardIsTarget));
    }
}
