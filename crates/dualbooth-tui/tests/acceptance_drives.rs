//! AC-19: C ドライブの候補の調べ直し（QA 所有）。期待値は設計書 §3.12、§5.5 による。
//!
//! `App` は `Effect::FindDrives` を返すだけなので、ここから実機のマウントが調べられることはない。

mod acceptance_support;

use std::io::ErrorKind;
use std::path::PathBuf;

use acceptance_support::*;

const A: &str = "/run/media/user/Windows A";
const B: &str = "/run/media/user/Windows B";
const C: &str = "/mnt/c-drive";

fn finds(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|effect| matches!(effect, Effect::FindDrives))
        .count()
}

/// 調べた結果が届いたことを伝える。それ自体では、調べ直しも読み込みも始まらない。
#[track_caller]
fn found(app: &mut App, drives: &[&str]) {
    let effects = app.update(Event::Drives(drives.iter().map(PathBuf::from).collect()));
    assert!(effects.is_empty(), "結果が届いただけで何かを始めた");
}

/// 起動した直後で、まだ一度も結果が届いていないアプリ。
fn unsearched(lang: Lang) -> App {
    let mut env = environment(vec![Elevator::Sandbox]);
    env.drives.clear();
    let config = Config {
        lang,
        color: ColorMode::Ansi16,
        sandbox: true,
    };
    App::new(config, env)
}

/// 候補が `drives` の状態で始めたアプリ。
fn started(lang: Lang, drives: &[&str]) -> App {
    let mut app = unsearched(lang);
    found(&mut app, drives);
    app
}

/// 場所の指定を開いたところまで。
fn located(lang: Lang, drives: &[&str]) -> App {
    let mut app = started(lang, drives);
    open_location(&mut app, 0);
    app
}

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

/// Enter で読み込む場所。読み込みが始まらなければ `None`。
#[track_caller]
fn chosen(app: &mut App) -> Option<String> {
    let effects = press(app, KeyCode::Enter);
    load_effect(&effects).map(|source| match source {
        Source::WindowsDrive(path) => path.to_str().unwrap().to_owned(),
        _ => panic!("C ドライブとして読んでいない"),
    })
}

fn is_listed(app: &mut App, path: &str) -> bool {
    joined(&lines(app, 120, 40)).contains(&joined(&[path]))
}

// ---- 調べる時 ----

/// 画面にいる間の操作と知らせ。どれも調べ直さない。
#[track_caller]
fn assert_quiet_while_open(app: &mut App) {
    assert!(matches!(app.screen(), ScreenId::Location));
    let mut effects = Vec::new();
    for _ in 0..50 {
        effects.extend(app.update(Event::Tick));
    }
    for code in [
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Char('x'),
        KeyCode::Left,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Up,
    ] {
        effects.extend(press(app, code));
    }
    assert!(matches!(app.screen(), ScreenId::Location));
    assert_eq!(finds(&effects), 0, "画面にいる間に調べた");
}

