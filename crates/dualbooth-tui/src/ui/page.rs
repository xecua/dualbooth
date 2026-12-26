//! 全画面に共通の枠と部品。
//!
//! 上から、見出し、固定の行、スクロールする本文、固定の詳細、ボタン、知らせ、キー案内。

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::app::{App, Notice};
use crate::format::{self, cell, split, width, wrap};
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

pub(crate) struct Page {
    pub title: TextId,
    pub is_sandbox: bool,
    pub top: Vec<Line<'static>>,
    pub body: Vec<Line<'static>>,
    pub scroll: Scroll,
    pub bottom: Vec<Line<'static>>,
    pub buttons: Option<Line<'static>>,
    pub notice: Option<String>,
    pub keys: Vec<(&'static str, TextId)>,
    /// 本文の中のカーソル（行, 桁）。
    pub cursor: Option<(usize, usize)>,
}

/// 高さに合わせた配置。
pub(crate) struct View {
    top: usize,
    height: usize,
    offset: usize,
    pub max_scroll: usize,
}

#[cfg(test)]
impl View {
    /// 一度に見える本文の行数。
    pub fn visible(&self) -> usize {
        self.height
    }
}

impl Page {
    pub fn new(app: &App, title: TextId, body: Vec<Line<'static>>) -> Self {
        Self {
            title,
            is_sandbox: app.config.sandbox,
            top: Vec::new(),
            body,
            scroll: Scroll::Offset(app.scroll),
            bottom: Vec::new(),
            buttons: None,
            notice: app.notice.map(|n| notice_text(app.config.lang, n)),
            keys: Vec::new(),
            cursor: None,
        }
    }

    /// 本文のスクロールとボタンだけがある画面。
    pub fn with_buttons(app: &App, title: TextId, writer: Writer) -> Self {
        let lang = writer.lang;
        let theme = writer.theme;
        let mut page = Self::new(app, title, writer.finish());
        let mut spans = Vec::new();
        for (i, button) in app.buttons().into_iter().enumerate() {
            let label = text(lang, button.label());
            // 色がなくても分かるよう、フォーカスは記号でも示す。
            let (shown, style) = if i == app.focus {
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
        page.keys = vec![("↑↓", TextId::KeyScroll)];
        if app.buttons().len() > 1 {
            page.keys.push(("←→", TextId::KeyButtons));
        }
        page.keys.extend([
            ("Enter", TextId::KeyEnter),
            ("Esc", TextId::KeyBack),
            ("?", TextId::KeyGuide),
            ("q", TextId::KeyQuit),
        ]);
        page
    }

    pub fn layout(&self, height: u16) -> View {
        // 見出しと罫線、本文の下の罫線、知らせ（2 行）、キー案内。
        let fixed =
            2 + self.top.len() + 1 + self.bottom.len() + usize::from(self.buttons.is_some());
        let height = usize::from(height).saturating_sub(fixed + 2 + 1).max(1);
        let max_scroll = self.body.len().saturating_sub(height);
        let offset = match self.scroll {
            Scroll::Offset(offset) => offset.min(max_scroll),
            // 前後の行も見えるよう、できるだけ中央に置く。
            Scroll::Follow(line) => line.saturating_sub(height / 2).min(max_scroll),
        };
        View {
            top: 2 + self.top.len(),
            height,
            offset,
            max_scroll,
        }
    }

    /// 画面の全行。
    pub fn rows(&self, lang: Lang, theme: Theme, columns: u16, view: &View) -> Vec<Line<'static>> {
        let columns = usize::from(columns);
        let mut rows = vec![self.header(lang, theme, columns), rule("", columns, theme)];
        let indent = |line: &Line<'static>| {
            let mut line = line.clone();
            line.spans.insert(0, Span::raw(" "));
            line
        };
        rows.extend(self.top.iter().map(indent));
        let visible = self.body.iter().skip(view.offset).take(view.height);
        rows.extend(visible.map(indent));
        rows.resize(view.top + view.height, Line::default());

        let mut hints = Vec::new();
        if view.offset > 0 {
            hints.push(text(lang, TextId::MoreAbove));
        }
        if view.offset < view.max_scroll {
            hints.push(text(lang, TextId::MoreBelow));
        }
        rows.push(rule(&hints.join("  "), columns, theme));
        rows.extend(self.bottom.iter().map(indent));
        rows.extend(self.buttons.iter().map(indent));

        let notice = self.notice.as_deref().map(|n| wrap(n, columns - 4));
        for i in 0..2 {
            let line = notice.as_ref().and_then(|n| n.get(i));
            rows.push(line.map_or_else(Line::default, |line| {
                let mark = if i == 0 { " ! " } else { "   " };
                Line::styled(format!("{mark}{line}"), theme.warning())
            }));
        }
        rows.push(self.footer(lang, theme));
        rows
    }

    pub fn cursor_position(&self, view: &View) -> Option<(u16, u16)> {
        let (line, column) = self.cursor?;
        let row = line.checked_sub(view.offset).filter(|&r| r < view.height)?;
        Some((
            u16::try_from(column + 1).ok()?,
            u16::try_from(view.top + row).ok()?,
        ))
    }

    fn header(&self, lang: Lang, theme: Theme, columns: usize) -> Line<'static> {
        let title = format!(" dualbooth  {}", text(lang, self.title));
        let mark = if self.is_sandbox { "[SANDBOX] " } else { "" };
        Line::from(vec![
            Span::styled(cell(&title, columns - width(mark)), theme.title()),
            Span::styled(mark, theme.warning()),
        ])
    }

    fn footer(&self, lang: Lang, theme: Theme) -> Line<'static> {
        let mut spans = vec![Span::raw(" ")];
        for (i, (key, label)) in self.keys.iter().enumerate() {
            let gap = if i == 0 { "" } else { "  " };
            spans.push(Span::raw(gap));
            spans.push(Span::styled(*key, theme.heading()));
            spans.push(Span::raw(format!(" {}", text(lang, *label))));
        }
        Line::from(spans)
    }
}

fn notice_text(lang: Lang, notice: Notice) -> String {
    let count = |id, count| format::fill(lang, id, &[&format::device_count(lang, count)]);
    match notice {
        Notice::NothingSelected => text(lang, TextId::NothingSelected).to_owned(),
        Notice::CannotWrite => text(lang, TextId::CannotWrite).to_owned(),
        Notice::SelectionReduced(n) => count(TextId::SelectionReduced, n),
        Notice::NoInput => text(lang, TextId::WritingNoInput).to_owned(),
        Notice::UnwrittenNotListed(n) => count(TextId::UnwrittenNotListed, n),
        Notice::ConnectPending(n) => count(TextId::ConnectPending, n),
        Notice::QuitPending => text(lang, TextId::QuitPending).to_owned(),
    }
}

/// 罫線。右側に `hint` を入れる。
fn rule(hint: &str, columns: usize, theme: Theme) -> Line<'static> {
    if hint.is_empty() {
        return Line::styled("─".repeat(columns), theme.muted());
    }
    let hint = format!(" {hint} ");
    let left = columns.saturating_sub(width(&hint) + 2);
    Line::from(vec![
        Span::styled("─".repeat(left), theme.muted()),
        Span::styled(hint, theme.heading()),
        Span::styled("──", theme.muted()),
    ])
}
