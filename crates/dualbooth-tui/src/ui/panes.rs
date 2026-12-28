//! 常に表示するメイン画面。読み込み元、一覧、詳細のペイン。

use dualbooth_core::{BdAddr, DeviceKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::symbols::border;
use ratatui::text::{Line, Span};

use super::page::{Scroll, Writer, draw_box, draw_lines, more};
use super::{result, theme, writer};
use crate::app::{App, DeviceId, RowState};
use crate::format::{self, cell, width};
use crate::text::TextId;
use crate::theme::Theme;

/// 枠を含む、ペインとモーダルの範囲。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Areas {
    pub source: Rect,
    pub list: Rect,
    pub detail: Rect,
    pub modal: Option<Rect>,
}

/// `notice` は、下端の知らせの行数。
pub(super) fn arrange((columns, rows): (u16, u16), notice: u16, modal: Option<Rect>) -> Areas {
    const TOP: u16 = 1;
    const SOURCE: u16 = 3;
    let left = (columns * 3 / 5).max(48).min(columns);
    // 見出しとキー案内を除く。
    let height = rows.saturating_sub(2 + notice);
    let area = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    Areas {
        source: area(0, TOP, left, SOURCE.min(height)),
        list: area(0, TOP + SOURCE, left, height.saturating_sub(SOURCE)),
        detail: area(left, TOP, columns - left, height),
        modal,
    }
}

pub(super) const KEYS: &[(&str, TextId)] = &[
    ("↑↓/jk Home/End", TextId::KeyMove),
    ("PgUp/PgDn", TextId::KeyDetail),
    ("Enter", TextId::KeyOpen),
    ("o", TextId::KeySource),
    ("?", TextId::KeyGuide),
    ("q", TextId::KeyQuit),
];

/// 背後に回っていれば、フォーカスを反転させない。
pub(super) fn draw(app: &App, areas: &Areas, buf: &mut Buffer) {
    source(app, areas.source, buf);
    list(app, areas.list, buf);
    let theme = theme(app);
    let lines = detail(app, columns_in(areas.detail, 1));
    let (offset, max) = detail_scroll(app, lines.len(), areas.detail);
    let title = heading(app, TextId::PaneDetail);
    let hint = more(app.config.lang, offset, max);
    let border = (border::PLAIN, theme.border());
    draw_box(buf, areas.detail, border, title, &hint, theme);
    draw_lines(buf, areas.detail, 1, lines.iter().skip(offset));
}

fn heading(app: &App, id: TextId) -> Line<'static> {
    Line::styled(crate::text::text(app.config.lang, id), theme(app).heading())
}

/// 枠と左の余白を除いた幅。
fn columns_in(area: Rect, left: u16) -> usize {
    usize::from(area.width.saturating_sub(2 + left))
}

/// 枠を除いた高さ。
fn rows_in(area: Rect) -> usize {
    usize::from(area.height.saturating_sub(2))
}

fn source(app: &App, area: Rect, buf: &mut Buffer) {
    let w = writer(app, columns_in(area, 1));
    let mut title = heading(app, TextId::PaneSource);
    let line = match &app.data {
        Some(data) => {
            if !data.stale.is_empty() {
                let mark = format!("  ! {}", w.text(TextId::MayBeStale));
                title.push_span(Span::styled(mark, w.theme.warning()));
            }
            format::truncate(&format::source_label(w.lang, &data.source), w.columns)
        }
        None => w.text(TextId::SourceNone).to_owned(),
    };
    let border = (border::PLAIN, w.theme.border());
    draw_box(buf, area, border, title, "", w.theme);
    draw_lines(buf, area, 1, [Line::raw(line)].iter());
}

// ---- 一覧 ----

/// 行の頭の `> `。
const MARK_WIDTH: usize = 2;
const GAP: &str = "  ";

/// 列の幅。種別は、広いときだけ出す。
struct Columns {
    name: usize,
    kind: Option<usize>,
    status: usize,
    state: usize,
}

