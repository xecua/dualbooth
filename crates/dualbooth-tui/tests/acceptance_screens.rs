//! 描画（QA 所有）。期待値は brief.md の AC-14、P-5、P-9、P-13、P-14 と、
//! 設計書（20261227-lazy-modal-ui）の §5.7、§6 による。
//! 実際の端末での見え方は、test-plan.md の手動確認で確かめる。

mod acceptance_connect_support;
mod acceptance_support;

use acceptance_connect_support::*;
use acceptance_support::*;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

/// 方法ごとの、省略せずに表示すべきコマンド。
const COMMANDS: [&[&str]; 3] = [
    &["shutdown /s /t 0"],
    &[r#"reg save HKLM\SYSTEM "%USERPROFILE%\SYSTEM.hiv" /y"#],
    &[
        "psexec -s -i cmd",
        r"cd /d C:\Windows\Temp",
        r"reg export HKLM\SYSTEM\CurrentControlSet\Services\BTHPORT\Parameters bt.reg",
    ],
];

fn open_guide(app: &mut App, method: usize) {
    for _ in 0..method {
        press(app, KeyCode::Down);
    }
    press(app, KeyCode::Char('?'));
    assert!(matches!(app.screen(), ScreenId::Guide));
}

/// 最後までスクロールして、出てきた行を集める。
fn scrolled_lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut seen = Vec::new();
    for _ in 0..100 {
        for line in lines(app, width, height) {
            if !seen.contains(&line) {
                seen.push(line);
            }
        }
        press(app, KeyCode::Down);
    }
    seen
}

// T-501
#[test]
fn guide_shows_every_command_on_a_line_of_its_own() {
    for lang in LANGS {
        for (width, height) in SIZES {
            for (method, commands) in COMMANDS.iter().enumerate() {
                let mut app = app(lang);
                open_guide(&mut app, method);
                let lines = scrolled_lines(&mut app, width, height);
                for command in *commands {
                    assert!(
                        lines
                            .iter()
                            .any(|line| line.trim_matches(['┃', ' ']) == *command),
                        "{width} 桁で「{command}」が 1 行に出ていない:\n{}",
                        lines.join("\n")
                    );
                }
            }
        }
    }
}

// T-502
#[test]
fn guide_returns_to_the_choice_of_method() {
    let mut app = app(Lang::Ja);
    open_guide(&mut app, 2);
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen(), ScreenId::Source));
    // 選んでいた方法が残っている
    press(&mut app, KeyCode::Enter);
    app.update(Event::Paste("/tmp/bt.reg".to_owned()));
    let effects = press(&mut app, KeyCode::Enter);
    assert!(matches!(load_effect(&effects), Some(Source::RegFile(_))));
}

// T-503
#[test]
fn guide_tells_where_the_files_are_and_what_they_contain() {
    for lang in LANGS {
        for (method, file) in [(1, "SYSTEM.hiv"), (2, "Windows/Temp/bt.reg")] {
            let mut app = app(lang);
            open_guide(&mut app, method);
            let all = joined(&scrolled_lines(&mut app, 120, 40));
            assert!(all.contains(file), "Linux から指定するファイルを示す");
        }
    }
}

// T-915
#[test]
fn le_is_marked_as_experimental() {
    let d = typical();
    for (lang, word) in [(Lang::Ja, "実験的"), (Lang::En, "experimental")] {
        for id in [TextId::KindLe, TextId::KindDual] {
            assert!(text(lang, id).to_lowercase().contains(word));
        }
        let classic = text(lang, TextId::KindClassic);
        assert!(!classic.to_lowercase().contains(word));

        let mut app = app(lang);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        // 80 桁では種別の列がないので、処理前の「状態」に出す
        assert_row(&mut app, lang, &d.le, Row::Experimental);
        assert_row(&mut app, lang, &d.classic[0], Row::Empty);
        focus_device(&mut app, &d.le);
        let row = focused_row(&mut app, 120, 40);
        assert!(row.contains(text(lang, TextId::KindLe)), "{row}");
        let kind = text(lang, TextId::KindLe);
        assert!(contains_text(&detail(&mut app, 80), kind));
        to_confirm(&mut app, &d.le);
        assert_shows(&mut app, lang, TextId::KindLe);

        // 処理した後も、詳細で分かる
        to_main(&mut app);
        write_and_connect(&mut app, lang, &d.le);
        to_main(&mut app);
        assert_row(&mut app, lang, &d.le, Row::Connecting);
        assert!(contains_text(&detail(&mut app, 80), kind));
    }
}

const COLORS: [ColorMode; 2] = [ColorMode::Ansi16, ColorMode::None];

