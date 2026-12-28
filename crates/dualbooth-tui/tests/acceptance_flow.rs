//! 入力、確認、書き込み、エラー、結果の流れ（QA 所有）。
//!
//! 期待値は brief.md と設計書（20261227-lazy-modal-ui）の §5.3、§5.5、§6 による。
//! `T-` と `C-` は前タスクから引き継いだもの、`N-` はこのタスクで足したもの。

mod acceptance_connect_support;
mod acceptance_support;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use acceptance_connect_support::*;
use acceptance_support::*;

// ---- 入力の指定 ----

// T-601
#[test]
fn each_method_loads_the_path_that_was_entered() {
    for method in 0..3 {
        let mut env = environment(vec![Elevator::Sandbox]);
        env.drives.clear();
        let config = Config {
            lang: Lang::Ja,
            color: ColorMode::Ansi16,
            sandbox: true,
        };
        let mut app = App::new(config, env);
        open_location(&mut app, method);
        // q は入力欄では文字として扱う
        assert!(!quits(&press(&mut app, KeyCode::Char('q'))));
        press(&mut app, KeyCode::Backspace);
        app.update(Event::Paste("/media/usb/日本語 name".to_owned()));
        let effects = press(&mut app, KeyCode::Enter);
        let path = match (method, load_effect(&effects)) {
            (0, Some(Source::WindowsDrive(path)))
            | (1, Some(Source::SystemHive(path)))
            | (2, Some(Source::RegFile(path))) => path,
            _ => panic!("方法 {method} の読み込みが始まらない"),
        };
        assert_eq!(path, Path::new("/media/usb/日本語 name"));
        assert!(matches!(app.screen(), ScreenId::Loading));
    }
}

// T-602
#[test]
fn detected_drive_can_be_chosen_without_typing() {
    let mut app = app(Lang::Ja);
    open_location(&mut app, 0);
    let effects = press(&mut app, KeyCode::Enter);
    match load_effect(&effects) {
        Some(Source::WindowsDrive(path)) => assert_eq!(path, Path::new("/mnt/windows")),
        _ => panic!("検出した C ドライブを読まない"),
    }
}

// ---- 選択 ----

// N-401（P-6 の「デバイスだけを処理する」を含む。T-603、T-604 の代わり）
#[test]
fn enter_opens_the_confirmation_of_the_focused_device_only() {
    let d = typical();
    for lang in LANGS {
        for device in [&d.classic[0], &d.classic[1], &d.le] {
            for button in [|| TextId::WriteOnly, || TextId::WriteAndRestart] {
                let mut app = app(lang);
                to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
                to_confirm(&mut app, device);
                // 要求が 1 台だけで、対象と一致することは start_writing が確かめる
                start_writing(&mut app, lang, button());
            }
        }
    }
}

// N-402: 複数選択の操作と表示がない
#[test]
fn space_and_r_do_nothing_in_the_list() {
    let d = typical();
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        focus_device(&mut app, &d.le);
        let before = screen_lines(&mut app, 80, 24);
        for code in [KeyCode::Char(' '), KeyCode::Char('r'), KeyCode::Esc] {
            assert!(press(&mut app, code).is_empty(), "{code:?}");
            assert_eq!(screen_lines(&mut app, 80, 24), before, "{code:?}");
        }
        let screen = before.join("\n");
        assert!(!screen.contains("[ ]") && !screen.contains("[x]") && !screen.contains("[-]"));
        assert!(!screen.contains("Space"));
    }
}

// T-605
#[test]
fn unwritable_devices_do_not_open_the_confirmation_and_tell_why() {
    let registry = FakeRegistry::unwritable();
    let source = loaded(&registry);
    let devices: Vec<(String, bool)> = source
        .adapters
        .iter()
        .flat_map(|a| &a.devices)
        .map(|d| (d.address.to_string(), d.is_writable()))
        .collect();
    assert!(devices.iter().any(|(_, w)| *w) && devices.iter().any(|(_, w)| !*w));
    let reasons = [
        TextId::ReasonKeyLength,
        TextId::ReasonMissing,
        TextId::ReasonAddressType,
        TextId::ReasonNotIdentity,
        TextId::ReasonEncSize,
    ];
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &registry, Some(bluez(&[])));
        for (device, is_writable) in &devices {
            let effects = open_device(&mut app, device);
            assert!(!runs_helper(&effects));
            if *is_writable {
                assert_eq!(app.modals(), [ScreenId::Confirm], "{device}");
                // 片側だけを書き込む理由も分かる
                assert!(contains_text(
                    &whole(&mut app),
                    text(lang, TextId::OnlyClassic)
                ));
                to_main(&mut app);
                continue;
            }
            assert_main(&app);
            assert_shows(&mut app, lang, TextId::CannotWriteDetail);
            // 知らせは次のキーで消える。理由は詳細に残る
            assert_row(&mut app, lang, device, Row::Unwritable);
            for width in [80, 120] {
                let detail = detail(&mut app, width);
                assert!(contains_text(&detail, text(lang, TextId::CannotWrite)));
                assert!(
                    reasons
                        .iter()
                        .any(|&id| contains_text(&detail, text(lang, id))),
                    "{device}: 理由がない: {detail}"
                );
            }
        }
    }
}

// T-606
#[test]
fn list_shows_kind_and_linux_status_but_not_other_values() {
    let devices = typical();
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(
            &mut app,
            &FakeRegistry::typical(),
            Some(bluez(&[&devices.classic[0]])),
        );
        let list = joined(&pane(&mut app, Pane::List, 120, 40));
        for id in [
            TextId::KindClassic,
            TextId::KindLe,
            TextId::StatusPaired,
            TextId::StatusNotPaired,
        ] {
            assert!(contains_text(&list, text(lang, id)), "{id:?}: {list}");
        }
        let screen = joined(&lines(&mut app, 120, 40));
        assert!(!screen.contains("CentralIRK") && !screen.contains("MasterIRK"));
    }
}