impl Columns {
    fn new(app: &App, rows: &[DeviceId], w: &Writer) -> Self {
        /// 種別の列を出す、ペインの内側の幅。
        const WIDE: usize = 66;
        /// 種別の列を出しても、名前に残す幅。
        const MIN_NAME: usize = 17;
        let widest = |ids: &[TextId]| ids.iter().map(|&id| width(w.text(id))).max().unwrap_or(0);
        let status = widest(&[
            TextId::ColumnStatus,
            TextId::StatusNotPaired,
            TextId::StatusPaired,
            TextId::StatusUnknown,
        ]);
        let state = widest(&[
            TextId::ColumnState,
            TextId::RowWriting,
            TextId::RowConnecting,
            TextId::RowWaiting,
            TextId::RowFinishing,
            TextId::RowNeedsRestart,
            TextId::RowUnknown,
            TextId::RowNotWritten,
            TextId::RowUnconnected,
            TextId::RowDone,
            TextId::RowUnwritable,
            TextId::RowExperimental,
        ]);
        let kinds = rows.iter().filter_map(|&id| app.kind(id));
        let kind = kinds
            .map(|kind| width(format::kind(w.lang, kind)))
            .chain([width(w.text(TextId::ColumnKind))])
            .max()
            .unwrap_or(0);
        let name = w
            .columns
            .saturating_sub(MARK_WIDTH + status + state + GAP.len() * 2);
        let narrow = name.saturating_sub(kind + GAP.len());
        if w.columns >= WIDE && narrow >= MIN_NAME {
            Self {
                name: narrow,
                kind: Some(kind),
                status,
                state,
            }
        } else {
            Self {
                name,
                kind: None,
                status,
                state,
            }
        }
    }

    /// 状態の列の手前まで。
    fn row(&self, mark: &str, name: &str, kind: &str, status: &str) -> String {
        let mut row = format!("{mark} {}{GAP}", cell(name, self.name));
        if let Some(columns) = self.kind {
            row += &cell(kind, columns);
            row += GAP;
        }
        row + &cell(status, self.status) + GAP
    }
}

fn state_style(state: RowState, theme: Theme) -> Style {
    match state {
        RowState::Writing | RowState::Connecting | RowState::Waiting | RowState::Finishing => {
            theme.selected()
        }
        RowState::NeedsRestart | RowState::ResultUnknown | RowState::Unconnected => theme.warning(),
        RowState::NotWritten => theme.error(),
        RowState::Done => theme.success(),
        RowState::Unwritable => theme.muted(),
        RowState::Untouched => Style::new(),
    }
}

fn device_row(app: &App, id: DeviceId, columns: &Columns, w: &Writer) -> Line<'static> {
    let is_focused = app.focused() == Some(id);
    let kind = app.kind(id);
    let mark = if is_focused { ">" } else { " " };
    let row = columns.row(
        mark,
        &app.label(id, columns.name),
        kind.map_or("", |kind| format::kind(w.lang, kind)),
        format::status(w.lang, app.status(id)),
    );
    let state = match app.records.row_state(id, &app.activity()) {
        RowState::Untouched if !app.is_writable(id) => RowState::Unwritable,
        state => state,
    };
    let is_experimental = columns.kind.is_none() && kind != Some(DeviceKind::Classic);
    let text = cell(
        format::row_state(w.lang, state, is_experimental),
        columns.state,
    );
    if is_focused && app.layer().is_none() {
        return Line::styled(cell(&(row + &text), w.columns), w.theme.focus());
    }
    Line::from(vec![
        Span::raw(row),
        Span::styled(text, state_style(state, w.theme)),
    ])
}