// T-1303, T-1403（鍵がないことは render が毎回確かめる）
#[test]
fn every_screen_is_drawn_in_every_combination() {
    for lang in LANGS {
        for color in COLORS {
            for (name, mut app) in states(lang, color) {
                for (width, height) in SIZES {
                    let lines = screen_lines(&mut app, width, height);
                    assert!(
                        lines[0].contains("[SANDBOX]") && lines[0].contains("dualbooth"),
                        "{name}: 見出しに [SANDBOX] がない"
                    );
                    let keys = joined(&footer(&mut app, width, height));
                    if matches!(app.screen(), ScreenId::Writing) {
                        let reason = text(lang, TextId::WritingNoInput);
                        assert!(contains_text(&keys, reason), "{name}: {keys}");
                    } else {
                        assert!(
                            keys.contains("Enter") || keys.contains("Esc"),
                            "{name}（{width} 桁）: 使えるキーが出ていない"
                        );
                    }
                }
            }
        }
    }
}

const PANE: [&str; 6] = ["┌", "┐", "└", "┘", "│", "│"];
const MODAL: [&str; 6] = ["┏", "┓", "┗", "┛", "┃", "┃"];

/// `area` の四隅と左右の縦線が、途切れずに引かれていること。`cover` に隠れた分は調べない。
#[track_caller]
fn assert_frame(buffer: &Buffer, area: Rect, cover: Option<Rect>, marks: [&str; 6], label: &str) {
    let (left, right) = (area.left(), area.right() - 1);
    let (top, bottom) = (area.top(), area.bottom() - 1);
    let mut expected = vec![
        (left, top, marks[0]),
        (right, top, marks[1]),
        (left, bottom, marks[2]),
        (right, bottom, marks[3]),
    ];
    for y in top + 1..bottom {
        expected.push((left, y, marks[4]));
        expected.push((right, y, marks[5]));
    }
    for (x, y, mark) in expected {
        if cover.is_some_and(|cover| cover.contains((x, y).into())) {
            continue;
        }
        let symbol = buffer[(x, y)].symbol();
        // 本文とボタンの間の線は、縦線とつながる
        let is_joint = mark == "┃" && matches!(symbol, "┠" | "┨");
        assert!(
            symbol == mark || is_joint,
            "{label}: ({x}, {y}) が「{mark}」でなく「{symbol}」:\n{}",
            buffer_lines(buffer).join("\n")
        );
    }
}

// N-1401: §6.2 の配置と、枠の桁
#[test]
fn frames_are_placed_and_closed_in_every_combination() {
    for lang in LANGS {
        for (name, mut app) in states(lang, ColorMode::Ansi16) {
            for (width, height) in SIZES {
                let label = format!("{name}（{width}×{height}）");
                let buffer = render(&mut app, width, height);
                let areas = areas(&app).expect("範囲がない");
                assert_eq!(areas.source.x, 0, "{label}");
                assert_eq!(areas.source.width, 48.max(width * 3 / 5), "{label}");
                assert_eq!(areas.source.height, 3, "{label}");
                assert_eq!(areas.list.width, areas.source.width, "{label}");
                assert_eq!(areas.list.y, areas.source.bottom(), "{label}");
                assert_eq!(areas.detail.x, areas.source.right(), "{label}");
                assert_eq!(areas.detail.right(), width, "{label}");
                assert_eq!(areas.detail.bottom(), areas.list.bottom(), "{label}");
                for pane in [areas.source, areas.list, areas.detail] {
                    assert_frame(&buffer, pane, areas.modal, PANE, &label);
                }
                let Some(modal) = areas.modal else {
                    continue;
                };
                let expected = if matches!(app.screen(), ScreenId::Guide) && width == 80 {
                    78
                } else {
                    (width - 6).min(100)
                };
                assert_eq!(modal.width, expected, "{label}");
                assert!(modal.height <= height - 5, "{label}");
                assert_frame(&buffer, modal, None, MODAL, &label);
            }
        }
    }
}

// N-1402: 枠の 1 桁が、全角文字の右半分と重ならない
#[test]
fn wide_characters_never_share_a_column_with_a_frame() {
    for lang in LANGS {
        for (name, mut app) in states(lang, ColorMode::Ansi16) {
            // 幅を変えて、全角文字のさまざまな位置で切らせる
            for width in [80, 81, 82, 83, 120, 121] {
                let buffer = render(&mut app, width, 24);
                for y in 0..24 {
                    for x in 0..width {
                        if buffer[(x, y)].symbol().width() < 2 {
                            continue;
                        }
                        let is_free =
                            x + 1 < width && buffer[(x + 1, y)].symbol().trim().is_empty();
                        assert!(
                            is_free,
                            "{name}（{width} 桁）: ({x}, {y}) の全角文字の右半分が欠けた:\n{}",
                            buffer_lines(&buffer).join("\n")
                        );
                    }
                }
            }
        }
    }
}

