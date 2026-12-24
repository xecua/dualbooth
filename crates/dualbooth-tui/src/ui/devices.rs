//! アダプターとデバイスを選ぶ画面。

use dualbooth_core::Device;
use ratatui::style::Style;
use ratatui::text::Line;

use super::page::{Page, Scroll, Writer};
use crate::app::{App, DeviceId};
use crate::format::{self, cell, width};
use crate::text::TextId;

/// アドレスの表記の桁数。
const ADDRESS_WIDTH: usize = 17;
/// 行の頭の `> [x] `。
const MARK_WIDTH: usize = 6;
const GAP: &str = "  ";

/// 列の幅。種別と状態は、一覧にあるものが収まる幅にする。
struct Columns {
    name: usize,
    kind: usize,
    status: usize,
}

impl Columns {
    fn new(app: &App, w: &Writer) -> Self {
        let widest = |header: TextId, values: &mut dyn Iterator<Item = &'static str>| {
            values.map(width).chain([width(w.text(header))]).max()
        };
        let mut kinds = app.devices().map(|(_, d)| format::kind(w.lang, d.kind));
        let mut statuses = [
            TextId::StatusNotPaired,
            TextId::StatusPaired,
            TextId::StatusUnknown,
        ]
        .into_iter()
        .map(|id| w.text(id));
        let kind = widest(TextId::ColumnKind, &mut kinds).unwrap_or(0);
        let status = widest(TextId::ColumnStatus, &mut statuses).unwrap_or(0);
        let fixed = MARK_WIDTH + ADDRESS_WIDTH + kind + status + GAP.len() * 3;
        Self {
            name: w.columns.saturating_sub(fixed),
            kind,
            status,
        }
    }

    fn row(&self, mark: &str, name: &str, address: &str, kind: &str, status: &str) -> String {
        [
            format!("{mark} {}", cell(name, self.name)),
            cell(address, ADDRESS_WIDTH),
            cell(kind, self.kind),
            cell(status, self.status),
        ]
        .join(GAP)
    }
}

pub(super) fn page(app: &App, mut w: Writer) -> Page {
    let columns = Columns::new(app, &w);
    let mut top = w.fresh();
    let header = columns.row(
        "     ",
        w.text(TextId::ColumnName),
        w.text(TextId::ColumnAddress),
        w.text(TextId::ColumnKind),
        w.text(TextId::ColumnStatus),
    );
    top.line(Line::styled(header, w.theme.heading()));

    let mut focus = 0;
    let mut index = 0;
    for adapter in app.data.iter().flat_map(|d| &d.adapters) {
        w.blank();
        let address = adapter.address.to_string();
        let heading = format::label_value(w.lang, TextId::Adapter, &address);
        w.styled(0, &heading, w.theme.heading());
        if app.is_adapter_missing(adapter.address) {
            w.warning_at(2, w.text(TextId::AdapterMissing));
        }
        for device in &adapter.devices {
            let id = (adapter.address, device.address);
            let is_selected = app.is_selected(id);
            let mark = if !device.is_writable() {
                "[-]"
            } else if is_selected {
                "[x]"
            } else {
                "[ ]"
            };
            let row = columns.row(
                mark,
                &format::device_name(w.lang, device),
                &device.address.to_string(),
                format::kind(w.lang, device.kind),
                format::status(w.lang, app.status(id)),
            );
            let style = if is_selected {
                w.theme.selected()
            } else {
                Style::new()
            };
            if index == app.cursor {
                focus = w.len();
            }
            w.row(index == app.cursor, &row, style);
            index += 1;
        }
    }

    // 移動しても一覧の高さが変わらないよう、詳細の高さを最も長いものに合わせる。
    let details = |id, device: &Device| detail(app, w.fresh(), id, device);
    let height = app
        .devices()
        .map(|(a, d)| details((a, d.address), d).len())
        .max()
        .unwrap_or(0);
    let mut bottom = w.fresh();
    let count = format::selection(w.lang, app.selected().len(), index);
    bottom.styled(0, &count, w.theme.heading());
    let mut bottom = bottom.finish();
    if let Some((adapter, device)) = app.devices().nth(app.cursor) {
        bottom.extend(details((adapter, device.address), device));
    }
    bottom.resize(height + 1, Line::default());

    let mut page = Page::new(app, TextId::TitleDevices, w.finish());
    page.top = top.finish();
    page.bottom = bottom;
    page.scroll = Scroll::Follow(focus);
    page.keys = vec![
        ("↑↓", TextId::KeyMove),
        ("Space", TextId::KeyToggle),
        ("Enter", TextId::KeyEnter),
        ("Esc", TextId::KeyBack),
    ];
    if app.has_result() {
        page.keys.push(("r", TextId::KeyResult));
    }
    page.keys
        .extend([("?", TextId::KeyGuide), ("q", TextId::KeyQuit)]);
    page.set_notice(app);
    page
}

/// フォーカスのあるデバイスの、行に収まらない情報。
fn detail(app: &App, mut w: Writer, id: DeviceId, device: &Device) -> Vec<Line<'static>> {
    let lang = w.lang;
    let name = format::device_name(lang, device);
    w.styled(0, &name, Style::new());
    if device.name.is_none()
        && let Some(linux_name) = app
            .bluez
            .as_ref()
            .and_then(|b| b.device(id.0, id.1)?.name.as_deref())
    {
        let linux_name = format::display_name(linux_name);
        let line = format::label_value(lang, TextId::LinuxName, &linux_name);
        w.styled(0, &line, Style::new());
    }
    if app.outcome.devices.get(&id).is_some_and(|o| o.is_written()) {
        w.paragraph(TextId::AlreadyWritten);
    }
    for problem in format::problems(lang, device) {
        w.warning(&problem);
    }
    w.finish()
}
