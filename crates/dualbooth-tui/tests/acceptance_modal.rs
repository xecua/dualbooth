//! 常設のメイン画面と、その上のモーダル（QA 所有）。
//!
//! 期待値は brief.md の AC-1〜3、AC-10、AC-13、AC-14 と、設計書（20261227-lazy-modal-ui）の
//! §5.3、§5.6、§6 による。`K-` は §6.6 の番号。

mod acceptance_connect_support;
mod acceptance_support;

use acceptance_connect_support::*;
use acceptance_support::*;

const TIME: &str = "20261227T093000Z";

fn listed(lang: Lang, paired: &[&str]) -> App {
    let mut app = app(lang);
    to_devices(&mut app, &four_devices(), Some(bluez(paired)));
    app
}

/// 一覧から、2 回目以降の読み込みを始める。
fn read_again(app: &mut App) {
    to_main(app);
    press(app, KeyCode::Char('o'));
    assert_eq!(app.modals(), [ScreenId::Source]);
    start_loading(app);
    assert_eq!(
        app.modals(),
        [ScreenId::Source, ScreenId::Location, ScreenId::Loading]
    );
}

/// `device` を置き換えて再起動し、最初の接続まで終えた結果。
fn replaced_and_connected(lang: Lang, device: &str) -> App {
    let mut app = listed(lang, &[device]);
    write(&mut app, lang, device, TextId::WriteAndRestart);
    send(
        &mut app,
        vec![
            replaced(&id(device), "none", TIME),
            restore(TIME),
            service("restarted"),
            power("ok"),
        ],
    );
    let session = connects(&complete(&mut app), device);
    end_with(&mut app, session, device, ConnectState::Connected);
    app
}

/// 省略されていない、戻すコマンドとバックアップの場所。空白を除いた形。
fn undo_texts(lang: Lang) -> [String; 4] {
    [
        joined(&[text(lang, TextId::RestoreWith)]),
        format!("sh{BACKUPS}/{TIME}/restore.sh"),
        joined(&[text(lang, TextId::BackupAt)]),
        // 戻すコマンドのパスと区別するため、見出しに続く形で探す
        format!(
            "{}{BACKUPS}/{TIME}",
            joined(&[text(lang, TextId::BackupAt)])
        ),
    ]
}

#[track_caller]
fn assert_undo_is_shown(shown: &str, lang: Lang) {
    for part in undo_texts(lang) {
        assert!(shown.contains(&part), "「{part}」がない: {shown}");
    }
}

// ---- 起動と読み込み ----

// N-101
#[test]
fn the_app_starts_with_the_source_modal_over_three_panes() {
    for lang in LANGS {
        let mut app = app(lang);
        assert_eq!(app.modals(), [ScreenId::Source]);
        assert_eq!(app.focused(), None);
        for (width, height) in SIZES {
            for (area, title) in [
                (Pane::Source, TextId::PaneSource),
                (Pane::List, TextId::PaneDevices),
                (Pane::Detail, TextId::PaneDetail),
            ] {
                let top = pane(&mut app, area, width, height)[0].clone();
                assert!(top.contains(text(lang, title)), "{area:?}: {top}");
            }
        }
        // 閉じると、次にすることが分かる
        press(&mut app, KeyCode::Esc);
        assert_main(&app);
        assert_shows(&mut app, lang, TextId::ListNotLoaded);
        assert_shows(&mut app, lang, TextId::DetailEmpty);
        assert!(press(&mut app, KeyCode::Enter).is_empty());
        assert_main(&app);
        press(&mut app, KeyCode::Char('o'));
        assert_eq!(app.modals(), [ScreenId::Source]);
    }
}

