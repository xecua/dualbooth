//! 書き込む内容を確かめる画面。

use dualbooth_core::{BdAddr, LinuxStatus};
use ratatui::style::Style;

use super::page::{Page, Writer};
use crate::app::App;
use crate::format::{self, width};
use crate::text::TextId;

pub(super) fn page(app: &App, mut w: Writer) -> Page {
    let lang = w.lang;
    let selected = app.selected();

    // 件数が多くても先に目に入るよう、影響を一覧より前に置く。
    let statuses: Vec<LinuxStatus> = selected.iter().map(|&id| app.status(id)).collect();
    w.heading(&format::plan_summary(lang, &statuses));
    w.heading(w.text(TextId::HeadingNotes));
    if app.may_replace() {
        w.warning(w.text(TextId::ReplaceLoses));
        w.note(TextId::KeepsServices);
    }
    w.note(TextId::WillTrust);
    if app.env.systemd {
        w.note(TextId::WillDisconnectAll);
        for keyboard in &app.keyboards {
            let name = format::display_name(&keyboard.name);
            let line = if name.is_empty() {
                w.text(TextId::KeyboardUnnamed).to_owned()
            } else {
                format::fill(lang, TextId::KeyboardNamed, &[&name])
            };
            w.warning(&line);
        }
        if !app.keyboards.is_empty() {
            w.styled(2, w.text(TextId::KeyboardInUse), Style::new());
        }
        if app.is_keyboard_selected() {
            w.warning(w.text(TextId::KeyboardIsTarget));
        }
    } else {
        w.warning(w.text(TextId::NoSystemd));
    }
    if let Some(path) = &app.env.untrusted_helper {
        let path = path.to_string_lossy();
        w.warning(&format::label_value(lang, TextId::UntrustedHelper, &path));
        w.styled(2, w.text(TextId::UntrustedHelperNote), Style::new());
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