/// `method` の場所の指定へ、設計書 §3.12 の入り方ごとに入る。戻り値は（入り方、調べた回数）。
fn entries(method: usize) -> Vec<(&'static str, usize)> {
    let mut results = Vec::new();
    let mut record = |name: &'static str, app: &mut App, effects: Vec<Effect>| {
        assert!(matches!(app.screen(), ScreenId::Location), "{name}");
        results.push((name, finds(&effects)));
        assert_quiet_while_open(app);
    };
    // 読み込みを始めたところまで。途中の調べ直しは、別に数えてある
    let loading = || {
        let mut app = started(Lang::Ja, &[A]);
        open_location(&mut app, method);
        if method != 0 {
            app.update(Event::Paste("/media/usb/file".to_owned()));
        }
        let effects = press(&mut app, KeyCode::Enter);
        assert!(load_effect(&effects).is_some());
        assert_eq!(finds(&effects), 0);
        app
    };

    let mut app = started(Lang::Ja, &[A]);
    for _ in 0..method {
        press(&mut app, KeyCode::Down);
    }
    let effects = press(&mut app, KeyCode::Enter);
    record("入手方法", &mut app, effects);
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen(), ScreenId::Source));
    let effects = press(&mut app, KeyCode::Enter);
    record("入手方法からもう一度", &mut app, effects);

    let effects = press(&mut app, KeyCode::Char('?'));
    assert!(matches!(app.screen(), ScreenId::Guide));
    assert_eq!(finds(&effects), 0, "取得手順を開いただけで調べた");
    let effects = press(&mut app, KeyCode::Esc);
    record("取得手順", &mut app, effects);

    let mut app = loading();
    let effects = press(&mut app, KeyCode::Esc);
    record("読み込みの取り消し", &mut app, effects);

    let mut app = loading();
    let mut stale = loaded(&FakeRegistry::typical());
    stale.stale = vec![StaleReason::LogsIncomplete];
    deliver(&mut app, stale, Some(bluez(&[])));
    assert!(matches!(app.screen(), ScreenId::Stale));
    let effects = press(&mut app, KeyCode::Esc);
    record("鮮度の警告", &mut app, effects);

    let mut app = loading();
    deliver(&mut app, loaded(&FakeRegistry::typical()), Some(bluez(&[])));
    assert!(matches!(app.screen(), ScreenId::Devices));
    let effects = press(&mut app, KeyCode::Esc);
    record("一覧", &mut app, effects);

    let mut app = loading();
    let error = LoadError::Io(PathBuf::from(A), ErrorKind::Other);
    app.update(Event::Loaded(Err(error)));
    assert!(matches!(app.screen(), ScreenId::Error));
    let effects = press(&mut app, KeyCode::Esc);
    record("エラー", &mut app, effects);
    results
}

// T-1911
#[test]
fn drives_are_searched_once_each_time_the_location_screen_comes_forward() {
    let entries = entries(0);
    assert_eq!(entries.len(), 7);
    for (name, count) in entries {
        assert_eq!(count, 1, "{name}");
    }
}

// T-1912
#[test]
fn other_methods_never_search_for_drives() {
    for method in [1, 2] {
        for (name, count) in entries(method) {
            assert_eq!(count, 0, "方法 {method}: {name}");
        }
    }
}

// ---- 候補の変化（設計書 §3.12 の表） ----

// T-1913: AC-19 の一連の流れ
#[test]
fn a_drive_mounted_later_appears_and_an_unmounted_one_disappears() {
    for lang in LANGS {
        let mut app = located(lang, &[]);
        // 開いた直後は、調べ終わっていない
        assert_shows(&mut app, lang, TextId::LocationDriveSearching);
        assert_hides(&mut app, lang, TextId::LocationDriveNone);
        found(&mut app, &[]);
        assert_shows(&mut app, lang, TextId::LocationDriveNone);
        assert!(!is_listed(&mut app, A));

        // マウントしてから入り直す
        press(&mut app, KeyCode::Esc);
        assert_eq!(finds(&press(&mut app, KeyCode::Enter)), 1);
        found(&mut app, &[A, B]);
        assert_hides(&mut app, lang, TextId::LocationDriveNone);
        assert!(is_listed(&mut app, A) && is_listed(&mut app, B));

        // 片方を外す。候補は足されるのではなく、置き換わる
        found(&mut app, &[B]);
        assert!(!is_listed(&mut app, A) && is_listed(&mut app, B));
        found(&mut app, &[]);
        assert!(!is_listed(&mut app, B));
        assert_shows(&mut app, lang, TextId::LocationDriveNone);

        found(&mut app, &[A]);
        assert_eq!(chosen(&mut app).as_deref(), Some(A));
        assert!(matches!(app.screen(), ScreenId::Loading));
    }
}

// T-1914
#[test]
fn the_focused_drive_stays_focused_while_it_exists() {
    for lang in LANGS {
        for drives in [&[C, A, B] as &[&str], &[B, A], &[B]] {
            let mut app = located(lang, &[A, B]);
            press(&mut app, KeyCode::Down);
            found(&mut app, drives);
            assert_eq!(chosen(&mut app).as_deref(), Some(B), "{drives:?}");
        }
        // なくなったら入力欄。直後の Enter で、選んだものと違うドライブを読まない
        let mut app = located(lang, &[A, B]);
        press(&mut app, KeyCode::Down);
        found(&mut app, &[C, A]);
        assert_eq!(chosen(&mut app), None, "選んでいないドライブを読んだ");
        assert!(matches!(app.screen(), ScreenId::Location));
        assert_shows(&mut app, lang, TextId::LocationEmpty);
        typed(&mut app, "/mnt/x");
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/x"));
        // 候補が 1 つもなくなっても同じ
        let mut app = located(lang, &[A, B]);
        found(&mut app, &[]);
        assert_eq!(chosen(&mut app), None, "ないドライブを読もうとした");
        typed(&mut app, "/mnt/x");
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/x"));
    }
}