// T-607
#[test]
fn unknown_linux_status_and_missing_adapter_are_shown() {
    for lang in LANGS {
        let mut unknown = app(lang);
        to_devices(&mut unknown, &FakeRegistry::typical(), None);
        assert_shows(&mut unknown, lang, TextId::StatusUnknown);

        let mut missing = app(lang);
        let mut state = bluez(&[]);
        state.adapters.clear();
        to_devices(&mut missing, &FakeRegistry::typical(), Some(state));
        assert_shows(&mut missing, lang, TextId::AdapterMissing);
        // アダプターを外しているだけのことがあるので、書き込める
        to_confirm(&mut missing, &typical().le);
        assert!(has_button(&mut missing, lang, TextId::WriteOnly));
        let whole = whole(&mut missing);
        for id in [TextId::AdapterMissing, TextId::AdapterMissingEffect] {
            assert!(contains_text(&whole, text(lang, id)), "{id:?}");
        }
    }
}

// ---- 確認 ----

// T-811
#[test]
fn confirmation_of_a_replacement_tells_what_is_lost() {
    let device = typical().classic[0].clone();
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[&device])));
        to_confirm(&mut app, &device);
        for id in [
            TextId::ConfirmReplace,
            TextId::ChooseWorkingInWindows,
            TextId::RepairedInLinux,
            TextId::NeedsAuth,
            TextId::WillTrust,
            TextId::WillDisconnectAll,
        ] {
            assert_shows(&mut app, lang, id);
        }
        let effects = push_button(&mut app, lang, TextId::WriteAndRestart);
        let request = request(&effects);
        assert_eq!(request["action"], "write");
        assert_eq!(request["restart"], true);
        assert_eq!(request["devices"][0]["replace"], true);
        assert_eq!(request["devices"][0]["address"], device.as_str());
    }
}

// T-812
#[test]
fn confirmation_of_a_new_device_does_not_mention_replacement() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        to_confirm(&mut app, &device);
        assert_shows(&mut app, lang, TextId::ConfirmCreate);
        assert_shows(&mut app, lang, TextId::ChooseWorkingInWindows);
        assert_shows(&mut app, lang, TextId::NeedsAuth);
        assert_shows(&mut app, lang, TextId::WillDisconnectAll);
        assert_shows(&mut app, lang, TextId::WillTrust);
        assert_shows(&mut app, lang, TextId::KindLe);
        assert_hides(&mut app, lang, TextId::ConfirmReplace);
        assert_hides(&mut app, lang, TextId::ConfirmReplaceIfExists);
        assert_hides(&mut app, lang, TextId::RepairedInLinux);
        let effects = push_button(&mut app, lang, TextId::WriteOnly);
        let request = request(&effects);
        assert_eq!(request["restart"], false);
        assert_eq!(request["devices"][0]["replace"], false);
    }
}

// T-813
#[test]
fn unknown_status_is_sent_as_a_replacement() {
    let device = typical().le;
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &FakeRegistry::typical(), None);
    to_confirm(&mut app, &device);
    assert_shows(&mut app, Lang::Ja, TextId::ConfirmReplaceIfExists);
    let effects = push_button(&mut app, Lang::Ja, TextId::WriteAndRestart);
    assert_eq!(request(&effects)["devices"][0]["replace"], true);
}

// T-814
#[test]
fn confirmation_starts_on_the_safe_side() {
    let device = typical().le;
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[&device])));
    to_confirm(&mut app, &device);
    let effects = press(&mut app, KeyCode::Enter);
    assert!(!runs_helper(&effects), "初期選択は実行しない側");
    assert_main(&app);
    assert_eq!(focused(&app), Some(device));
}

// T-815
#[test]
fn keyboard_in_use_is_warned_about() {
    let device = typical().le;
    let other = typical().classic[0].clone();
    for lang in LANGS {
        for (target, is_target) in [(&device, true), (&other, false)] {
            let mut app = app(lang);
            start_loading(&mut app);
            app.update(Event::Loaded(Ok(loaded(&FakeRegistry::typical()))));
            app.update(Event::Bluez(Some(bluez(&[&device]))));
            app.update(Event::Keyboards(vec![BtKeyboard {
                name: "Example Keyboard".to_owned(),
                address: Some(addr(&device)),
            }]));
            to_confirm(&mut app, target);
            // 対象かどうかで文が分かれる。どちらも、入力できない時間が分かる（設計書 §5.7、§6.1）
            if is_target {
                assert_shows(&mut app, lang, TextId::KeyboardIsTarget);
            } else {
                assert_shows(&mut app, lang, TextId::KeyboardInUse);
                assert_shows_filled(
                    &mut app,
                    lang,
                    TextId::KeyboardNamed,
                    match lang {
                        Lang::Ja => "「Example Keyboard」",
                        Lang::En => "\"Example Keyboard\"",
                    },
                );
                assert_hides(&mut app, lang, TextId::KeyboardIsTarget);
            }
        }
    }
}

// T-816
#[test]
fn helper_path_that_others_can_replace_is_shown() {
    let mut env = environment(vec![Elevator::Sandbox]);
    env.untrusted_helper = Some(PathBuf::from("/home/example/bin/dualbooth-helper"));
    let config = Config {
        lang: Lang::Ja,
        color: ColorMode::Ansi16,
        sandbox: true,
    };
    let mut app = App::new(config, env);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    to_confirm(&mut app, &typical().le);
    let screen = joined(&lines(&mut app, 120, 40));
    assert!(screen.contains("/home/example/bin/dualbooth-helper"));
}