// N-102
#[test]
fn reading_closes_the_modals_and_fills_the_panes() {
    let d = typical();
    for lang in LANGS {
        let mut app = app(lang);
        start_loading(&mut app);
        assert_eq!(
            app.modals(),
            [ScreenId::Source, ScreenId::Location, ScreenId::Loading]
        );
        assert_shows(&mut app, lang, TextId::LoadingCloseStops);
        deliver(&mut app, loaded(&FakeRegistry::typical()), Some(bluez(&[])));
        assert_main(&app);
        assert!(app.focused().is_some(), "先頭にフォーカスがない");
        let source = joined(&pane(&mut app, Pane::Source, 80, 24));
        assert!(source.contains("/mnt/windows"), "{source}");
        assert!(!contains_text(&source, text(lang, TextId::MayBeStale)));
        let list = joined(&pane(&mut app, Pane::List, 80, 24));
        for id in [
            TextId::ColumnName,
            TextId::ColumnStatus,
            TextId::ColumnState,
            TextId::Adapter,
        ] {
            assert!(contains_text(&list, text(lang, id)), "{id:?}: {list}");
        }
        assert!(list.contains(&d.adapter));
        // 名前がなければ、アドレスを出す
        for part in ["ExampleMouse", "ExampleKeyboard", &d.classic[1]] {
            assert!(list.contains(part), "{part}: {list}");
        }
        assert!(!detail(&mut app, 80).is_empty());
    }
}

// N-103: 鮮度の警告を承知で続けたことは、後からも分かる
#[test]
fn the_source_pane_tells_that_the_content_may_be_stale() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        focus_device(&mut app, KEYBOARD);
        read_again(&mut app);
        let mut stale = loaded(&four_devices());
        stale.stale = vec![StaleReason::Hibernated];
        app.update(Event::Loaded(Ok(stale)));
        assert_eq!(
            app.modals(),
            [ScreenId::Source, ScreenId::Location, ScreenId::Stale]
        );
        assert_eq!(focused(&app).as_deref(), Some(KEYBOARD));
        push_button(&mut app, lang, TextId::Continue);
        assert_main(&app);
        let source = joined(&pane(&mut app, Pane::Source, 80, 24));
        assert!(contains_text(&source, text(lang, TextId::MayBeStale)));
    }
}

// N-104: やめた読み込みの結果は使わない
#[test]
fn an_abandoned_read_changes_nothing() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        focus_device(&mut app, KEYBOARD);
        read_again(&mut app);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.modals(), [ScreenId::Source, ScreenId::Location]);
        app.update(Event::Loaded(Ok(loaded(&FakeRegistry::dual()))));
        assert_eq!(app.modals(), [ScreenId::Source, ScreenId::Location]);
        to_main(&mut app);
        assert_eq!(focused(&app).as_deref(), Some(KEYBOARD));

        // 続けて頼んだ、次の読み込みの結果は使う
        read_again(&mut app);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen(), ScreenId::Loading));
        app.update(Event::Loaded(Ok(loaded(&FakeRegistry::unwritable()))));
        assert!(
            matches!(app.screen(), ScreenId::Loading),
            "前の結果を使った"
        );
        app.update(Event::Loaded(Ok(loaded(&FakeRegistry::dual()))));
        assert_main(&app);
        assert_eq!(focused(&app).as_deref(), Some("C0:FF:EE:00:00:05"));
    }
}

// ---- モーダルの重なり ----

// N-201
#[test]
fn every_modal_leaves_the_main_screen_visible_behind() {
    for lang in LANGS {
        let mut seen = Vec::new();
        for (name, mut app) in states(lang, ColorMode::Ansi16) {
            let Some(&front) = app.modals().last() else {
                continue;
            };
            seen.push(front);
            for (width, height) in SIZES {
                let buffer = render(&mut app, width, height);
                let label = format!("{name}（{width}×{height}）");
                let modal = areas(&app).unwrap().modal.expect("モーダルの範囲がない");
                // 見出しとペインの上端、左右、下の 2 行が見える（§6.2）
                assert!(modal.x >= 1 && modal.right() < width, "{label}: {modal:?}");
                assert!(
                    modal.y >= 2 && modal.bottom() <= height - 3,
                    "{label}: {modal:?}"
                );
                let lines = buffer_lines(&buffer);
                assert!(lines[0].contains("dualbooth"), "{label}");
                let top = &lines[1];
                assert!(top.contains(text(lang, TextId::PaneSource)), "{label}");
                assert!(top.contains(text(lang, TextId::PaneDetail)), "{label}");
                let bottom = &lines[usize::from(height) - 2];
                assert!(bottom.contains('└') && bottom.contains('┘'), "{label}");
            }
        }
        for kind in [
            ScreenId::Source,
            ScreenId::Location,
            ScreenId::Loading,
            ScreenId::Stale,
            ScreenId::Confirm,
            ScreenId::Writing,
            ScreenId::Result,
            ScreenId::Error,
            ScreenId::Guide,
        ] {
            assert!(seen.contains(&kind), "{kind:?} を調べていない");
        }
    }
}

