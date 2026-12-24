//! AC-5、AC-9、AC-13、AC-14 の描画（QA 所有）。期待値は brief.md と設計書 §5.5、§5.7、§6 による。
//! 実際の端末での見え方は、test-plan.md の手動確認で確かめる。

mod acceptance_support;

use acceptance_support::*;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

/// 方法ごとの、省略せずに表示すべきコマンド（設計書 §5.7）。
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
                        lines.iter().any(|line| line.trim() == *command),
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
    for (lang, word) in [(Lang::Ja, "実験的"), (Lang::En, "experimental")] {
        assert!(text(lang, TextId::KindLe).to_lowercase().contains(word));
        assert!(text(lang, TextId::KindDual).to_lowercase().contains(word));
        assert!(
            !text(lang, TextId::KindClassic)
                .to_lowercase()
                .contains(word)
        );

        let mut app = app(lang);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        assert_shows(&mut app, lang, TextId::KindLe);
        to_confirm(&mut app, &[&typical().le]);
        assert_shows(&mut app, lang, TextId::KindLe);
    }
}

/// 画面ごとの状態。名前は失敗時の表示に使う。
fn states(lang: Lang, color: fn() -> ColorMode) -> Vec<(&'static str, App)> {
    let devices = typical();
    let new = || app_with(lang, color(), vec![Elevator::Sandbox]);
    let listed = |registry: FakeRegistry, state: Option<BluezState>| {
        let mut app = new();
        to_devices(&mut app, &registry, state);
        app
    };
    let mut states = vec![("入手方法", new())];

    for (method, name) in ["手順 1", "手順 2", "手順 3"].into_iter().enumerate() {
        let mut app = new();
        open_guide(&mut app, method);
        states.push((name, app));
    }
    let mut app = new();
    open_location(&mut app, 0);
    states.push(("場所の指定", app));
    let mut app = new();
    open_location(&mut app, 1);
    app.update(Event::Paste(format!(
        "/media/{}/SYSTEM.hiv",
        "長い名前".repeat(30)
    )));
    states.push(("長いパスの入力", app));
    let mut app = new();
    start_loading(&mut app);
    states.push(("読み込み中", app));
    let mut app = new();
    start_loading(&mut app);
    let mut stale = loaded(&FakeRegistry::typical());
    stale.stale = vec![StaleReason::LogsIncomplete, StaleReason::Hibernated];
    app.update(Event::Loaded(Ok(stale)));
    states.push(("鮮度の警告", app));
    let mut app = new();
    start_loading(&mut app);
    app.update(Event::Loaded(Err(LoadError::NoBluetoothKeys)));
    states.push(("0 件", app));

    states.push((
        "一覧",
        listed(FakeRegistry::typical(), Some(bluez(&[&devices.le]))),
    ));
    states.push(("一覧（不明）", listed(FakeRegistry::typical(), None)));
    states.push((
        "一覧（長い名前）",
        listed(FakeRegistry::long_names(), Some(bluez(&[]))),
    ));
    states.push((
        "一覧（50 台）",
        listed(FakeRegistry::many(), Some(bluez(&[]))),
    ));
    states.push((
        "一覧（書き込み不可）",
        listed(FakeRegistry::unwritable(), Some(bluez(&[]))),
    ));

    let mut app = listed(FakeRegistry::typical(), Some(bluez(&[&devices.le])));
    to_confirm(&mut app, &[&devices.le, &devices.classic[0]]);
    states.push(("確認", app));
    let mut app = listed(FakeRegistry::typical(), Some(bluez(&[&devices.le])));
    to_confirm(&mut app, &[&devices.le]);
    start_writing(&mut app, lang, TextId::WriteAndRestart);
    states.push(("書き込み中", app));
    let mut app = listed(FakeRegistry::typical(), Some(bluez(&[&devices.le])));
    to_confirm(&mut app, &[&devices.le]);
    start_writing(&mut app, lang, TextId::WriteAndRestart);
    helper(&mut app, replaced_event(&devices.le, "dropped_kind"));
    helper(
        &mut app,
        json!({"event": "service", "result": "start_failed", "retry_scheduled": true}),
    );
    finish(&mut app);
    states.push(("結果", app));
    states
}