// T-1522
#[test]
fn without_systemd_only_manual_restart_is_offered() {
    let mut env = environment(vec![Elevator::Sandbox]);
    env.systemd = false;
    let config = Config {
        lang: Lang::Ja,
        color: ColorMode::Ansi16,
        sandbox: true,
    };
    let mut app = App::new(config, env);
    to_devices(&mut app, &FakeRegistry::typical(), None);
    to_confirm(&mut app, &typical().le);
    assert!(!has_button(&mut app, Lang::Ja, TextId::WriteAndRestart));
    assert_shows(&mut app, Lang::Ja, TextId::NoSystemd);
    let effects = push_button(&mut app, Lang::Ja, TextId::WriteOnly);
    assert_eq!(request(&effects)["restart"], false);
}

// ---- 鮮度の警告 ----

fn stale(reason: StaleReason) -> Loaded {
    let mut loaded = loaded(&FakeRegistry::typical());
    loaded.stale = vec![reason];
    loaded
}

// T-1013
#[test]
fn stale_warning_tells_the_reason_and_lets_the_user_choose() {
    let cases = [
        (
            (|| StaleReason::LogsMissing) as fn() -> StaleReason,
            (|| TextId::StaleLogsMissing) as fn() -> TextId,
        ),
        (
            || StaleReason::LogsIncomplete,
            || TextId::StaleLogsIncomplete,
        ),
        (
            || StaleReason::LogFormatUnsupported,
            || TextId::StaleLogFormat,
        ),
        (|| StaleReason::Hibernated, || TextId::StaleHibernated),
        (
            || StaleReason::HibernationUnknown,
            || TextId::StaleHibernationUnknown,
        ),
    ];
    for lang in LANGS {
        for (reason, id) in cases {
            // 続ける
            let mut going = app(lang);
            start_loading(&mut going);
            deliver(&mut going, stale(reason()), Some(bluez(&[])));
            assert!(matches!(going.screen(), ScreenId::Stale));
            assert_shows(&mut going, lang, id());
            assert_shows(&mut going, lang, TextId::FullShutdown);
            assert_eq!(focused_button(&mut going), text(lang, TextId::Back));
            // 選ぶまで、一覧は変わらない
            assert_eq!(going.focused(), None);
            push_button(&mut going, lang, TextId::Continue);
            assert_main(&going);
            assert!(going.focused().is_some());

            // 戻る
            let mut back = app(lang);
            start_loading(&mut back);
            deliver(&mut back, stale(reason()), Some(bluez(&[])));
            push_button(&mut back, lang, TextId::Back);
            assert_eq!(back.modals(), [ScreenId::Source, ScreenId::Location]);
            to_main(&mut back);
            assert_eq!(back.focused(), None, "捨てた内容が一覧に出ている");
        }
    }
}

// ---- 読み込みの失敗 ----

// T-1209
#[test]
fn load_errors_tell_the_cause_and_can_be_retried() {
    let path = || PathBuf::from("/mnt/windows");
    let cases = [
        (LoadError::NotFound(path()), TextId::ErrNotFound),
        (LoadError::PermissionDenied(path()), TextId::ErrPermission),
        (
            LoadError::NotAWindowsDrive(path()),
            TextId::ErrNotAWindowsDrive,
        ),
        (LoadError::NotAHive, TextId::ErrNotAHive),
        (LoadError::NotARegFile, TextId::ErrNotARegFile),
        (LoadError::Corrupt, TextId::ErrCorrupt),
        (LoadError::TooLarge, TextId::ErrTooLarge),
        (LoadError::NoControlSet, TextId::ErrControlSet),
        (LoadError::AmbiguousControlSet, TextId::ErrControlSet),
        (LoadError::NoBluetoothKeys, TextId::ErrNoKeys),
    ];
    for (error, id) in cases {
        let mut app = app(Lang::Ja);
        start_loading(&mut app);
        app.update(Event::Loaded(Err(error)));
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_shows(&mut app, Lang::Ja, id);

        // Enter で同じ入力を読み直せる
        let effects = press(&mut app, KeyCode::Enter);
        match load_effect(&effects) {
            Some(Source::WindowsDrive(path)) => assert_eq!(path, Path::new("/mnt/windows")),
            _ => panic!("やり直せない"),
        }
        // 直っていれば先へ進める
        deliver(&mut app, loaded(&FakeRegistry::typical()), Some(bluez(&[])));
        assert_main(&app);
    }
}

// T-1210
#[test]
fn error_screen_goes_back_with_the_entered_path_kept() {
    let mut app = app(Lang::Ja);
    open_location(&mut app, 1);
    app.update(Event::Paste("/media/usb/SYSTEM.hiv".to_owned()));
    press(&mut app, KeyCode::Enter);
    app.update(Event::Loaded(Err(LoadError::Io(
        PathBuf::from("/media/usb/SYSTEM.hiv"),
        ErrorKind::Other,
    ))));
    assert!(matches!(app.screen(), ScreenId::Error));
    assert_shows(&mut app, Lang::Ja, TextId::ErrIo);
    let screen = joined(&lines(&mut app, 120, 40));
    assert!(screen.contains("/media/usb/SYSTEM.hiv"), "対象のパスを示す");
    let effects = press(&mut app, KeyCode::Esc);
    assert!(!quits(&effects));
    assert!(matches!(app.screen(), ScreenId::Location));
    let screen = joined(&lines(&mut app, 120, 40));
    assert!(
        screen.contains("/media/usb/SYSTEM.hiv"),
        "入力したパスが消えた"
    );
}

// ---- 補助コマンドの失敗 ----

