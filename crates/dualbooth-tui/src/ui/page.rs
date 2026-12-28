//! 枠と、モーダルに共通の部品。
//!
//! モーダルは、上から、題、スクロールする本文、ボタン。知らせとキー案内は画面の下端に出す。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Widget};

use crate::app::App;
use crate::format::{cell, split, truncate, width, wrap};
use crate::text::{Lang, TextId, text};
use crate::theme::Theme;

/// 本文の行を組み立てる。長い文は折り返し、情報を省略しない。
pub(crate) struct Writer {
    pub lang: Lang,
    pub theme: Theme,
    pub columns: usize,
    lines: Vec<Line<'static>>,
}

impl Writer {
    pub fn new(lang: Lang, theme: Theme, columns: usize) -> Self {
        Self {
            lang,
            theme,
            columns,
            lines: Vec::new(),
        }
    }

    /// 同じ設定で、別の部分を組み立てる。
    pub fn fresh(&self) -> Self {
        Self::new(self.lang, self.theme, self.columns)
    }

    pub fn text(&self, id: TextId) -> &'static str {
        text(self.lang, id)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn finish(self) -> Vec<Line<'static>> {
        self.lines
    }

    pub fn line(&mut self, line: Line<'static>) {
        self.lines.push(line);
    }

    pub fn blank(&mut self) {
        if !self.lines.is_empty() {
            self.lines.push(Line::default());
        }
    }

    /// `indent` 桁下げて折り返す。
    pub fn styled(&mut self, indent: usize, s: &str, style: Style) {
        self.hanging(&" ".repeat(indent), s, style);
    }

    /// 1 行目の頭に `prefix` を付け、続きの行を同じ桁にそろえる。
    pub fn hanging(&mut self, prefix: &str, s: &str, style: Style) {
        let indent = width(prefix);
        for (i, part) in wrap(s, self.columns.saturating_sub(indent))
            .into_iter()
            .enumerate()
        {
            let head = if i == 0 {
                prefix.to_owned()
            } else {
                " ".repeat(indent)
            };
            self.lines
                .push(Line::from(vec![Span::raw(head), Span::styled(part, style)]));
        }
    }

    pub fn paragraph(&mut self, id: TextId) {
        self.styled(0, self.text(id), Style::new());
    }

    /// ほかで組み立てた部分を、前に 1 行空けて足す。
    pub fn section(&mut self, part: Self) {
        if part.len() > 0 {
            self.blank();
            self.lines.extend(part.lines);
        }
    }

    /// 見出し。前に 1 行空ける。
    pub fn heading(&mut self, s: &str) {
        self.blank();
        self.styled(0, s, self.theme.heading());
    }

    /// 色がなくても分かるよう、頭に `!` を付ける。
    pub fn warning(&mut self, s: &str) {
        self.warning_at(0, s);
    }

    pub fn warning_at(&mut self, indent: usize, s: &str) {
        let prefix = format!("{}! ", " ".repeat(indent));
        self.hanging(&prefix, s, self.theme.warning());
    }

    pub fn note(&mut self, id: TextId) {
        self.hanging("- ", self.text(id), Style::new());
    }

    /// 入力するコマンドや場所。空白の位置で折り返さず、省略もしない。
    pub fn command(&mut self, command: &str) {
        for part in split(command, self.columns) {
            self.lines.push(Line::styled(part, self.theme.command()));
        }
    }

    /// フォーカスで反転する行。`>` を頭に付け、行の幅いっぱいに反転する。
    pub fn row(&mut self, is_focused: bool, s: &str, style: Style) {
        let mark = if is_focused { '>' } else { ' ' };
        let row = cell(&format!("{mark} {s}"), self.columns);
        let style = if is_focused {
            self.theme.focus()
        } else {
            style
        };
        self.lines.push(Line::styled(row, style));
    }
}

pub(crate) enum Scroll {
    /// 先頭から動かした行数。
    Offset(usize),
    /// この行が見えるようにする。
    Follow(usize),
}

impl Scroll {
    /// `height` 行に `count` 行を出すときの、最初の行と、動かせる最大の行数。
    pub fn resolve(&self, count: usize, height: usize) -> (usize, usize) {
        let max = count.saturating_sub(height);
        let offset = match *self {
            Self::Offset(offset) => offset,
            // 前後の行も見えるよう、できるだけ中央に置く。
            Self::Follow(line) => line.saturating_sub(height / 2),
        };
        (offset.min(max), max)
    }
}