// T-1404
#[test]
fn no_color_mode_uses_no_color() {
    for lang in LANGS {
        for (name, mut app) in states(lang, ColorMode::None) {
            let buffer = render(&mut app, 80, 24);
            for cell in &buffer.content {
                assert!(
                    cell.fg == Color::Reset && cell.bg == Color::Reset,
                    "{name}: NO_COLOR で色が付いている"
                );
            }
        }
    }
}

// T-1405
#[test]
fn colors_are_limited_to_the_16_ansi_colors() {
    for (name, mut app) in states(Lang::Ja, ColorMode::Ansi16) {
        let buffer = render(&mut app, 80, 24);
        for cell in &buffer.content {
            for color in [cell.fg, cell.bg] {
                assert!(
                    !matches!(color, Color::Rgb(..) | Color::Indexed(16..)),
                    "{name}: 端末の配色に従わない色 {color:?}"
                );
            }
        }
    }
}

fn is_reversed(buffer: &Buffer, x: u16, y: u16) -> bool {
    buffer[(x, y)].modifier.contains(Modifier::REVERSED)
}

// T-1406
#[test]
fn focused_row_is_visible_without_color() {
    let mut app = app_with(Lang::Ja, ColorMode::None, vec![Elevator::Sandbox]);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    let device_count = 3;
    for _ in 0..device_count {
        // `>` の付く行が 1 つだけなのは focused_row が確かめる
        focused_row(&mut app, 80, 24);
        let buffer = render(&mut app, 80, 24);
        let list = areas(&app).unwrap().list;
        let focused: Vec<u16> = (list.top()..list.bottom())
            .filter(|&y| buffer[(list.left() + 1, y)].symbol() == ">")
            .collect();
        for y in 0..24 {
            let has_reversed = (0..80).any(|x| is_reversed(&buffer, x, y));
            assert_eq!(has_reversed, focused == [y], "{y} 行目の反転");
        }
        press(&mut app, KeyCode::Down);
    }
}

// N-1404: 反転は、最前面の 1 か所だけ（§6.2）。背後の `>` は残る
#[test]
fn only_the_front_modal_has_a_reversed_focus() {
    for color in COLORS {
        for (name, mut app) in states(Lang::Ja, color) {
            for (width, height) in SIZES {
                let buffer = render(&mut app, width, height);
                let areas = areas(&app).unwrap();
                let Some(modal) = areas.modal else {
                    continue;
                };
                let mut rows = Vec::new();
                for y in 0..height {
                    let columns = (0..width).filter(|&x| is_reversed(&buffer, x, y));
                    for x in columns {
                        assert!(modal.contains((x, y).into()), "{name}: 背後が反転している");
                        if !rows.contains(&y) {
                            rows.push(y);
                        }
                    }
                }
                // 折り返した入力欄は、続いた行でよい
                assert!(
                    rows.windows(2).all(|pair| pair[0] + 1 == pair[1]),
                    "{name}: 反転が {rows:?} 行目にある"
                );
            }
        }
    }
}

// T-1407
#[test]
fn columns_stay_aligned_with_long_and_wide_names() {
    for lang in LANGS {
        for (width, height) in SIZES {
            let mut app = app(lang);
            to_devices(&mut app, &FakeRegistry::long_names(), Some(bluez(&[])));
            let status = text(lang, TextId::StatusNotPaired);
            let kinds = [TextId::KindClassic, TextId::KindLe, TextId::KindDual];
            let (mut status_columns, mut kind_columns) = (Vec::new(), Vec::new());
            for line in pane(&mut app, Pane::List, width, height) {
                let Some(at) = line.rfind(status) else {
                    continue;
                };
                status_columns.push(line[..at].width());
                if width == 120 {
                    let at = kinds
                        .into_iter()
                        .filter_map(|id| line.find(text(lang, id)))
                        .min()
                        .unwrap_or_else(|| panic!("種別が欠けた: {line}"));
                    kind_columns.push(line[..at].width());
                }
            }
            assert_eq!(status_columns.len(), 5, "{width} 桁で行が欠けた");
            for columns in [status_columns, kind_columns] {
                assert!(
                    columns.windows(2).all(|pair| pair[0] == pair[1]),
                    "{width} 桁で列がずれた: {columns:?}"
                );
            }
        }
    }
}