// N-202
#[test]
fn keys_reach_only_the_front_modal() {
    for (name, mut app) in states(Lang::Ja, ColorMode::Ansi16) {
        if app.modals().is_empty() {
            continue;
        }
        let (focused, modals) = (app.focused(), app.modals());
        for code in [
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::PageDown,
            KeyCode::PageUp,
            KeyCode::End,
            KeyCode::Home,
            KeyCode::Char('o'),
            KeyCode::Char('r'),
            KeyCode::Char(' '),
        ] {
            assert!(press(&mut app, code).is_empty(), "{name}: {code:?}");
            assert_eq!(app.focused(), focused, "{name}: {code:?}");
            assert_eq!(app.modals(), modals, "{name}: {code:?}");
        }
    }
}

// ---- 詳細と一覧 ----

// N-301
#[test]
fn the_details_follow_the_focus() {
    let d = typical();
    for lang in LANGS {
        let mut app = app(lang);
        let state = bluez(&[&d.classic[1], &d.le]);
        to_devices(&mut app, &FakeRegistry::typical(), Some(state));
        for (device, name, kind, status) in [
            (
                &d.classic[0],
                "Example Mouse",
                TextId::KindClassic,
                TextId::StatusNotPaired,
            ),
            // Windows での名前がないので、Linux での名前を出す
            (
                &d.classic[1],
                "Linux Name",
                TextId::KindClassic,
                TextId::StatusPaired,
            ),
            (
                &d.le,
                "Example Keyboard",
                TextId::KindLe,
                TextId::StatusPaired,
            ),
        ] {
            focus_device(&mut app, device);
            for width in [80, 120] {
                let shown = detail(&mut app, width);
                for part in [
                    name,
                    device,
                    &d.adapter,
                    text(lang, kind),
                    text(lang, status),
                    text(lang, TextId::ResultHere),
                    text(lang, TextId::NotWrittenYet),
                ] {
                    assert!(shown.contains(&joined(&[part])), "{part}: {shown}");
                }
            }
        }
        focus_device(&mut app, &d.classic[1]);
        let shown = detail(&mut app, 80);
        assert!(contains_text(&shown, text(lang, TextId::LinuxName)));

        // アダプターが見つからないことも分かる
        let mut state = bluez(&[]);
        state.adapters.clear();
        app.update(Event::Bluez(Some(state)));
        let shown = detail(&mut app, 80);
        assert!(contains_text(&shown, text(lang, TextId::AdapterMissing)));
    }
}

// N-302: 一覧の行だけで、名前、登録、進み具合が分かる
#[test]
fn the_row_tells_the_name_the_registration_and_the_progress() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        let row = |app: &mut App| {
            focus_device(app, MOUSE);
            focused_row(app, 80, 24)
        };
        let before = row(&mut app);
        assert!(before.starts_with("Example Mouse"), "{before}");
        assert!(before.ends_with(text(lang, TextId::StatusNotPaired)));

        // 書き込み中は、120×40 で、モーダルの背後に見える
        write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
        assert!(focused_row(&mut app, 120, 40).contains(Row::Writing.label(lang)));
        send(
            &mut app,
            vec![created(&id(MOUSE)), service("restarted"), power("ok")],
        );
        to_main(&mut app);
        assert_row(&mut app, lang, MOUSE, Row::Waiting);
        let after = row(&mut app);
        assert!(after.contains(text(lang, TextId::StatusPaired)), "{after}");
        let session = connects(&complete(&mut app), MOUSE);
        assert_row(&mut app, lang, MOUSE, Row::Connecting);
        end_with(&mut app, session, MOUSE, ConnectState::Connected);
        assert_row(&mut app, lang, MOUSE, Row::Done);
    }
}