// T-1915
#[test]
fn a_path_being_typed_survives_every_change() {
    for lang in LANGS {
        // 候補が増えても消えても、続きを打てる
        let mut app = located(lang, &[]);
        typed(&mut app, "/mn");
        found(&mut app, &[A]);
        typed(&mut app, "t/w");
        found(&mut app, &[A, B, C]);
        typed(&mut app, "in q");
        found(&mut app, &[]);
        typed(&mut app, "!");
        assert!(is_listed(&mut app, "/mnt/win q!"));
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/win q!"));

        // 途中に挿し込んでいるときの、カーソルの位置
        let mut app = located(lang, &[A]);
        app.update(Event::Paste("/mnt/日本".to_owned()));
        press(&mut app, KeyCode::Left);
        found(&mut app, &[A, B]);
        typed(&mut app, "x");
        found(&mut app, &[]);
        typed(&mut app, "y");
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/日xy本"));

        // 候補を選んでいても、打ちかけのパスは残る
        let mut app = located(lang, &[A]);
        app.update(Event::Paste("/mnt/x".to_owned()));
        press(&mut app, KeyCode::Up);
        found(&mut app, &[]);
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/x"));
    }
}

// T-1916
#[test]
fn an_empty_input_yields_to_the_first_drive_only_when_there_was_none() {
    for lang in LANGS {
        // 選ぶ余地がなかったので、先頭の候補に移る
        let mut app = located(lang, &[]);
        assert_eq!(chosen(&mut app), None);
        assert_shows(&mut app, lang, TextId::LocationEmpty);
        found(&mut app, &[A, B]);
        assert_hides(&mut app, lang, TextId::LocationEmpty);
        assert_eq!(chosen(&mut app).as_deref(), Some(A));

        // 候補があるのに入力欄を選んでいたのなら、入力欄のまま
        let mut app = located(lang, &[A]);
        press(&mut app, KeyCode::Down);
        found(&mut app, &[A, B]);
        assert_eq!(chosen(&mut app), None, "入力欄から候補へ移った");
        typed(&mut app, "/mnt/x");
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/x"));

        // 0 件のまま変わらないときも、入力欄のまま
        let mut app = located(lang, &[]);
        found(&mut app, &[]);
        typed(&mut app, "/mnt/x");
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/x"));
    }
}

// ---- 調べている間の表示 ----

/// 候補の案内の 3 つの文のうち、`expected` だけが出ていること。`None` ならどれも出ていない。
#[track_caller]
fn assert_guides(app: &mut App, lang: Lang, expected: Option<fn() -> TextId>) {
    let ids: [fn() -> TextId; 3] = [
        || TextId::LocationDriveSearching,
        || TextId::LocationDriveNone,
        || TextId::LocationDrive,
    ];
    let expected = expected.map(|id| text(lang, id()));
    for id in ids {
        if Some(text(lang, id())) == expected {
            assert_shows(app, lang, id());
        } else {
            assert_hides(app, lang, id());
        }
    }
}

