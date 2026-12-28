//! 描画。メイン画面の上に、最前面のモーダルだけを重ねる。

mod confirm;
mod error;
mod input;
mod page;
mod panes;
mod result;

use ratatui::Frame;
use ratatui::layout::Position;
use ratatui::text::{Line, Span};

use crate::app::{App, MIN_HEIGHT, MIN_WIDTH, Modal, Notice, ScreenId};
use crate::format::{cell, width, wrap};
use crate::text::{Lang, TextId, text};
use crate::theme::Theme;

pub(crate) use page::{Page, View, Writer};
pub use panes::Areas;

/// 知らせの行数。
const NOTICE: u16 = 2;

pub fn draw(app: &App, frame: &mut Frame) {
    let screen = frame.area();
    let size = (screen.width, screen.height);
    let lang = app.config.lang;
    let buf = frame.buffer_mut();
    if app.screen() == ScreenId::TooSmall || size.0 < MIN_WIDTH || size.1 < MIN_HEIGHT {
        if screen.height > 0 {
            buf.set_line(0, 0, &Line::raw(text(lang, TextId::TooSmall)), size.0);
        }
        return;
    }
    let theme = theme(app);
    let modal = build(app, size);
    let areas = panes::arrange(size, notice_height(app), None);
    buf.set_line(0, 0, &header(app, usize::from(size.0)), size.0);
    panes::draw(app, &areas, buf);
    let mut cursor = None;
    let mut keys = panes::KEYS;
    if let Some((page, view)) = &modal {
        for area in [areas.source, areas.list, areas.detail] {
            buf.set_style(area, theme.backdrop());
        }
        page.draw(view, lang, theme, buf);
        cursor = page.cursor_position(view);
        keys = &page.keys;
    }

    let last = size.1 - 1;
    if app.screen() == ScreenId::Writing {
        // 使えるキーがないので、理由を代わりに出す。
        let reason = text(lang, TextId::WritingNoInput);
        let line = if app.notice.is_some() {
            Line::styled(format!(" ! {reason}"), theme.warning())
        } else {
            Line::raw(format!(" {reason}"))
        };
        buf.set_line(0, last, &line, size.0);
    } else {
        for (y, line) in (last - NOTICE..).zip(notice(app, usize::from(size.0))) {
            buf.set_line(0, y, &line, size.0);
        }
        buf.set_line(0, last, &page::footer(lang, theme, keys), size.0);
    }
    if let Some((x, y)) = cursor {
        frame.set_cursor_position(Position::new(x, y));
    }
}

/// 今の大きさでの、ペインとモーダルの範囲。狭すぎて出せなければ `None`。
pub fn areas(app: &App) -> Option<Areas> {
    if app.screen() == ScreenId::TooSmall {
        return None;
    }
    let modal = build(app, app.size).map(|(_, view)| view.area);
    Some(panes::arrange(app.size, notice_height(app), modal))
}

/// 今のモーダルと大きさで、下へ動かせる行数。
pub(crate) fn max_scroll(app: &App) -> usize {
    if app.screen() == ScreenId::TooSmall {
        return usize::MAX;
    }
    build(app, app.size).map_or(0, |(_, view)| view.max_scroll)
}

/// 今の大きさで、詳細を下へ動かせる行数。
pub(crate) fn max_detail_scroll(app: &App) -> usize {
    areas(app).map_or(usize::MAX, |a| panes::max_detail_scroll(app, a.detail))
}

fn theme(app: &App) -> Theme {
    Theme {
        color: app.config.color,
    }
}

fn writer(app: &App, columns: usize) -> Writer {
    Writer::new(app.config.lang, theme(app), columns)
}

/// 最前面のモーダルの中身と配置。
fn build(app: &App, size: (u16, u16)) -> Option<(Page, View)> {
    let modal = &app.layer()?.modal;
    let is_guide = matches!(modal, Modal::Guide);
    let w = writer(app, page::modal_width(size.0, is_guide).1);
    let page = match modal {
        Modal::Source => input::source(app, w),
        Modal::Location => input::location(app, w),
        Modal::Loading(source) => input::loading(app, source, w),
        Modal::Stale(data) => input::stale(app, data, w),
        Modal::Guide => input::guide(app, w),
        Modal::Confirm(id) => confirm::page(app, *id, w),
        Modal::Writing(id) => result::writing(app, *id, w),
        Modal::Result(id) => result::page(app, *id, w),
        Modal::Error(error) => error::page(app, error, w),
    };
    let view = page.layout(size);
    Some((page, view))
}

fn header(app: &App, columns: usize) -> Line<'static> {
    let theme = theme(app);
    let mark = if app.config.sandbox { "[SANDBOX] " } else { "" };
    Line::from(vec![
        Span::styled(cell(" dualbooth", columns - width(mark)), theme.title()),
        Span::styled(mark, theme.warning()),
    ])
}

fn notice_text(lang: Lang, notice: Notice) -> &'static str {
    text(
        lang,
        match notice {
            Notice::CannotWrite => TextId::CannotWriteDetail,
            Notice::NoInput => TextId::WritingNoInput,
            Notice::ArrowToInput => TextId::ArrowToInput,
            Notice::QuitPending => TextId::QuitPending,
        },
    )
}

/// 知らせがあるときだけ、ペインを縮めて場所を空ける。書き込み中の知らせは、キー案内の行に出す。
fn notice_height(app: &App) -> u16 {
    if app.notice.is_some() && app.screen() != ScreenId::Writing {
        NOTICE
    } else {
        0
    }
}

fn notice(app: &App, columns: usize) -> Vec<Line<'static>> {
    let Some(notice) = app.notice else {
        return vec![];
    };
    wrap(notice_text(app.config.lang, notice), columns - 4)
        .into_iter()
        .take(usize::from(NOTICE))
        .enumerate()
        .map(|(i, line)| {
            let mark = if i == 0 { " ! " } else { "   " };
            Line::styled(format!("{mark}{line}"), theme(app).warning())
        })
        .collect()
}

#[cfg(test)]
mod tests;