// T-1408、N-303（T-1742、T-1746、T-1802、T-1804 の代わり）
#[test]
fn every_device_of_a_long_list_can_be_reached_and_read_in_full() {
    let registry = FakeRegistry::many();
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &registry, Some(bluez(&[])));
        press(&mut app, KeyCode::End);
        let last = app.focused();
        press(&mut app, KeyCode::Home);
        let mut seen = Vec::new();
        loop {
            let (adapter, device) = app.focused().expect("フォーカスがない");
            assert!(!seen.contains(&(adapter, device)), "同じ行に戻った");
            seen.push((adapter, device));
            // フォーカスのある行は、いつも画面の中にある
            let row = focused_row(&mut app, 80, 24);
            let (_, name) = registry
                .names
                .iter()
                .find(|(address, _)| colon(address) == device.to_string())
                .unwrap();
            assert!(row.contains(name.as_str()), "{name} の行でない: {row}");
            let list = pane(&mut app, Pane::List, 80, 24);
            let position = format!("{} / 50", seen.len());
            assert!(list.last().unwrap().contains(&position), "{position}");
            let detail = joined(&pane(&mut app, Pane::Detail, 80, 24));
            for part in [name.clone(), device.to_string(), adapter.to_string()] {
                assert!(detail.contains(&joined(&[&part])), "{part}: {detail}");
            }
            let before = app.focused();
            press(&mut app, KeyCode::Down);
            if app.focused() == before {
                break;
            }
        }
        assert_eq!(seen.len(), 50);
        assert_eq!(app.focused(), last, "End で最後の行に移らない");
    }
}

// N-304（T-1747 を含む）: 名前で見分けられないときは、アドレスの一部を添える（§6.2）
#[test]
fn devices_with_the_same_name_are_told_apart() {
    const FIRST: &str = "0A:1B:2C:00:00:02";
    const SECOND: &str = "0A:1B:2C:00:00:03";
    /// `FIRST` と末尾の 2 組が同じ。
    const SAME_TAIL: &str = "C0:FF:EE:00:00:02";
    let mut registry = FakeRegistry::typical();
    let mut le = registry.adapters[0].le.remove(0);
    let name = "Mouse".to_owned();
    registry.names = vec![
        ("0a1b2c000002", name.clone()),
        ("0a1b2c000003", name.clone()),
    ];
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &registry, Some(bluez(&[])));
        for (device, tail) in [(FIRST, "(00:02)"), (SECOND, "(00:03)")] {
            focus_device(&mut app, device);
            for (width, height) in SIZES {
                let row = focused_row(&mut app, width, height);
                assert!(row.contains(&format!("Mouse {tail}")), "{row}");
            }
        }
        // 確認の文の中の名前も同じ
        write_and_connect(&mut app, lang, FIRST);
        to_main(&mut app);
        to_confirm(&mut app, SECOND);
        let page = first_page(&mut app);
        assert!(page.contains("Mouse(00:02)"), "{page}");
    }

    // 末尾も同じなら、アドレスの全体
    le.address = "c0ffee000002";
    registry.adapters[0].le.push(le);
    registry.names.push(("c0ffee000002", name));
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &registry, Some(bluez(&[])));
    for device in [FIRST, SAME_TAIL] {
        focus_device(&mut app, device);
        let row = focused_row(&mut app, 80, 24);
        assert!(row.contains(device), "{row}");
    }

    // アダプターだけが違うなら、アダプターの末尾
    let mut registry = FakeRegistry::typical();
    let mut second = registry.adapters[0].clone();
    second.address = "0a1b2c0000f1";
    registry.names[0].1 = "Mouse".to_owned();
    registry.adapters.push(second);
    let mut app = app_with(Lang::Ja, ColorMode::Ansi16, vec![Elevator::Sandbox]);
    to_devices(&mut app, &registry, Some(bluez(&[])));
    let mut tails = Vec::new();
    press(&mut app, KeyCode::Home);
    for _ in 0..6 {
        if app.focused().is_some_and(|(_, d)| d.to_string() == FIRST) {
            tails.push(focused_row(&mut app, 80, 24));
        }
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(tails.len(), 2, "同じアドレスの 2 行がない");
    assert!(tails[0].contains("Mouse (@00:01)"), "{tails:?}");
    assert!(tails[1].contains("Mouse (@00:F1)"), "{tails:?}");
}

// T-1409
#[test]
fn too_small_terminal_only_asks_to_enlarge() {
    for lang in LANGS {
        let mut app = app(lang);
        let screen = joined(&lines(&mut app, 60, 10));
        assert!(matches!(app.screen(), ScreenId::TooSmall));
        assert!(contains_text(&screen, text(lang, TextId::TooSmall)));
        assert!(areas(&app).is_none());
    }
}