// T-1303, T-1403（鍵がないことは render が毎回確かめる）
#[test]
fn every_screen_is_drawn_in_every_combination() {
    for lang in LANGS {
        for color in [(|| ColorMode::Ansi16) as fn() -> ColorMode, || {
            ColorMode::None
        }] {
            for (name, mut app) in states(lang, color) {
                for (width, height) in SIZES {
                    let lines = lines(&mut app, width, height);
                    let screen = joined(&lines);
                    assert!(
                        screen.contains("[SANDBOX]"),
                        "{name}: 見出しに [SANDBOX] がない"
                    );
                    if !matches!(app.screen(), ScreenId::Writing | ScreenId::Loading) {
                        assert!(
                            screen.contains("Enter") || screen.contains("Esc"),
                            "{name}（{width} 桁）: 使えるキーが出ていない"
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
        for (name, mut app) in states(lang, || ColorMode::None) {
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
    for (name, mut app) in states(Lang::Ja, || ColorMode::Ansi16) {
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

// T-1406
#[test]
fn focused_row_is_visible_without_color() {
    let mut app = app_with(Lang::Ja, ColorMode::None, vec![Elevator::Sandbox]);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    for _ in 0..3 {
        let buffer = render(&mut app, 80, 24);
        let focused: Vec<usize> = buffer_lines(&buffer)
            .iter()
            .enumerate()
            .filter(|(_, line)| line.trim_start_matches(['│', ' ']).starts_with('>'))
            .map(|(y, _)| y)
            .collect();
        assert_eq!(focused.len(), 1, "フォーカス行は 1 つ");
        let y = u16::try_from(focused[0]).unwrap();
        assert!(
            (0..80).any(|x| buffer[(x, y)].modifier.contains(Modifier::REVERSED)),
            "フォーカス行が反転していない"
        );
        press(&mut app, KeyCode::Down);
    }
}

// T-1407
#[test]
fn columns_stay_aligned_with_long_and_wide_names() {
    for lang in LANGS {
        for (width, height) in SIZES {
            let mut app = app(lang);
            to_devices(&mut app, &FakeRegistry::long_names(), Some(bluez(&[])));
            let mut columns = Vec::new();
            for line in lines(&mut app, width, height) {
                if !line.contains("[ ]") {
                    continue;
                }
                let at = [TextId::KindClassic, TextId::KindLe, TextId::KindDual]
                    .into_iter()
                    .filter_map(|id| line.find(text(lang, id)))
                    .min()
                    .unwrap_or_else(|| panic!("{width} 桁で種別が欠けた: {line}"));
                columns.push(line[..at].width());
            }
            assert!(columns.len() >= 2);
            assert!(
                columns.windows(2).all(|pair| pair[0] == pair[1]),
                "{width} 桁で種別の列がずれた: {columns:?}"
            );
        }
    }
}

// T-1408
#[test]
fn every_device_of_a_long_list_can_be_reached() {
    let registry = FakeRegistry::many();
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &registry, Some(bluez(&[])));
    let last = registry.adapters.last().unwrap();
    let device = last
        .le
        .last()
        .map(|le| le.address)
        .or_else(|| last.classic.last().map(|(address, _)| *address))
        .unwrap();
    select(&mut app, &colon(device));
    // 選んだ行が画面の中にある
    assert!(
        lines(&mut app, 80, 24)
            .iter()
            .any(|line| line.contains("[x]"))
    );
}

// T-1409
#[test]
fn too_small_terminal_only_asks_to_enlarge() {
    for lang in LANGS {
        let mut app = app(lang);
        let screen = joined(&lines(&mut app, 60, 10));
        assert!(matches!(app.screen(), ScreenId::TooSmall));
        assert!(!screen.is_empty());
    }
}