/// BLE の 1 台で［書き込んで再起動］を押したところまで。
fn launched(lang: Lang, elevators: Vec<Elevator>) -> (App, Value) {
    let mut app = app_with(lang, ColorMode::Ansi16, elevators);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    to_confirm(&mut app, &typical().le);
    let effects = push_button(&mut app, lang, TextId::WriteAndRestart);
    assert_eq!(app.modals(), [ScreenId::Confirm, ScreenId::Writing]);
    (app, request(&effects))
}

/// エラーから Esc で、同じデバイスの確認へ戻れること。結果は残らない。
#[track_caller]
fn assert_esc_returns_to_confirm(app: &mut App, lang: Lang) {
    let device = typical().le;
    assert_eq!(app.modals(), [ScreenId::Confirm, ScreenId::Error]);
    assert_eq!(target(app).as_deref(), Some(device.as_str()));
    press(app, KeyCode::Esc);
    assert_eq!(app.modals(), [ScreenId::Confirm]);
    assert_eq!(target(app).as_deref(), Some(device.as_str()));
    to_main(app);
    assert_row(app, lang, &device, Row::Experimental);
}

// T-1211, C-3
#[test]
fn cancelled_authentication_returns_to_the_same_confirmation() {
    for lang in LANGS {
        let (mut app, first) = launched(lang, vec![Elevator::Pkexec, Elevator::Sudo]);
        helper_exits(&mut app, 126, false, false);
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_shows(&mut app, lang, TextId::ErrAuthCancelled);
        assert_shows(&mut app, lang, TextId::ChooseElevator);
        // Enter で同じ手段をもう一度試す
        let effects = press(&mut app, KeyCode::Enter);
        assert_eq!(request(&effects), first);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::RunHelper {
                elevator: Elevator::Pkexec,
                ..
            }
        )));
        helper_exits(&mut app, 126, false, false);
        assert_esc_returns_to_confirm(&mut app, lang);
    }
}

// T-1212
#[test]
fn failed_authentication_can_be_retried_or_use_another_elevator() {
    for lang in LANGS {
        let (mut app, first) = launched(lang, vec![Elevator::Pkexec, Elevator::Sudo]);
        helper_exits(&mut app, 127, false, false);
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_shows(&mut app, lang, TextId::ErrAuthFailed);
        assert_shows(&mut app, lang, TextId::ChooseElevator);
        let effects = press(&mut app, KeyCode::Enter);
        assert_eq!(request(&effects), first, "同じ内容でやり直す");

        helper_exits(&mut app, 127, false, false);
        push_button(&mut app, lang, TextId::ChooseElevator);
        let effects = push_button(&mut app, lang, TextId::Retry);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::RunHelper {
                elevator: Elevator::Sudo,
                ..
            }
        )));
    }
}

// T-1213
#[test]
fn elevators_are_used_in_the_given_order() {
    for (elevators, sandbox) in [
        (vec![Elevator::Pkexec, Elevator::Sudo], false),
        (vec![Elevator::Sandbox], true),
    ] {
        let mut app = app_with(Lang::Ja, ColorMode::Ansi16, elevators);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        to_confirm(&mut app, &typical().le);
        let effects = push_button(&mut app, Lang::Ja, TextId::WriteAndRestart);
        let elevator = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::RunHelper { elevator, .. } => Some(elevator),
                _ => None,
            })
            .unwrap();
        if sandbox {
            assert!(
                matches!(elevator, Elevator::Sandbox),
                "sandbox で昇格してはいけない"
            );
        } else {
            assert!(matches!(elevator, Elevator::Pkexec));
        }
    }
}

// T-1214
#[test]
fn helper_of_another_version_is_refused() {
    for lang in LANGS {
        let (mut app, _) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 2}));
        helper_exits(&mut app, 1, true, false);
        assert_shows(&mut app, lang, TextId::ErrHelperVersion);
        assert_esc_returns_to_confirm(&mut app, lang);
    }
}

// T-1215
#[test]
fn helper_that_dies_midway_is_reported_as_unknown_progress() {
    let device = typical().le;
    for lang in LANGS {
        let (mut app, _) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, json!({"event": "stage", "name": "writing"}));
        let died = Event::HelperExited {
            code: None,
            ready_seen: true,
            done_seen: false,
        };
        app.update(died.clone());
        // 書けた可能性があるので、エラーではなく結果として残す（設計書 §5.1）
        assert_eq!(app.modals(), [ScreenId::Result]);
        assert_shows(&mut app, lang, TextId::ErrHelperDied);
        assert_shows(&mut app, lang, TextId::ServiceUnknown);
        let screen = whole(&mut app);
        assert!(screen.contains("systemctl"), "状態を確かめるコマンドを示す");
        assert!(contains_text(&screen, text(lang, TextId::HintDied)));
        assert!(has_button(&mut app, lang, TextId::RestartNow));
        assert!(has_button(&mut app, lang, TextId::Retry));
        to_main(&mut app);
        assert_row(&mut app, lang, &device, Row::NeedsRestart);
        to_result(&mut app, &device);
        assert_shows(&mut app, lang, TextId::ErrHelperDied);
        assert!(quits(&ctrl_c(&mut app)));

        // 段階を 1 つも知らせずに終わったら、再起動は要らない
        let (mut app, _) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        app.update(died);
        assert_eq!(app.modals(), [ScreenId::Result]);
        assert_shows(&mut app, lang, TextId::ErrHelperDied);
        assert!(!has_button(&mut app, lang, TextId::RestartNow));
        assert!(has_button(&mut app, lang, TextId::Retry));
        to_main(&mut app);
        assert_row(&mut app, lang, &device, Row::Unknown);
    }
}