// N-305: 詳細の続きは、PgDn で読める
#[test]
fn the_details_can_be_scrolled_to_the_end() {
    for lang in LANGS {
        let mut app = listed_long(lang);
        press(&mut app, KeyCode::Home);
        let whole = detail(&mut app, 80);
        let focus = app.focused();
        let mut seen = String::new();
        for _ in 0..40 {
            for line in pane(&mut app, Pane::Detail, 80, 24) {
                let line = joined(&[line]);
                if !line.is_empty() && !seen.ends_with(&line) && !seen.contains(&line) {
                    seen.push_str(&line);
                }
            }
            press(&mut app, KeyCode::PageDown);
        }
        assert_eq!(app.focused(), focus, "PgDn で一覧が動いた");
        // 本文の最後の部分まで見えた
        let last: String = whole.chars().rev().take(10).collect();
        let last: String = last.chars().rev().collect();
        assert!(seen.contains(&last), "{last}: {seen}");
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.focused(), focus);
    }
}

fn listed_long(lang: Lang) -> App {
    let mut app = app(lang);
    to_devices(&mut app, &FakeRegistry::long_names(), Some(bluez(&[])));
    app
}

// ---- 結果が残ること ----

// N-1001、K-2
#[test]
fn results_outlive_other_devices_and_other_locations() {
    for lang in LANGS {
        let mut app = replaced_and_connected(lang, MOUSE);
        assert_undo_is_shown(&whole(&mut app), lang);
        // 別のデバイスを処理する
        write_only(&mut app, lang, KEYBOARD);
        to_result(&mut app, MOUSE);
        assert_undo_is_shown(&whole(&mut app), lang);
        assert_shows(&mut app, lang, TextId::ResultReplaced);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert!(has_button(&mut app, lang, TextId::WriteAgain));

        // 別の場所を読み込む
        read_again(&mut app);
        deliver(&mut app, loaded(&FakeRegistry::dual()), Some(bluez(&[])));
        assert_main(&app);
        let list = joined(&pane(&mut app, Pane::List, 80, 24));
        assert!(contains_text(&list, text(lang, TextId::ListNotInSource)));
        assert_row(&mut app, lang, KEYBOARD, Row::NeedsRestart);
        assert_row(&mut app, lang, MOUSE, Row::Done);
        for width in [80, 120] {
            let shown = detail(&mut app, width);
            assert_undo_is_shown(&shown, lang);
            assert!(contains_text(&shown, text(lang, TextId::ResultReplaced)));
            assert!(contains_text(&shown, text(lang, TextId::Reconnected)));
        }
        to_result(&mut app, MOUSE);
        let shown = whole(&mut app);
        assert_undo_is_shown(&shown, lang);
        // 鍵は残していないので書き直せない。読み直す場所を示す
        for button in [TextId::WriteAgain, TextId::Retry] {
            assert!(!has_button(&mut app, lang, button));
        }
        assert!(contains_text(&shown, text(lang, TextId::WriteFromSource)));
        assert!(shown.contains("/mnt/windows"));

        // 元の場所を読み直せば、また書き直せる
        read_again(&mut app);
        deliver(&mut app, loaded(&four_devices()), Some(bluez(&[])));
        let list = joined(&pane(&mut app, Pane::List, 80, 24));
        assert!(!contains_text(&list, text(lang, TextId::ListNotInSource)));
        to_result(&mut app, MOUSE);
        assert_undo_is_shown(&whole(&mut app), lang);
        assert!(has_button(&mut app, lang, TextId::WriteAgain));
    }
}

// N-1003: 読み込み元にないデバイスでも、再起動と接続はできる
#[test]
fn a_device_not_in_the_source_can_still_be_restarted_and_connected() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        write_only(&mut app, lang, KEYBOARD);
        read_again(&mut app);
        deliver(&mut app, loaded(&FakeRegistry::dual()), Some(bluez(&[])));
        to_result(&mut app, KEYBOARD);
        let effects = push_button(&mut app, lang, TextId::RestartNow);
        assert_eq!(request(&effects)["action"], "restart");
        send(
            &mut app,
            vec![
                json!({"event": "ready", "version": 1}),
                service("restarted"),
                power("ok"),
            ],
        );
        let session = connects(&complete(&mut app), KEYBOARD);
        end_with(&mut app, session, KEYBOARD, ConnectState::Failed);
        connects(&push_button(&mut app, lang, TextId::ConnectAgain), KEYBOARD);
    }
}