/// 前後に続きがあることの案内。
pub(super) fn more(lang: Lang, offset: usize, max: usize) -> String {
    let mut hints = Vec::new();
    if offset > 0 {
        hints.push(text(lang, TextId::MoreAbove));
    }
    if offset < max {
        hints.push(text(lang, TextId::MoreBelow));
    }
    hints.join("  ")
}

/// 枠の横線。右側に `hint` を入れる。`ends` は両端の文字。
fn rule(buf: &mut Buffer, row: Rect, ends: [&str; 2], line: &str, hint: &str, theme: Theme) {
    let columns = usize::from(row.width);
    let style = buf[(row.x, row.y)].style();
    let whole = format!(
        "{}{}{}",
        ends[0],
        line.repeat(columns.saturating_sub(2)),
        ends[1]
    );
    buf.set_string(row.x, row.y, whole, style);
    if !hint.is_empty() {
        let hint = format!(" {} ", truncate(hint, columns.saturating_sub(6)));
        let left = columns.saturating_sub(width(&hint) + 2);
        let x = row.x + u16::try_from(left).unwrap_or(0);
        buf.set_string(x, row.y, hint, theme.heading());
    }
}

/// 枠を描く。`title` は上の枠に、`hint` は下の枠の右側に入れる。
pub(super) fn draw_box(
    buf: &mut Buffer,
    area: Rect,
    (set, style): (border::Set<'_>, Style),
    title: Line<'_>,
    hint: &str,
    theme: Theme,
) {
    Clear.render(area, buf);
    let sides = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(2),
        ..area
    };
    for y in sides.top()..sides.bottom() {
        buf.set_string(area.x, y, set.vertical_left, style);
        buf.set_string(area.right() - 1, y, set.vertical_right, style);
    }
    let row = |y| Rect {
        y,
        height: 1,
        ..area
    };
    let (top, bottom) = (row(area.y), row(area.bottom() - 1));
    buf.set_style(top, style);
    buf.set_style(bottom, style);
    let ends = [set.top_left, set.top_right];
    rule(buf, top, ends, set.horizontal_top, "", theme);
    let ends = [set.bottom_left, set.bottom_right];
    rule(buf, bottom, ends, set.horizontal_bottom, hint, theme);

    let mut title = title;
    title.spans.insert(0, Span::raw(" "));
    title.push_span(Span::raw(" "));
    buf.set_line(area.x + 2, area.y, &title, area.width.saturating_sub(4));
}

/// 枠の中の行。`left` は、枠と本文の間の桁数。
pub(super) fn draw_lines<'a>(
    buf: &mut Buffer,
    area: Rect,
    left: u16,
    lines: impl Iterator<Item = &'a Line<'static>>,
) {
    let columns = area.width.saturating_sub(2 + left);
    for (y, line) in (area.y + 1..area.bottom().saturating_sub(1)).zip(lines) {
        buf.set_line(area.x + 1 + left, y, line, columns);
    }
}

/// モーダルの中身。
pub(crate) struct Page {
    pub title: TextId,
    pub body: Vec<Line<'static>>,
    pub scroll: Scroll,
    pub buttons: Option<Line<'static>>,
    pub keys: Vec<(&'static str, TextId)>,
    /// 本文の中のカーソル（行, 桁）。
    pub cursor: Option<(usize, usize)>,
}

/// 端末の大きさに合わせた、モーダルの配置。
pub(crate) struct View {
    pub area: Rect,
    /// 一度に見える本文の行数。
    pub height: usize,
    offset: usize,
    pub max_scroll: usize,
}

/// 左右の枠と、その内側の余白。
const SIDES: u16 = 4;
/// 取得手順の最も長いコマンドが 1 行に入る幅。80 桁の端末でだけ、右の余白をなくす。
const GUIDE_WIDTH: u16 = 78;

/// モーダルの幅と、本文の幅。
pub(super) fn modal_width(columns: u16, is_guide: bool) -> (u16, usize) {
    let modal = columns.saturating_sub(6).min(100);
    if is_guide && modal <= GUIDE_WIDTH {
        let modal = GUIDE_WIDTH.min(columns);
        return (modal, usize::from(modal.saturating_sub(SIDES - 1)));
    }
    (modal, usize::from(modal.saturating_sub(SIDES)))
}

impl Page {
    pub fn new(app: &App, title: TextId, body: Vec<Line<'static>>) -> Self {
        Self {
            title,
            body,
            scroll: Scroll::Offset(app.layer().map_or(0, |l| l.scroll)),
            buttons: None,
            keys: Vec::new(),
            cursor: None,
        }
    }