// T-1216
#[test]
fn failed_preparation_and_rejection_are_explained() {
    for lang in LANGS {
        let (mut app, first) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(
            &mut app,
            json!({"event": "prepare_failed", "code": "no_space"}),
        );
        helper_exits(&mut app, 1, true, false);
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_shows(&mut app, lang, TextId::ErrPrepare);
        assert!(!joined(&lines(&mut app, 120, 40)).contains("no_space"));
        assert_eq!(target(&app), Some(typical().le));
        let effects = press(&mut app, KeyCode::Enter);
        assert_eq!(request(&effects), first);

        for code in [
            "unsafe_path",
            "bad_json",
            "bad_value",
            "duplicate",
            "too_large",
        ] {
            let (mut app, _) = launched(lang, vec![Elevator::Sandbox]);
            helper(&mut app, json!({"event": "ready", "version": 1}));
            helper(&mut app, json!({"event": "rejected", "code": code}));
            helper_exits(&mut app, 1, true, false);
            assert!(matches!(app.screen(), ScreenId::Error));
            let id = if code == "unsafe_path" {
                TextId::ErrUnsafePath
            } else {
                TextId::ErrRejected
            };
            assert_shows(&mut app, lang, id);
            assert!(!joined(&lines(&mut app, 120, 40)).contains(code));
            assert_esc_returns_to_confirm(&mut app, lang);
        }
    }
}

// C-6
#[test]
fn busy_helper_returns_to_confirmation() {
    for lang in LANGS {
        let (mut app, _) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, json!({"event": "busy"}));
        helper_exits(&mut app, 1, true, false);
        assert_shows(&mut app, lang, TextId::ErrBusy);
        assert_esc_returns_to_confirm(&mut app, lang);
    }
}

/// 書き込み中のどのキーでも、閉じず、何も始まらず、理由が出ること。
#[track_caller]
fn assert_cannot_be_left(app: &mut App, lang: Lang, below: &[ScreenId]) {
    for code in [
        KeyCode::Char('q'),
        KeyCode::Char('q'),
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Char('?'),
        KeyCode::Char('o'),
        KeyCode::Down,
    ] {
        assert!(press(app, code).is_empty(), "{code:?}");
        let modals = app.modals();
        assert_eq!(modals[..modals.len() - 1], *below, "{code:?}");
        assert!(matches!(app.screen(), ScreenId::Writing), "{code:?}");
        let shown = joined(&footer(app, 80, 24));
        assert!(contains_text(&shown, text(lang, TextId::WritingNoInput)));
    }
    assert!(ctrl_c(app).is_empty());
    assert!(matches!(app.screen(), ScreenId::Writing));
}

// T-1401、N-901
#[test]
fn writing_cannot_be_left_until_the_service_result_arrives() {
    for lang in LANGS {
        let (mut app, _) = launched(lang, vec![Elevator::Sandbox]);
        // 認証待ちの間から
        assert_cannot_be_left(&mut app, lang, &[ScreenId::Confirm]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        assert_cannot_be_left(&mut app, lang, &[ScreenId::Confirm]);
        for name in ["stopping", "writing", "starting"] {
            helper(&mut app, json!({"event": "stage", "name": name}));
            assert_cannot_be_left(&mut app, lang, &[ScreenId::Confirm]);
        }
        helper(&mut app, created(&id(&typical().le)));
        assert_cannot_be_left(&mut app, lang, &[ScreenId::Confirm]);
        // 結果が返れば、後処理の間でも閉じられる
        helper(&mut app, service("restarted"));
        assert_eq!(app.modals(), [ScreenId::Result]);
        press(&mut app, KeyCode::Esc);
        assert_main(&app);
    }
}

// N-1704: 書き込み中は、Vim 系のキーでも閉じず、理由が出る
#[test]
fn aliases_do_nothing_while_writing() {
    for lang in LANGS {
        let (mut app, _) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, json!({"event": "stage", "name": "writing"}));
        let modals = app.modals();
        let modal = lines(&mut app, 80, 24);
        for (alias, _) in ALIASES {
            assert!(app.update(Event::Key(alias)).is_empty(), "{alias:?}");
            assert_eq!(app.modals(), modals, "{alias:?}");
            assert_eq!(lines(&mut app, 80, 24), modal, "{alias:?}");
            let shown = joined(&footer(&mut app, 80, 24));
            assert!(contains_text(&shown, text(lang, TextId::WritingNoInput)));
        }
    }
}

// T-1402（終わっていない操作がないとき。あるときは C-15）
#[test]
fn every_other_screen_can_be_quit() {
    let d = typical();
    let q = KeyCode::Char('q');
    for (name, mut app) in states(Lang::Ja, ColorMode::Ansi16) {
        if matches!(app.screen(), ScreenId::Writing) {
            continue;
        }
        assert!(quits(&ctrl_c(&mut app)), "{name}: Ctrl+C で終了しない");
    }
    let mut location = app(Lang::Ja);
    open_location(&mut location, 0);
    assert!(quits(&press(&mut location, q)), "候補の上では文字でない");
    let mut loading = app(Lang::Ja);
    start_loading(&mut loading);
    assert!(quits(&press(&mut loading, q)));
    let mut source = app(Lang::Ja);
    assert!(quits(&press(&mut source, q)));
    let listed = || {
        let mut app = app(Lang::Ja);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        app
    };
    assert!(quits(&press(&mut listed(), q)));
    let mut confirm = listed();
    to_confirm(&mut confirm, &d.le);
    assert!(quits(&press(&mut confirm, q)));
    let mut guide = listed();
    press(&mut guide, KeyCode::Char('?'));
    assert!(quits(&press(&mut guide, q)));
}

// ---- 進行と結果 ----

/// `device` の書き込みを `button` で始めたところまで。`paired` は登録済みのデバイス。
fn writing_one(lang: Lang, device: &str, button: TextId, paired: &[&str]) -> App {
    let mut app = app(lang);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(paired)));
    to_confirm(&mut app, device);
    start_writing(&mut app, lang, button);
    app
}