// K-20: 使用中だったデバイスが戻らなかったことは、別のデバイスを処理しても残る
#[test]
fn a_device_that_did_not_return_stays_on_the_result_it_belongs_to() {
    for lang in LANGS {
        let mut app = listed(lang, &[SPEAKER]);
        write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                created(&id(MOUSE)),
                service("restarted"),
                power("ok"),
                reconnect(SPEAKER, "failed"),
            ],
        );
        let session = connects(&complete(&mut app), MOUSE);
        end_with(&mut app, session, MOUSE, ConnectState::Ready);

        let session = write_and_connect(&mut app, lang, KEYBOARD);
        end_with(&mut app, session, KEYBOARD, ConnectState::Ready);
        let help = text(lang, TextId::WakeDeviceHelp);
        let not_back = text(lang, TextId::WakeDevice);
        assert!(!contains_text(&whole(&mut app), help));
        to_result(&mut app, MOUSE);
        let shown = whole(&mut app);
        assert!(contains_text(&shown, help) && contains_text(&shown, not_back));
        // 戻っていないデバイスの詳細にも出る
        to_main(&mut app);
        focus_device(&mut app, SPEAKER);
        assert!(contains_text(&detail(&mut app, 80), not_back));

        // 戻ったと分かれば変わる
        app.update(Event::Bluez(Some(bluez(&[SPEAKER]))));
        to_result(&mut app, MOUSE);
        let shown = whole(&mut app);
        assert!(!contains_text(&shown, help) && !contains_text(&shown, not_back));
        assert!(contains_text(&shown, text(lang, TextId::Reconnected)));
    }
}

// ---- 操作の組み合わせ（設計書 §6.6） ----

// K-3（C-1 の代わり）
#[test]
fn reading_the_same_location_keeps_the_focus() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        press(&mut app, KeyCode::Home);
        let first = focused(&app);
        focus_device(&mut app, KEYBOARD);
        read_again(&mut app);
        deliver(&mut app, loaded(&four_devices()), Some(bluez(&[])));
        assert_eq!(focused(&app).as_deref(), Some(KEYBOARD));

        // なくなっていれば先頭
        read_again(&mut app);
        let mut registry = four_devices();
        registry.adapters[0].le.clear();
        deliver(&mut app, loaded(&registry), Some(bluez(&[])));
        assert_eq!(focused(&app), first);
    }
}

// K-4
#[test]
fn a_failed_or_refused_read_keeps_the_list_and_the_results() {
    for lang in LANGS {
        for is_stale in [false, true] {
            let mut app = replaced_and_connected(lang, MOUSE);
            to_main(&mut app);
            let before = screen_lines(&mut app, 80, 24);
            read_again(&mut app);
            if is_stale {
                let mut stale = loaded(&FakeRegistry::dual());
                stale.stale = vec![StaleReason::Hibernated];
                app.update(Event::Loaded(Ok(stale)));
                assert!(matches!(app.screen(), ScreenId::Stale));
            } else {
                app.update(Event::Loaded(Err(LoadError::Corrupt)));
                assert!(matches!(app.screen(), ScreenId::Error));
            }
            press(&mut app, KeyCode::Esc);
            assert_eq!(app.modals(), [ScreenId::Source, ScreenId::Location]);
            to_main(&mut app);
            assert_eq!(screen_lines(&mut app, 80, 24), before);
            to_result(&mut app, MOUSE);
            assert_undo_is_shown(&whole(&mut app), lang);
        }
    }
}