    /// 本文のスクロールとボタンだけのモーダル。
    pub fn with_buttons(app: &App, title: TextId, writer: Writer) -> Self {
        let lang = writer.lang;
        let theme = writer.theme;
        let mut page = Self::new(app, title, writer.finish());
        let buttons = app.buttons();
        let focus = app.layer().map_or(0, |l| l.focus);
        let mut spans = Vec::new();
        for (i, &button) in buttons.iter().enumerate() {
            let label = text(lang, button.label());
            // 色がなくても分かるよう、フォーカスは記号でも示す。
            let (shown, style) = if i == focus {
                (format!(">[ {label} ]<"), theme.focus())
            } else {
                (
                    format!(" [ {label} ] "),
                    theme.button(app.button_role(button)),
                )
            };
            spans.extend([Span::styled(shown, style), Span::raw(" ")]);
        }
        page.buttons = Some(Line::from(spans));
        page.keys = vec![("↑↓/jk PgUp/PgDn", TextId::KeyScroll)];
        if buttons.len() > 1 {
            page.keys.push(("←→/hl", TextId::KeyButtons));
        }
        page.keys.extend([
            ("Enter", TextId::KeyEnter),
            ("Esc", TextId::KeyBack),
            ("?", TextId::KeyGuide),
            ("q", TextId::KeyQuit),
        ]);
        page
    }

    /// 高さは内容に合わせる。下端の位置を固定し、ボタンが動かないようにする。
    pub fn layout(&self, (columns, rows): (u16, u16)) -> View {
        // 上下の枠と、ボタンとその上の線。
        let fixed = if self.buttons.is_some() { 4 } else { 2 };
        let limit = usize::from(rows.saturating_sub(5));
        let height = self.body.len().min(limit.saturating_sub(fixed)).max(1);
        let total = height + fixed;
        let top = (2 + (limit + 19) / 2).saturating_sub(total).max(2);
        let (width, _) = modal_width(columns, self.title == TextId::TitleGuide);
        let (offset, max_scroll) = self.scroll.resolve(self.body.len(), height);
        let short = |n: usize| u16::try_from(n).unwrap_or(rows);
        View {
            area: Rect {
                x: columns.saturating_sub(width) / 2,
                y: short(top),
                width,
                height: short(total),
            },
            height,
            offset,
            max_scroll,
        }
    }

    pub fn draw(&self, view: &View, lang: Lang, theme: Theme, buf: &mut Buffer) {
        let area = view.area;
        // 左の枠が全角文字の右半分に重なると崩れるので、その文字を消しておく。
        for y in area.top()..area.bottom() {
            if area.x > 0 && width(buf[(area.x - 1, y)].symbol()) > 1 {
                buf[(area.x - 1, y)].set_symbol(" ");
            }
        }
        let hint = more(lang, view.offset, view.max_scroll);
        let title = Line::styled(text(lang, self.title), theme.title());
        let bottom = if self.buttons.is_some() { "" } else { &hint };
        let style = theme.modal_border();
        draw_box(buf, area, (border::THICK, style), title, bottom, theme);
        let body = self.body.iter().skip(view.offset).take(view.height);
        draw_lines(buf, area, 1, body);
        if let Some(buttons) = &self.buttons {
            let y = area.bottom() - 3;
            let row = Rect {
                y,
                height: 1,
                ..area
            };
            buf.set_style(row, style);
            rule(buf, row, ["┠", "┨"], "─", &hint, theme);
            buf.set_line(area.x + 2, y + 1, buttons, area.width - 3);
        }
    }

    pub fn cursor_position(&self, view: &View) -> Option<(u16, u16)> {
        let (line, column) = self.cursor?;
        let row = line.checked_sub(view.offset).filter(|&r| r < view.height)?;
        Some((
            view.area.x + 2 + u16::try_from(column).ok()?,
            view.area.y + 1 + u16::try_from(row).ok()?,
        ))
    }
}

/// 使えるキーの案内。
pub(super) fn footer(lang: Lang, theme: Theme, keys: &[(&str, TextId)]) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (i, (key, label)) in keys.iter().enumerate() {
        let gap = if i == 0 { "" } else { "  " };
        spans.push(Span::raw(gap));
        spans.push(Span::styled((*key).to_owned(), theme.heading()));
        spans.push(Span::raw(format!(" {}", text(lang, *label))));
    }
    Line::from(spans)
}