// N-501: 1 つのモーダルの中で、認証から最初の接続まで進む
#[test]
fn one_modal_leads_from_writing_to_the_first_connection() {
    let device = typical().classic[0].clone();
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        to_confirm(&mut app, &device);
        push_button(&mut app, lang, TextId::WriteAndRestart);
        let steps = [
            TextId::StepAuth,
            TextId::StageStop,
            TextId::StageWrite,
            TextId::StageStart,
            TextId::StepConnect,
        ];
        // 段階の一覧の、`current` 番目だけが実行中で、その前は完了、後は待機中
        let assert_steps = |app: &mut App, current: usize| {
            let lines = lines(app, 80, 24);
            for (index, step) in steps.into_iter().enumerate() {
                let state = match index.cmp(&current) {
                    std::cmp::Ordering::Less => TextId::StageDone,
                    std::cmp::Ordering::Equal => TextId::StageRunning,
                    std::cmp::Ordering::Greater => TextId::StageWaiting,
                };
                let row = joined(&[text(lang, step), text(lang, state)]);
                assert!(
                    lines.iter().any(|line| joined(&[line]).contains(&row)),
                    "段階 {current}: 「{row}」がない:\n{}",
                    lines.join("\n")
                );
            }
        };
        assert_steps(&mut app, 0);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        for (index, name) in ["stopping", "writing", "starting"].into_iter().enumerate() {
            helper(&mut app, json!({"event": "stage", "name": name}));
            assert_steps(&mut app, index + 1);
        }
        send(
            &mut app,
            vec![created(&id(&device)), service("restarted"), power("ok")],
        );
        assert_eq!(app.modals(), [ScreenId::Result]);
        assert_eq!(target(&app).as_deref(), Some(device.as_str()));
        let session = connects(&complete(&mut app), &device);
        report(&mut app, session, &id(&device), ConnectState::Connecting);
        assert_steps(&mut app, 4);
        assert_eq!(app.modals(), [ScreenId::Result]);
        report(&mut app, session, &id(&device), ConnectState::Connected);
        finish_connecting(&mut app, session);
        assert_eq!(app.modals(), [ScreenId::Result]);
        assert_shows(&mut app, lang, TextId::ServiceRestarted);
        assert_shows(&mut app, lang, TextId::ResultCreated);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
    }
}

// T-817
#[test]
fn result_shows_the_backup_and_how_to_restore() {
    let device = typical().le;
    let script = "/var/lib/dualbooth/backups/20261224T000000Z/restore.sh";
    for lang in LANGS {
        for services in ["kept", "dropped_invalid"] {
            let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[&device]);
            helper(&mut app, replaced_event(&device, services));
            helper(&mut app, json!({"event": "restore", "script": script}));
            helper(&mut app, service("restarted"));
            assert!(matches!(app.screen(), ScreenId::Result));
            helper(&mut app, power("ok"));
            finish(&mut app);
            for id in [TextId::BackupAt, TextId::RestoreWith] {
                assert_shows(&mut app, lang, id);
            }
            if services == "kept" {
                assert_shows(&mut app, lang, TextId::ServiceRestarted);
                assert_hides(&mut app, lang, TextId::ServicesNotKept);
            } else {
                assert_shows(&mut app, lang, TextId::ServicesNotKept);
                assert_shows(&mut app, lang, TextId::FirstConnect);
            }
            // 戻すコマンドは 80 桁でも 1 行で読める
            for (width, height) in SIZES {
                assert!(
                    lines(&mut app, width, height)
                        .iter()
                        .any(|line| line.contains(&format!("sh {script}"))),
                    "{width} 桁で restore.sh のコマンドが 1 行に出ていない"
                );
            }
        }
    }
}

// T-1523
#[test]
fn results_of_the_service_are_explained() {
    let device = typical().le;
    let command = "systemctlrestartbluetooth";
    for lang in LANGS {
        // 再起動しない
        let mut app = writing_one(lang, &device, TextId::WriteOnly, &[]);
        send(&mut app, vec![created(&id(&device)), service("skipped")]);
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::ServiceSkipped);
        assert_shows(&mut app, lang, TextId::RestartManually);
        assert!(has_button(&mut app, lang, TextId::RestartNow));
        let whole_text = whole(&mut app);
        assert!(whole_text.contains(command));
        assert!(contains_text(
            &whole_text,
            text(lang, TextId::RestartNowNote)
        ));

        // 停止の失敗。何も書いていない
        let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[]);
        helper(&mut app, service("stop_failed"));
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::ServiceStopFailed);
        assert_shows(&mut app, lang, TextId::ResultFailed);
        assert!(whole(&mut app).contains(command));

        // 起動の失敗。予約の有無で案内が変わる
        for scheduled in [true, false] {
            let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[]);
            helper(&mut app, created(&id(&device)));
            helper(
                &mut app,
                json!({"event": "service", "result": "start_failed", "retry_scheduled": scheduled}),
            );
            finish(&mut app);
            assert_shows(&mut app, lang, TextId::ServiceStartFailed);
            assert!(whole(&mut app).contains(command));
            if scheduled {
                assert_shows(&mut app, lang, TextId::StartRetryScheduled);
            } else {
                assert_hides(&mut app, lang, TextId::StartRetryScheduled);
            }
        }
    }
}

/// 書き込みとサービスの起動が済み、再接続を試している（`done` はまだ）ところまで。
fn reconnecting(lang: Lang) -> App {
    let device = typical().le;
    let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[&device]);
    send(
        &mut app,
        vec![
            replaced_event(&device, "kept"),
            service("restarted"),
            power("ok"),
            reconnect(&device, "trying"),
        ],
    );
    assert_eq!(app.modals(), [ScreenId::Result]);
    app
}