// K-10、N-1303
#[test]
fn the_guide_returns_to_the_same_modal() {
    for lang in LANGS {
        for (name, mut app) in states(lang, ColorMode::Ansi16) {
            if matches!(app.screen(), ScreenId::Writing | ScreenId::Guide) {
                continue;
            }
            // ボタンとスクロールを、初期の位置から動かしておく。場所の指定では入力欄に移る
            press(&mut app, KeyCode::Down);
            press(&mut app, KeyCode::Right);
            let modals = app.modals();
            let before = screen_lines(&mut app, 80, 24);
            for close in [KeyCode::Esc, KeyCode::Char('?')] {
                press(&mut app, KeyCode::Char('?'));
                let mut expected = modals.clone();
                expected.push(ScreenId::Guide);
                assert_eq!(app.modals(), expected, "{name}");
                press(&mut app, KeyCode::PageDown);
                press(&mut app, close);
                assert_eq!(app.modals(), modals, "{name}: {close:?}");
                // 候補を調べ直すので、場所の指定では、届くまで案内の文が違ってよい
                app.update(Event::Drives(vec!["/mnt/windows".into()]));
                assert_eq!(screen_lines(&mut app, 80, 24), before, "{name}: {close:?}");
            }
        }
    }
}

// K-10: 開いている間に届いた通知は、下に反映される
#[test]
fn what_arrives_behind_the_guide_is_applied() {
    let lang = Lang::Ja;
    let mut app = listed(lang, &[]);
    read_again(&mut app);
    press(&mut app, KeyCode::Char('?'));
    deliver(&mut app, loaded(&FakeRegistry::dual()), Some(bluez(&[])));
    assert_eq!(app.modals(), [ScreenId::Guide], "取得手順が勝手に閉じた");
    press(&mut app, KeyCode::Char('?'));
    assert_main(&app);
    assert_eq!(focused(&app).as_deref(), Some("C0:FF:EE:00:00:05"));

    // 補助コマンドの後処理と、接続の経過
    let mut app = listed(lang, &[]);
    write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
    send(
        &mut app,
        vec![created(&id(MOUSE)), service("restarted"), power("ok")],
    );
    press(&mut app, KeyCode::Char('?'));
    let session = connects(&complete(&mut app), MOUSE);
    end_with(&mut app, session, MOUSE, ConnectState::Connected);
    assert_eq!(app.modals(), [ScreenId::Result, ScreenId::Guide]);
    assert_eq!(target(&app).as_deref(), Some(MOUSE), "下の対象が分からない");
    press(&mut app, KeyCode::Esc);
    assert_shows(&mut app, lang, TextId::FirstConnectDone);
}

// K-11
#[test]
fn a_smaller_terminal_and_back_keeps_everything() {
    for lang in LANGS {
        for (name, mut app) in states(lang, ColorMode::Ansi16) {
            press(&mut app, KeyCode::Right);
            let modals = app.modals();
            let (focused, target) = (app.focused(), app.target());
            let before = screen_lines(&mut app, 80, 24);
            for (width, height) in [(79, 24), (80, 23), (20, 5), (1, 1), (120, 40)] {
                screen_lines(&mut app, width, height);
                let is_small = width < 80 || height < 24;
                assert_eq!(matches!(app.screen(), ScreenId::TooSmall), is_small);
                assert_eq!(app.modals(), modals, "{name}: {width}×{height}");
                assert_eq!(areas(&app).is_none(), is_small);
                if is_small {
                    // 見えていないものは操作できない
                    for code in [KeyCode::Down, KeyCode::Enter, KeyCode::Esc] {
                        assert!(press(&mut app, code).is_empty(), "{name}: {code:?}");
                    }
                }
                app.update(Event::Resize(80, 24));
                // 場所の指定が前に出たときの、調べ直しの結果
                app.update(Event::Drives(vec!["/mnt/windows".into()]));
                assert_eq!((app.focused(), app.target()), (focused, target), "{name}");
                assert_eq!(
                    screen_lines(&mut app, 80, 24),
                    before,
                    "{name}: {width}×{height}"
                );
            }
        }
    }
}

