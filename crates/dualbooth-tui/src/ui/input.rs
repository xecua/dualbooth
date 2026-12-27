//! 接続情報の入手方法を決める画面: 方法、取得手順、場所、読み込み中、鮮度の警告。

use dualbooth_core::StaleReason;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::page::{Page, Scroll, Writer};
use crate::app::{App, Method};
use crate::format::{self, split, width};
use crate::text::{GuideItem, SHUTDOWN, TextId, guide as guide_items};

pub(super) fn source(app: &App, mut w: Writer) -> Page {
    w.paragraph(TextId::SourceLead);
    let mut focus = 0;
    for (i, method) in Method::ALL.into_iter().enumerate() {
        let (label, hint) = match method {
            Method::Drive => (TextId::MethodDrive, TextId::MethodDriveHint),
            Method::Hive => (TextId::MethodHive, TextId::MethodHiveHint),
            Method::Reg => (TextId::MethodReg, TextId::MethodRegHint),
        };
        w.blank();
        if i == app.method {
            focus = w.len();
        }
        w.row(i == app.method, w.text(label), w.theme.heading());
        w.styled(4, w.text(hint), Style::new());
    }
    w.blank();
    w.paragraph(TextId::SourceGuideHint);
    let mut page = Page::new(app, TextId::TitleSource, w.finish());
    page.scroll = Scroll::Follow(focus);
    page.keys = vec![
        ("↑↓", TextId::KeyMove),
        ("Enter", TextId::KeyEnter),
        ("?", TextId::KeyGuide),
        ("q", TextId::KeyQuit),
    ];
    page
}

pub(super) fn guide(app: &App, mut w: Writer) -> Page {
    let method = app.method();
    let title = match method {
        Method::Drive => TextId::MethodDrive,
        Method::Hive => TextId::MethodHive,
        Method::Reg => TextId::MethodReg,
    };
    w.heading(w.text(title));
    let mut step = 0;
    for item in guide_items(method) {
        match *item {
            GuideItem::Paragraph(id) => {
                w.blank();
                w.paragraph(id);
            }
            GuideItem::Step(id) => {
                step += 1;
                w.blank();
                w.hanging(&format!("{step}. "), w.text(id), Style::new());
            }
            GuideItem::Command(command) => w.command(command),
            GuideItem::Path(path) => {
                w.command(&path.replace("{}", w.text(TextId::GuideUserName)));
            }
        }
    }
    let mut page = Page::new(app, TextId::TitleGuide, w.finish());
    page.scroll = Scroll::Offset(app.guide.unwrap_or(0));
    page.keys = vec![
        ("↑↓", TextId::KeyScroll),
        ("Esc", TextId::KeyBack),
        ("q", TextId::KeyQuit),
    ];
    page
}

pub(super) fn location(app: &App, mut w: Writer) -> Page {
    let state = app.location();
    let drives = app.drives();
    if let Some(source) = &state.pending {
        let count = format::device_count(w.lang, app.selected().len());
        w.warning(&format::fill(w.lang, TextId::SwitchSource, &[&count]));
        w.blank();
        w.paragraph(TextId::LoadingFrom);
        w.command(&source.path().to_string_lossy());
        return Page::with_buttons(app, TextId::TitleLocation, w);
    }

    w.paragraph(match app.method() {
        Method::Drive if drives.is_empty() && app.is_finding_drives => {
            TextId::LocationDriveSearching
        }
        Method::Drive if drives.is_empty() => TextId::LocationDriveNone,
        Method::Drive => TextId::LocationDrive,
        Method::Hive => TextId::LocationHive,
        Method::Reg => TextId::LocationReg,
    });
    w.blank();
    let mut focus = w.len();
    for (i, drive) in drives.iter().enumerate() {
        // 長いマウント先も省略しない。
        for part in split(&drive.to_string_lossy(), w.columns - 2) {
            if i == state.focus {
                focus = w.len();
            }
            w.row(i == state.focus, &part, Style::new());
        }
    }
    let is_focused = app.is_input_focused();
    w.row(is_focused, w.text(TextId::LocationInput), Style::new());

    // 入力欄。長ければ折り返し、いつも全体を見せる。
    let columns = w.columns - 6;
    let start = w.len();
    for part in split(&state.input, columns) {
        let part = format::cell(&part, columns);
        w.line(Line::from(vec![
            Span::raw("  [ "),
            Span::styled(part, w.theme.command()),
            Span::raw(" ]"),
        ]));
    }
    let mut cursor = None;
    if is_focused {
        let before: String = state.input.chars().take(state.cursor).collect();
        let parts = split(&before, columns);
        let last = parts.last().map_or(0, |p| width(p));
        // 行の右端まで入力したら、閉じの括弧の手前に置く。
        cursor = Some((start + parts.len() - 1, 4 + last));
        focus = start + parts.len() - 1;
    }
    if state.is_empty_error {
        w.warning_at(2, w.text(TextId::LocationEmpty));
    }

    let mut page = Page::new(app, TextId::TitleLocation, w.finish());
    page.cursor = cursor;
    page.scroll = Scroll::Follow(focus);
    page.keys = vec![
        ("↑↓", TextId::KeyMove),
        ("Enter", TextId::KeyEnter),
        ("Esc", TextId::KeyBack),
        ("?", TextId::KeyGuide),
    ];
    page.keys.push(if is_focused {
        ("Ctrl+C", TextId::KeyQuit)
    } else {
        ("q", TextId::KeyQuit)
    });
    page
}

pub(super) fn loading(app: &App, mut w: Writer) -> Page {
    let dots = ".".repeat(app.ticks / 3 % 4);
    w.styled(
        0,
        &format!("{}{dots}", w.text(TextId::TitleLoading)),
        w.theme.heading(),
    );
    if let Some(source) = &app.loading {
        w.blank();
        w.paragraph(TextId::LoadingFrom);
        w.command(&source.path().to_string_lossy());
    }
    let mut page = Page::new(app, TextId::TitleLoading, w.finish());
    page.keys = vec![
        ("Esc", TextId::KeyBack),
        ("?", TextId::KeyGuide),
        ("q", TextId::KeyQuit),
    ];
    page
}

pub(super) fn stale(app: &App, mut w: Writer) -> Page {
    w.paragraph(TextId::StaleLead);
    w.blank();
    for reason in app.data.iter().flat_map(|d| &d.stale) {
        w.warning(w.text(match reason {
            StaleReason::LogsMissing => TextId::StaleLogsMissing,
            StaleReason::LogsIncomplete => TextId::StaleLogsIncomplete,
            StaleReason::LogFormatUnsupported => TextId::StaleLogFormat,
            StaleReason::Hibernated => TextId::StaleHibernated,
            StaleReason::HibernationUnknown => TextId::StaleHibernationUnknown,
        }));
    }
    w.blank();
    w.paragraph(TextId::FullShutdown);
    w.command(SHUTDOWN);
    w.blank();
    w.paragraph(TextId::StaleChoice);
    Page::with_buttons(app, TextId::TitleStale, w)
}