// T-1524
#[test]
fn reconnection_progress_is_updated_on_the_result() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = reconnecting(lang);
        assert!(contains_text(
            &whole(&mut app),
            text(lang, TextId::Reconnecting)
        ));
        // done までは次の補助コマンドを起動できない
        for button in [TextId::RestartNow, TextId::Retry, TextId::WriteAgain] {
            assert!(!has_button(&mut app, lang, button), "{button:?}");
        }
        assert!(!runs_helper(&press(&mut app, KeyCode::Enter)));
        // 閉じても続き、一覧の Enter で戻れる
        assert_main(&app);
        assert_row(&mut app, lang, &device, Row::Finishing);
        to_result(&mut app, &device);
        helper(&mut app, reconnect(&device, "failed"));
        assert!(contains_text(
            &whole(&mut app),
            text(lang, TextId::WakeDevice)
        ));
        helper(&mut app, reconnect(&device, "connected"));
        assert!(contains_text(
            &whole(&mut app),
            text(lang, TextId::Reconnected)
        ));
        assert!(!has_button(&mut app, lang, TextId::WriteAgain));
        finish(&mut app);
        assert!(has_button(&mut app, lang, TextId::WriteAgain));
        assert!(quits(&press(&mut app, KeyCode::Char('q'))));

        // 終了は done の前でもできる
        assert!(quits(&press(&mut reconnecting(lang), KeyCode::Char('q'))));

        // 再起動しなかった場合の［サービスを再起動］も、done の後にだけ出る
        let mut app = writing_one(lang, &device, TextId::WriteOnly, &[]);
        send(&mut app, vec![created(&id(&device)), service("skipped")]);
        assert!(!has_button(&mut app, lang, TextId::RestartNow));
        finish(&mut app);
        assert!(has_button(&mut app, lang, TextId::RestartNow));
    }
}

// T-1526、K-8: 後処理の間は、押すとエラーになるボタンを出さない
#[test]
fn another_device_can_be_written_only_after_the_helper_is_done() {
    let d = typical();
    for lang in LANGS {
        let mut app = reconnecting(lang);
        to_main(&mut app);
        to_confirm(&mut app, &d.classic[0]);
        for button in [TextId::WriteAndRestart, TextId::WriteOnly] {
            assert!(!has_button(&mut app, lang, button), "{button:?}");
        }
        assert_shows_filled(&mut app, lang, TextId::ConfirmWaits, &name_of(&d.le));
        assert_eq!(focused_button(&mut app), text(lang, TextId::Back));

        finish(&mut app);
        assert_eq!(app.modals(), [ScreenId::Confirm]);
        for button in [TextId::WriteAndRestart, TextId::WriteOnly] {
            assert!(has_button(&mut app, lang, button), "{button:?}");
        }
        assert_hides(&mut app, lang, TextId::ConfirmWaits);
        // 現れた直後の Enter で、書き込みが始まらない
        assert_eq!(focused_button(&mut app), text(lang, TextId::Back));
        start_writing(&mut app, lang, TextId::WriteAndRestart);
    }
}

// T-1525
#[test]
fn power_that_does_not_return_is_reported() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[]);
        send(
            &mut app,
            vec![
                created(&id(&device)),
                service("restarted"),
                power("timeout"),
            ],
        );
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
    }
}

// ---- やり直しと書き込み直し ----

// N-1101（C-4、C-9、C-10 の代わり）: 失敗した 1 台だけを、確認からやり直す
#[test]
fn a_device_that_was_not_written_can_be_retried_through_the_confirmation() {
    let d = typical();
    for lang in LANGS {
        // 先に別の 1 台を済ませておく。やり直しの対象に混ざらない
        let mut app = writing_one(lang, &d.classic[0], TextId::WriteAndRestart, &[]);
        send(
            &mut app,
            vec![
                created(&id(&d.classic[0])),
                service("restarted"),
                power("ok"),
            ],
        );
        let session = connects(&complete(&mut app), &d.classic[0]);
        end_with(&mut app, session, &d.classic[0], ConnectState::Connected);
        assert!(!has_button(&mut app, lang, TextId::Retry));
        assert!(has_button(&mut app, lang, TextId::WriteAgain));

        write(&mut app, lang, &d.le, TextId::WriteAndRestart);
        send(&mut app, vec![failed(&id(&d.le)), service("restarted")]);
        assert!(!has_button(&mut app, lang, TextId::Retry), "done の前");
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::ResultFailed);
        assert!(!has_button(&mut app, lang, TextId::WriteAgain));
        let effects = push_button(&mut app, lang, TextId::Retry);
        assert!(!runs_helper(&effects), "確認を通らずに書き込んだ");
        assert_eq!(app.modals(), [ScreenId::Result, ScreenId::Confirm]);
        assert_eq!(target(&app).as_deref(), Some(d.le.as_str()));
        assert_shows(&mut app, lang, TextId::ConfirmCreate);
        // 確認をやめれば、結果へ戻る
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.modals(), [ScreenId::Result]);
        to_main(&mut app);
        assert_row(&mut app, lang, &d.le, Row::NotWritten);
        assert_row(&mut app, lang, &d.classic[0], Row::Done);
        to_result(&mut app, &d.le);
        push_button(&mut app, lang, TextId::Retry);
        let request = start_writing(&mut app, lang, TextId::WriteAndRestart);
        assert_eq!(request["devices"][0]["replace"], false);
    }
}

// N-1101: 停止に失敗し、デバイスの結果が届かなかったとき
#[test]
fn a_device_without_a_result_is_treated_as_not_written() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[]);
        helper(&mut app, service("stop_failed"));
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::ResultFailed);
        push_button(&mut app, lang, TextId::Retry);
        assert!(matches!(app.screen(), ScreenId::Confirm));
        assert_eq!(target(&app), Some(device.clone()));
    }
}