// K-11: 小さい間に届いた通知も、戻したときに反映されている
#[test]
fn what_arrives_while_the_terminal_is_too_small_is_applied() {
    let lang = Lang::Ja;
    let mut app = listed(lang, &[]);
    let session = write_and_connect(&mut app, lang, MOUSE);
    app.update(Event::Resize(60, 10));
    end_with(&mut app, session, MOUSE, ConnectState::Connected);
    app.update(Event::Resize(80, 24));
    assert_eq!(app.modals(), [ScreenId::Result]);
    assert_shows(&mut app, lang, TextId::FirstConnectDone);
}

// ---- キー ----

// N-1301: Esc は、どのモーダルでも 1 段だけ閉じる
#[test]
fn escape_closes_exactly_one_modal() {
    for (name, mut app) in states(Lang::Ja, ColorMode::Ansi16) {
        let mut modals = app.modals();
        if matches!(app.screen(), ScreenId::Writing) {
            continue;
        }
        while modals.pop().is_some() {
            assert!(!quits(&press(&mut app, KeyCode::Esc)), "{name}");
            assert_eq!(app.modals(), modals, "{name}");
        }
        // メイン画面では、閉じるものがない
        assert!(press(&mut app, KeyCode::Esc).is_empty(), "{name}");
        assert_main(&app);
    }
}

// N-1302: 使えるキーが、いつも最後の行に、欠けずに出ている（§5.6）
#[test]
fn the_available_keys_are_always_on_the_last_line() {
    for lang in LANGS {
        for (name, mut app) in states(lang, ColorMode::Ansi16) {
            for (width, height) in SIZES {
                let line = screen_lines(&mut app, width, height).pop().unwrap();
                let has =
                    |key: &str, id: TextId| line.contains(&format!("{key} {}", text(lang, id)));
                let is_quit_shown = has("q", TextId::KeyQuit) || has("Ctrl+C", TextId::KeyQuit);
                let expected = match app.screen() {
                    ScreenId::Writing => continue,
                    ScreenId::Devices => {
                        has("Enter", TextId::KeyOpen)
                            && has("o", TextId::KeySource)
                            && has("PgUp/PgDn", TextId::KeyDetail)
                    }
                    ScreenId::Source => {
                        has("Enter", TextId::KeyEnter) && has("Esc", TextId::KeyBack)
                    }
                    ScreenId::Confirm | ScreenId::Result | ScreenId::Error | ScreenId::Stale => {
                        has("Enter", TextId::KeyEnter)
                            && has("Esc", TextId::KeyBack)
                            && line.contains("PgUp/PgDn")
                    }
                    _ => has("Esc", TextId::KeyBack),
                };
                assert!(expected && is_quit_shown, "{name}（{width} 桁）: {line}");
                // 取得手順の中では Esc と同じ働きなので、案内がなくてもよい
                let has_guide = has("?", TextId::KeyGuide);
                assert!(
                    has_guide || matches!(app.screen(), ScreenId::Guide),
                    "{name}（{width} 桁）: {line}"
                );
            }
        }
    }
}

// N-1305: 入力欄では、q と o は文字になり、案内もそれに合う
#[test]
fn letters_are_typed_into_the_location() {
    for lang in LANGS {
        let mut app = app(lang);
        open_location(&mut app, 1);
        for c in "/tmp/oq r".chars() {
            assert!(!quits(&press(&mut app, KeyCode::Char(c))));
        }
        assert_eq!(app.modals(), [ScreenId::Source, ScreenId::Location]);
        let keys = joined(&footer(&mut app, 80, 24));
        let quit = text(lang, TextId::KeyQuit);
        assert!(keys.contains(&format!("Ctrl+C{quit}")), "{keys}");
        assert!(!keys.contains(&format!("q{quit}")), "{keys}");
        let effects = press(&mut app, KeyCode::Enter);
        match load_effect(&effects) {
            Some(Source::SystemHive(path)) => assert_eq!(path.to_str(), Some("/tmp/oq r")),
            _ => panic!("入力した場所を読まない"),
        }
        // 閉じて開き直しても、入力は残る
        to_main(&mut app);
        press(&mut app, KeyCode::Char('o'));
        press(&mut app, KeyCode::Enter);
        assert!(joined(&lines(&mut app, 80, 24)).contains("/tmp/oqr"));
    }
}