// T-1919: 調べ終わっていないのに「見つかりませんでした」と言い切らない
#[test]
fn an_unfinished_search_is_told_apart_from_finding_nothing() {
    for lang in LANGS {
        // 結果がまだ一度も届いていない。応答しないマウントがあると、このままになる
        let mut app = unsearched(lang);
        open_location(&mut app, 0);
        assert_guides(&mut app, lang, Some(|| TextId::LocationDriveSearching));
        typed(&mut app, "/mnt/x");
        assert_guides(&mut app, lang, Some(|| TextId::LocationDriveSearching));
        assert_eq!(chosen(&mut app).as_deref(), Some("/mnt/x"));

        let mut app = unsearched(lang);
        open_location(&mut app, 0);
        found(&mut app, &[]);
        assert_guides(&mut app, lang, Some(|| TextId::LocationDriveNone));
        // 入り直すと、また調べる
        press(&mut app, KeyCode::Esc);
        open_location(&mut app, 0);
        assert_guides(&mut app, lang, Some(|| TextId::LocationDriveSearching));
        found(&mut app, &[A]);
        assert_guides(&mut app, lang, Some(|| TextId::LocationDrive));

        // 候補があれば、調べ直している間も前のまま選べる
        press(&mut app, KeyCode::Esc);
        open_location(&mut app, 0);
        assert_guides(&mut app, lang, Some(|| TextId::LocationDrive));
        assert!(is_listed(&mut app, A));
        assert_eq!(chosen(&mut app).as_deref(), Some(A));

        // ほかの方法では、ドライブの話をしない
        for method in [1, 2] {
            let mut app = unsearched(lang);
            open_location(&mut app, method);
            assert_guides(&mut app, lang, None);
        }
    }
}

// ---- ほかの画面で結果が届いたとき ----

/// `A` を読み込み、BLE の 1 台を選んだ一覧。
fn selected_in_a(lang: Lang) -> App {
    let mut app = located(lang, &[A]);
    assert_eq!(chosen(&mut app).as_deref(), Some(A));
    // 読み込み中に届いても、読み込みは続く
    found(&mut app, &[A, B]);
    assert!(matches!(app.screen(), ScreenId::Loading));
    deliver(&mut app, loaded(&FakeRegistry::typical()), Some(bluez(&[])));
    assert!(matches!(app.screen(), ScreenId::Devices));
    select(&mut app, &typical().le);
    app
}

// T-1917
#[test]
fn a_loaded_list_and_its_selection_outlive_the_drive() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = selected_in_a(lang);
        found(&mut app, &[]);
        assert!(matches!(app.screen(), ScreenId::Devices));
        assert_eq!(selected(&app), std::slice::from_ref(&device));
        press(&mut app, KeyCode::Char('?'));
        found(&mut app, &[C]);
        assert!(matches!(app.screen(), ScreenId::Guide));
        press(&mut app, KeyCode::Esc);
        // 外した後でも、書き込みへ進める
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen(), ScreenId::Confirm));
        found(&mut app, &[]);
        assert!(matches!(app.screen(), ScreenId::Confirm));
        press(&mut app, KeyCode::Esc);
        assert_eq!(selected(&app), std::slice::from_ref(&device));

        // ほかの画面にいる間に届いた結果も、場所の指定に反映されている
        found(&mut app, &[B]);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen(), ScreenId::Location));
        assert!(is_listed(&mut app, B) && !is_listed(&mut app, A));
    }
}

// T-1918
#[test]
fn the_question_about_another_location_is_not_disturbed() {
    for lang in LANGS {
        let asking = || {
            let mut app = selected_in_a(lang);
            press(&mut app, KeyCode::Esc);
            found(&mut app, &[A, B]);
            press(&mut app, KeyCode::Down);
            assert_eq!(chosen(&mut app), None, "確かめずに読み込んだ");
            assert_shows(&mut app, lang, TextId::SwitchSource);
            app
        };
        for drives in [&[] as &[&str], &[C, B, A]] {
            // 続けると、確かめた場所を読む
            let mut app = asking();
            found(&mut app, drives);
            assert_shows(&mut app, lang, TextId::SwitchSource);
            let effects = push_button(&mut app, lang, TextId::Continue);
            match load_effect(&effects) {
                Some(Source::WindowsDrive(path)) => assert_eq!(path, &PathBuf::from(B)),
                _ => panic!("確かめた場所を読まない"),
            }

            // 戻ると、選択は残る。画面は同じなので、調べ直さない
            let mut app = asking();
            found(&mut app, drives);
            let effects = push_button(&mut app, lang, TextId::Back);
            assert_eq!(finds(&effects), 0);
            assert!(matches!(app.screen(), ScreenId::Location));
            assert_eq!(selected(&app), [typical().le]);
        }
    }
}