fn list(app: &App, area: Rect, buf: &mut Buffer) {
    let mut w = writer(app, columns_in(area, 0));
    let rows = app.rows();
    let theme = w.theme;
    let border = (border::PLAIN, theme.border());
    let Some(data) = &app.data else {
        let mut w = writer(app, columns_in(area, 1));
        w.paragraph(TextId::ListNotLoaded);
        draw_box(
            buf,
            area,
            border,
            heading(app, TextId::PaneDevices),
            "",
            theme,
        );
        draw_lines(buf, area, 1, w.finish().iter());
        return;
    };

    let columns = Columns::new(app, &rows, &w);
    let header = columns.row(
        " ",
        w.text(TextId::ColumnName),
        w.text(TextId::ColumnKind),
        w.text(TextId::ColumnStatus),
    );
    let header = header + w.text(TextId::ColumnState);
    let header = Line::styled(header, theme.heading());

    let mut focus = 0;
    let mut add = |id: DeviceId, w: &mut Writer| {
        if app.focused() == Some(id) {
            focus = w.len();
        }
        w.line(device_row(app, id, &columns, w));
    };
    for adapter in &data.adapters {
        let address = adapter.address.to_string();
        let line = format::label_value(w.lang, TextId::Adapter, &address);
        w.styled(0, &line, theme.heading());
        for device in &adapter.devices {
            add((adapter.address, device.address), &mut w);
        }
    }
    let unlisted: Vec<DeviceId> = app.unlisted().collect();
    if !unlisted.is_empty() {
        w.styled(0, w.text(TextId::ListNotInSource), theme.heading());
        for id in unlisted {
            add(id, &mut w);
        }
    }

    let body = w.finish();
    let height = rows_in(area).saturating_sub(1);
    let (offset, _) = Scroll::Follow(focus).resolve(body.len(), height);
    let index = rows.iter().position(|&id| app.focused() == Some(id));
    let position = index.map(|index| format::position(index, rows.len()));
    let title = format::devices_heading(app.config.lang, app.devices().count());
    let title = Line::styled(title, theme.heading());
    let position = position.unwrap_or_default();
    draw_box(buf, area, border, title, &position, theme);
    let visible = body.iter().skip(offset).take(height);
    draw_lines(buf, area, 0, [&header].into_iter().chain(visible));
}

// ---- 詳細 ----

/// 今の大きさで、詳細の最初の行と、下へ動かせる行数。
fn detail_scroll(app: &App, lines: usize, area: Rect) -> (usize, usize) {
    Scroll::Offset(app.detail_scroll).resolve(lines, rows_in(area))
}

pub(super) fn max_detail_scroll(app: &App, area: Rect) -> usize {
    let lines = detail(app, columns_in(area, 1));
    detail_scroll(app, lines.len(), area).1
}

/// フォーカスのあるデバイスの内容。省略しない。
pub(super) fn detail(app: &App, columns: usize) -> Vec<Line<'static>> {
    let mut w = writer(app, columns);
    let lang = w.lang;
    let Some(id) = app.focused() else {
        w.paragraph(TextId::DetailEmpty);
        return w.finish();
    };
    let name = format::device_name(lang, app.name(id));
    w.styled(0, &name, w.theme.heading());
    let device = app.device(id);
    if device.is_some_and(|d| d.name.is_none())
        && let Some(linux_name) = app.linux_name(id)
    {
        let linux_name = format::display_name(linux_name);
        fact(&mut w, TextId::LinuxName, &linux_name);
    }
    fact(&mut w, TextId::ColumnAddress, &id.1.to_string());
    adapter(app, id.0, &mut w);
    if let Some(kind) = app.kind(id) {
        fact(&mut w, TextId::ColumnKind, format::kind(lang, kind));
    }
    let status = format::status(lang, app.status(id));
    fact(&mut w, TextId::ColumnStatus, status);
    for problem in device.iter().flat_map(|d| format::problems(lang, d)) {
        w.warning(&problem);
    }
    w.heading(w.text(TextId::ResultHere));
    result::brief(app, id, &mut w);
    w.finish()
}

fn fact(w: &mut Writer, label: TextId, value: &str) {
    w.styled(0, &format::label_value(w.lang, label, value), Style::new());
}

fn adapter(app: &App, address: BdAddr, w: &mut Writer) {
    fact(w, TextId::Adapter, &address.to_string());
    if app.is_adapter_missing(address) {
        w.warning(w.text(TextId::AdapterMissing));
    }
}