// N-1102: 書き直しに失敗しても、前に書いた設定と、戻すコマンドは残る
#[test]
fn a_failed_rewrite_keeps_what_was_written_before() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[&device]);
        send(
            &mut app,
            vec![
                replaced(&id(&device), "kept", "20261227T000000Z"),
                restore("20261227T000000Z"),
                service("restarted"),
                power("ok"),
            ],
        );
        finish(&mut app);
        write(&mut app, lang, &device, TextId::WriteAndRestart);
        send(&mut app, vec![failed(&id(&device)), service("restarted")]);
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::ResultFailed);
        let whole = whole(&mut app);
        assert!(contains_text(
            &whole,
            text(lang, TextId::ResultStillWritten)
        ));
        assert!(whole.contains(&format!("sh{BACKUPS}/20261227T000000Z/restore.sh")));
        assert!(has_button(&mut app, lang, TextId::Retry));
    }
}

// C-5
#[test]
fn restarting_later_keeps_the_result_of_writing() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = writing_one(lang, &device, TextId::WriteOnly, &[&device]);
        send(
            &mut app,
            vec![replaced_event(&device, "kept"), service("skipped")],
        );
        finish(&mut app);
        let effects = push_button(&mut app, lang, TextId::RestartNow);
        assert_eq!(
            request(&effects),
            json!({"version": 1, "action": "restart"})
        );
        assert_eq!(app.modals(), [ScreenId::Result, ScreenId::Writing]);
        assert_cannot_be_left(&mut app, lang, &[ScreenId::Result]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, service("restarted"));
        assert_eq!(app.modals(), [ScreenId::Result]);
        finish(&mut app);
        assert_eq!(target(&app).as_deref(), Some(device.as_str()));
        assert_shows(&mut app, lang, TextId::ServiceRestarted);
        assert_shows(&mut app, lang, TextId::BackupAt);
        assert_shows(&mut app, lang, TextId::ResultReplaced);
    }
}

// N-1103: 再起動だけの実行で、停止の確認ができなかったとき
#[test]
fn a_restart_that_could_not_confirm_the_stop_is_told_apart() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = writing_one(lang, &device, TextId::WriteOnly, &[&device]);
        send(
            &mut app,
            vec![replaced_event(&device, "kept"), service("skipped")],
        );
        finish(&mut app);
        push_button(&mut app, lang, TextId::RestartNow);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, service("stop_failed"));
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::ServiceStopFailedOnly);
        assert_hides(&mut app, lang, TextId::ServiceStopFailed);
        assert_shows(&mut app, lang, TextId::ResultReplaced);
        assert!(!has_button(&mut app, lang, TextId::RestartNow));
    }
}

// C-7
#[test]
fn already_registered_device_is_confirmed_again_as_a_replacement() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = writing_one(lang, &device, TextId::WriteAndRestart, &[]);
        send(
            &mut app,
            vec![
                device_event(&device, "already_exists"),
                service("restarted"),
            ],
        );
        finish(&mut app);
        assert!(matches!(app.screen(), ScreenId::Result));
        assert_shows(&mut app, lang, TextId::ResultAlreadyExists);
        push_button(&mut app, lang, TextId::Retry);
        assert!(matches!(app.screen(), ScreenId::Confirm));
        assert_shows(&mut app, lang, TextId::ConfirmReplace);
        let request = start_writing(&mut app, lang, TextId::WriteAndRestart);
        assert_eq!(request["devices"][0]["replace"], true);
    }
}

// C-8（全種類のモーダルは acceptance_modal.rs の K-10、K-11）
#[test]
fn resizing_and_guide_keep_the_focus() {
    let device = typical().le;
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    focus_device(&mut app, &device);
    for (width, height) in [(79, 24), (80, 23), (1, 1)] {
        app.update(Event::Resize(width, height));
        assert!(matches!(app.screen(), ScreenId::TooSmall));
        app.update(Event::Resize(80, 24));
        assert_main(&app);
        assert_eq!(focused(&app), Some(device.clone()));
    }
    press(&mut app, KeyCode::Char('?'));
    assert!(matches!(app.screen(), ScreenId::Guide));
    press(&mut app, KeyCode::Esc);
    assert_main(&app);
    assert_eq!(focused(&app), Some(device));
}

// ---- 起動 ----

// T-1113
#[test]
fn invalid_sandbox_never_falls_back_to_the_real_machine() {
    let dir = Sandbox::new();
    let missing = dir.path().join("missing");
    let file = dir.path().join("file");
    fs::write(&file, "").unwrap();
    for (lang, locale) in [(Lang::Ja, "ja_JP.UTF-8"), (Lang::En, "en_US.UTF-8")] {
        for value in [Path::new(""), &missing, &file] {
            let mut child = Command::new(env!("CARGO_BIN_EXE_dualbooth-tui"))
                .env("DUALBOOTH_SANDBOX", value)
                .env("LC_ALL", locale)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let start = Instant::now();
            while child.try_wait().unwrap().is_none() {
                if start.elapsed() > Duration::from_secs(10) {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("{value:?} で起動し続けている");
                }
                thread::sleep(Duration::from_millis(10));
            }
            let output = child.wait_with_output().unwrap();
            assert_eq!(output.status.code(), Some(64), "{value:?}");
            assert!(output.stdout.is_empty(), "画面を切り替えてはいけない");
            let stderr = joined(&[String::from_utf8_lossy(&output.stderr)]);
            assert!(contains_text(&stderr, text(lang, TextId::ErrSandboxDir)));
            assert!(stderr.contains(&joined(&[value.to_string_lossy()])));
        }
    }
    assert!(!missing.exists(), "ディレクトリを自動で作らない");
}
