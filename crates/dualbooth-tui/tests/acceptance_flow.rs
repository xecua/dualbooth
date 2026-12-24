//! AC-6、AC-8、AC-10、AC-12、AC-15 の画面の流れ（QA 所有）。期待値は brief.md と設計書 §5.5、§6 による。

mod acceptance_support;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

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

// T-603
#[test]
fn nothing_is_selected_at_first_and_zero_cannot_proceed() {
    for lang in LANGS {
        let mut app = app(lang);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        assert!(selected(&app).is_empty());
        let effects = press(&mut app, KeyCode::Enter);
        assert!(!runs_helper(&effects));
        assert!(matches!(app.screen(), ScreenId::Devices));
        assert_shows(&mut app, lang, TextId::NothingSelected);
    }
}

// T-604
#[test]
fn any_combination_can_be_selected() {
    let devices = typical();
    let all = [&devices.classic[0], &devices.classic[1], &devices.le];
    for mask in 1..8usize {
        let mut app = app(Lang::Ja);
        to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
        let mut chosen: Vec<String> = (0..3)
            .filter(|bit| mask & (1 << bit) != 0)
            .map(|bit| all[bit].clone())
            .collect();
        for device in &chosen {
            select(&mut app, device);
        }
        chosen.sort();
        assert_eq!(selected(&app), chosen);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen(), ScreenId::Confirm));
        let effects = push_button(&mut app, Lang::Ja, TextId::WriteOnly);
        let mut written: Vec<String> = request(&effects)["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["address"].as_str().unwrap().to_owned())
            .collect();
        written.sort();
        assert_eq!(written, chosen, "選んだものだけを書き込む");
    }
}

// T-605
#[test]
fn unwritable_devices_cannot_be_selected() {
    let registry = FakeRegistry::unwritable();
    let loaded = loaded(&registry);
    let writable: Vec<String> = loaded
        .adapters
        .iter()
        .flat_map(|a| &a.devices)
        .filter(|d| d.is_writable())
        .map(|d| d.address.to_string())
        .collect();
    let total: usize = loaded.adapters.iter().map(|a| a.devices.len()).sum();
    assert!(!writable.is_empty() && writable.len() < total);

    let mut app = app(Lang::Ja);
    start_loading(&mut app);
    deliver(&mut app, loaded, Some(bluez(&[])));
    assert!(
        lines(&mut app, 120, 40)
            .iter()
            .any(|line| line.contains("[-]"))
    );
    for _ in 0..total * 2 {
        press(&mut app, KeyCode::Char(' '));
        assert!(selected(&app).iter().all(|d| writable.contains(d)));
        press(&mut app, KeyCode::Down);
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
        assert_shows(&mut app, lang, TextId::KindClassic);
        assert_shows(&mut app, lang, TextId::KindLe);
        assert_shows(&mut app, lang, TextId::StatusPaired);
        assert_shows(&mut app, lang, TextId::StatusNotPaired);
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
        // アダプターを外しているだけのことがあるので、選べる
        select(&mut missing, &typical().le);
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
        to_confirm(&mut app, &[&device]);
        for id in [
            TextId::WillReplace,
            TextId::ReplaceLoses,
            TextId::KeepsServices,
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
        to_confirm(&mut app, &[&device]);
        assert_shows(&mut app, lang, TextId::WillCreate);
        assert_shows(&mut app, lang, TextId::WillTrust);
        assert_shows(&mut app, lang, TextId::KindLe);
        assert_hides(&mut app, lang, TextId::ReplaceLoses);
        assert_hides(&mut app, lang, TextId::KeepsServices);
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
    to_confirm(&mut app, &[&device]);
    let effects = push_button(&mut app, Lang::Ja, TextId::WriteAndRestart);
    assert_eq!(request(&effects)["devices"][0]["replace"], true);
}

// T-814
#[test]
fn confirmation_starts_on_the_safe_side() {
    let device = typical().le;
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[&device])));
    to_confirm(&mut app, &[&device]);
    let effects = press(&mut app, KeyCode::Enter);
    assert!(!runs_helper(&effects), "初期選択は実行しない側");
    assert!(matches!(app.screen(), ScreenId::Devices));
    assert_eq!(selected(&app), [device]);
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
            to_confirm(&mut app, &[target]);
            assert_shows(&mut app, lang, TextId::KeyboardInUse);
            if is_target {
                assert_shows(&mut app, lang, TextId::KeyboardIsTarget);
            } else {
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
    to_confirm(&mut app, &[&typical().le]);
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
    to_confirm(&mut app, &[&typical().le]);
    assert_hides(&mut app, Lang::Ja, TextId::WriteAndRestart);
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
            push_button(&mut going, lang, TextId::Continue);
            assert!(matches!(going.screen(), ScreenId::Devices));

            // 戻る
            let mut back = app(lang);
            start_loading(&mut back);
            deliver(&mut back, stale(reason()), Some(bluez(&[])));
            push_button(&mut back, lang, TextId::Back);
            assert!(!matches!(
                back.screen(),
                ScreenId::Devices | ScreenId::Stale
            ));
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
        assert!(matches!(app.screen(), ScreenId::Devices));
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

/// 1 台を選んで［書き込んで再起動］を押したところまで。
fn launched(lang: Lang, elevators: Vec<Elevator>) -> (App, Value, Vec<String>) {
    let mut app = app_with(lang, ColorMode::Ansi16, elevators);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    to_confirm(&mut app, &[&typical().le]);
    let effects = push_button(&mut app, lang, TextId::WriteAndRestart);
    let chosen = selected(&app);
    (app, request(&effects), chosen)
}

/// エラー画面から Esc で、選択を保ったまま確認画面へ戻れること。
#[track_caller]
fn assert_esc_returns_to_confirm(app: &mut App, chosen: &[String]) {
    assert!(matches!(app.screen(), ScreenId::Error));
    press(app, KeyCode::Esc);
    assert!(matches!(app.screen(), ScreenId::Confirm));
    assert_eq!(selected(app), chosen);
}

// T-1211, C-3
#[test]
fn cancelled_authentication_keeps_the_selection() {
    for lang in LANGS {
        let (mut app, first, chosen) = launched(lang, vec![Elevator::Pkexec, Elevator::Sudo]);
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
        assert_esc_returns_to_confirm(&mut app, &chosen);
    }
}

// T-1212
#[test]
fn failed_authentication_can_be_retried_or_use_another_elevator() {
    for lang in LANGS {
        let (mut app, first, _) = launched(lang, vec![Elevator::Pkexec, Elevator::Sudo]);
        helper_exits(&mut app, 127, false, false);
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_shows(&mut app, lang, TextId::ErrAuthFailed);
        assert_shows(&mut app, lang, TextId::ChooseElevator);
        let effects = press(&mut app, KeyCode::Enter);
        assert_eq!(request(&effects), first, "同じ内容でやり直す");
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
        to_confirm(&mut app, &[&typical().le]);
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
        let (mut app, _, chosen) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 2}));
        helper_exits(&mut app, 1, true, false);
        assert_shows(&mut app, lang, TextId::ErrHelperVersion);
        assert_eq!(selected(&app), chosen);
    }
}

// T-1215
#[test]
fn helper_that_dies_midway_is_reported_as_unknown_progress() {
    for lang in LANGS {
        let (mut app, _, _) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, json!({"event": "stage", "name": "writing"}));
        app.update(Event::HelperExited {
            code: None,
            ready_seen: true,
            done_seen: false,
        });
        assert_shows(&mut app, lang, TextId::ErrHelperDied);
        let screen = joined(&lines(&mut app, 120, 40));
        assert!(screen.contains("systemctl"), "状態を確かめるコマンドを示す");
        assert!(quits(&ctrl_c(&mut app)));
    }
}

// T-1216
#[test]
fn failed_preparation_and_rejection_are_explained() {
    for lang in LANGS {
        let (mut app, first, chosen) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(
            &mut app,
            json!({"event": "prepare_failed", "code": "no_space"}),
        );
        helper_exits(&mut app, 1, true, false);
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_shows(&mut app, lang, TextId::ErrPrepare);
        assert!(!joined(&lines(&mut app, 120, 40)).contains("no_space"));
        assert_eq!(selected(&app), chosen);
        let effects = press(&mut app, KeyCode::Enter);
        assert_eq!(request(&effects), first);

        for code in [
            "unsafe_path",
            "bad_json",
            "bad_value",
            "duplicate",
            "too_large",
        ] {
            let (mut app, _, chosen) = launched(lang, vec![Elevator::Sandbox]);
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
            assert_esc_returns_to_confirm(&mut app, &chosen);
        }
    }
}

// C-6
#[test]
fn busy_helper_returns_to_confirmation() {
    for lang in LANGS {
        let (mut app, _, chosen) = launched(lang, vec![Elevator::Sandbox]);
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, json!({"event": "busy"}));
        helper_exits(&mut app, 1, true, false);
        assert_shows(&mut app, lang, TextId::ErrBusy);
        // 設計書は、エラー画面を挟むかどうかまでは決めていない
        if matches!(app.screen(), ScreenId::Error) {
            press(&mut app, KeyCode::Esc);
        }
        assert!(matches!(app.screen(), ScreenId::Confirm));
        assert_eq!(selected(&app), chosen);
    }
}

// T-1401
#[test]
fn writing_cannot_be_interrupted_from_the_keyboard() {
    let (mut app, _, _) = launched(Lang::Ja, vec![Elevator::Sandbox]);
    helper(&mut app, json!({"event": "ready", "version": 1}));
    for name in ["stopping", "writing", "starting"] {
        helper(&mut app, json!({"event": "stage", "name": name}));
        for code in [KeyCode::Char('q'), KeyCode::Esc, KeyCode::Enter] {
            let effects = press(&mut app, code);
            assert!(!quits(&effects) && !runs_helper(&effects));
        }
        assert!(!quits(&ctrl_c(&mut app)));
        assert!(matches!(app.screen(), ScreenId::Writing));
    }
}

// T-1402
#[test]
fn every_other_screen_can_be_quit() {
    let device = typical().le;
    let mut source = app(Lang::Ja);
    assert!(quits(&press(&mut source, KeyCode::Char('q'))));
    let mut location = app(Lang::Ja);
    open_location(&mut location, 1);
    assert!(quits(&ctrl_c(&mut location)));
    let mut loading = app(Lang::Ja);
    start_loading(&mut loading);
    assert!(quits(&ctrl_c(&mut loading)));
    let mut devices = app(Lang::Ja);
    to_devices(&mut devices, &FakeRegistry::typical(), Some(bluez(&[])));
    assert!(quits(&press(&mut devices, KeyCode::Char('q'))));
    let mut confirm = app(Lang::Ja);
    to_devices(&mut confirm, &FakeRegistry::typical(), Some(bluez(&[])));
    to_confirm(&mut confirm, &[&device]);
    assert!(quits(&press(&mut confirm, KeyCode::Char('q'))));
}

// ---- 結果 ----

/// BLE と Classic を 1 台ずつ選び、`button` で書き込みを始めたところまで。
fn writing_two(lang: Lang, button: TextId, paired: &[&str]) -> App {
    let devices = typical();
    let mut app = app(lang);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(paired)));
    to_confirm(&mut app, &[&devices.le, &devices.classic[0]]);
    start_writing(&mut app, lang, button);
    app
}

// T-817
#[test]
fn result_shows_the_backup_and_how_to_restore() {
    let devices = typical();
    let script = "/var/lib/dualbooth/backups/20261224T000000Z/restore.sh";
    for lang in LANGS {
        let mut app = writing_two(
            lang,
            TextId::WriteAndRestart,
            &[&devices.le, &devices.classic[0]],
        );
        helper(&mut app, replaced_event(&devices.le, "kept"));
        helper(
            &mut app,
            replaced_event(&devices.classic[0], "dropped_invalid"),
        );
        helper(&mut app, json!({"event": "restore", "script": script}));
        helper(&mut app, json!({"event": "service", "result": "restarted"}));
        assert!(matches!(app.screen(), ScreenId::Result));
        helper(&mut app, json!({"event": "power", "result": "ok"}));
        finish(&mut app);
        for id in [
            TextId::BackupAt,
            TextId::RestoreWith,
            TextId::ServiceRestarted,
            TextId::ServicesNotKept,
            TextId::FirstConnect,
        ] {
            assert_shows(&mut app, lang, id);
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

// T-1523
#[test]
fn results_of_the_service_are_explained() {
    let devices = typical();
    let command = "systemctlrestartbluetooth";
    for lang in LANGS {
        // 再起動しない
        let mut app = writing_two(lang, TextId::WriteOnly, &[]);
        helper(&mut app, device_event(&devices.le, "created"));
        helper(&mut app, device_event(&devices.classic[0], "created"));
        helper(&mut app, json!({"event": "service", "result": "skipped"}));
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::RestartManually);
        assert_shows(&mut app, lang, TextId::RestartNow);
        assert!(joined(&lines(&mut app, 120, 40)).contains(command));

        // 停止の失敗。何も書いていない
        let mut app = writing_two(lang, TextId::WriteAndRestart, &[]);
        helper(
            &mut app,
            json!({"event": "service", "result": "stop_failed"}),
        );
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::ServiceStopFailed);

        // 起動の失敗。予約の有無で案内が変わる
        for scheduled in [true, false] {
            let mut app = writing_two(lang, TextId::WriteAndRestart, &[]);
            helper(&mut app, device_event(&devices.le, "created"));
            helper(&mut app, device_event(&devices.classic[0], "created"));
            helper(
                &mut app,
                json!({"event": "service", "result": "start_failed", "retry_scheduled": scheduled}),
            );
            finish(&mut app);
            assert_shows(&mut app, lang, TextId::ServiceStartFailed);
            assert!(joined(&lines(&mut app, 120, 40)).contains(command));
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
    let devices = typical();
    let mut app = writing_two(lang, TextId::WriteAndRestart, &[&devices.le]);
    helper(&mut app, replaced_event(&devices.le, "kept"));
    helper(&mut app, device_event(&devices.classic[0], "failed"));
    helper(&mut app, json!({"event": "service", "result": "restarted"}));
    helper(&mut app, json!({"event": "power", "result": "ok"}));
    let trying = json!({"event": "reconnect", "address": devices.le, "result": "trying"});
    helper(&mut app, trying);
    assert!(matches!(app.screen(), ScreenId::Result));
    app
}

// T-1524
#[test]
fn reconnection_progress_is_updated_on_the_result_screen() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = reconnecting(lang);
        assert_shows(&mut app, lang, TextId::Reconnecting);
        // done までは次の補助コマンドを起動できない（設計書 §3.5）
        assert!(!has_button(&mut app, lang, TextId::RestartNow));
        assert!(!has_button(&mut app, lang, TextId::Retry));
        assert!(!runs_helper(&press(&mut app, KeyCode::Enter)));
        // 画面を離れることは禁じていない。一覧からは r で結果に戻れる
        if matches!(app.screen(), ScreenId::Devices) {
            press(&mut app, KeyCode::Char('r'));
        }
        assert!(matches!(app.screen(), ScreenId::Result));
        let failed = json!({"event": "reconnect", "address": device, "result": "failed"});
        helper(&mut app, failed);
        assert_shows(&mut app, lang, TextId::WakeDevice);
        let connected = json!({"event": "reconnect", "address": device, "result": "connected"});
        helper(&mut app, connected);
        assert_shows(&mut app, lang, TextId::Reconnected);
        // done を受け取ると、書けなかった 1 台をやり直せる
        assert!(!has_button(&mut app, lang, TextId::Retry));
        finish(&mut app);
        assert!(has_button(&mut app, lang, TextId::Retry));
        assert!(quits(&press(&mut app, KeyCode::Char('q'))));

        // 終了は done の前でもできる
        assert!(quits(&press(&mut reconnecting(lang), KeyCode::Char('q'))));

        // 再起動しなかった場合の「今すぐ再起動」も、done の後にだけ出る
        let mut app = writing_two(lang, TextId::WriteOnly, &[]);
        helper(&mut app, device_event(&device, "created"));
        helper(&mut app, device_event(&typical().classic[0], "created"));
        helper(&mut app, json!({"event": "service", "result": "skipped"}));
        assert!(!has_button(&mut app, lang, TextId::RestartNow));
        finish(&mut app);
        assert!(has_button(&mut app, lang, TextId::RestartNow));
    }
}

// T-1526
#[test]
fn writing_again_before_done_does_not_start_another_helper() {
    for lang in LANGS {
        for button in [|| TextId::WriteAndRestart, || TextId::WriteOnly] {
            let mut app = reconnecting(lang);
            press(&mut app, KeyCode::Esc);
            assert!(matches!(app.screen(), ScreenId::Devices));
            if selected(&app).is_empty() {
                select(&mut app, &typical().le);
            }
            let chosen = selected(&app);
            press(&mut app, KeyCode::Enter);
            assert!(matches!(app.screen(), ScreenId::Confirm));
            assert!(!runs_helper(&push_button(&mut app, lang, button())));
            assert_shows(&mut app, lang, TextId::ErrBusy);
            assert_eq!(selected(&app), chosen);
        }
    }
}

// T-1525
#[test]
fn power_that_does_not_return_is_reported() {
    for lang in LANGS {
        let mut app = writing_two(lang, TextId::WriteAndRestart, &[]);
        helper(&mut app, device_event(&typical().le, "created"));
        helper(&mut app, device_event(&typical().classic[0], "created"));
        helper(&mut app, json!({"event": "service", "result": "restarted"}));
        helper(&mut app, json!({"event": "power", "result": "timeout"}));
        finish(&mut app);
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
    }
}

// ---- 操作の組み合わせ（設計書 §6 の表） ----

// C-1
#[test]
fn reloading_the_same_source_keeps_the_selection() {
    let devices = typical();
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    select(&mut app, &devices.le);
    select(&mut app, &devices.classic[0]);
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen(), ScreenId::Location));
    assert!(load_effect(&press(&mut app, KeyCode::Enter)).is_some());
    // BLE のデバイスがなくなっていた
    let mut registry = FakeRegistry::typical();
    registry.adapters[0].le.clear();
    deliver(&mut app, loaded(&registry), Some(bluez(&[])));
    assert_eq!(selected(&app), [devices.classic[0].clone()]);
}

// C-4
#[test]
fn only_failed_devices_stay_selected_for_the_next_try() {
    let devices = typical();
    for lang in LANGS {
        let mut app = writing_two(lang, TextId::WriteAndRestart, &[]);
        helper(&mut app, device_event(&devices.le, "created"));
        helper(&mut app, device_event(&devices.classic[0], "failed"));
        helper(&mut app, json!({"event": "service", "result": "restarted"}));
        assert!(
            !has_button(&mut app, lang, TextId::Retry),
            "done を受け取るまでは出さない"
        );
        finish(&mut app);
        push_button(&mut app, lang, TextId::Retry);
        assert!(matches!(app.screen(), ScreenId::Devices));
        assert_eq!(selected(&app), [devices.classic[0].clone()]);
    }
}

// C-9
#[test]
fn retry_is_offered_only_when_something_was_not_written() {
    let devices = typical();
    // 全台書けた
    let mut app = writing_two(Lang::Ja, TextId::WriteAndRestart, &[]);
    helper(&mut app, device_event(&devices.le, "created"));
    helper(&mut app, device_event(&devices.classic[0], "created"));
    helper(&mut app, json!({"event": "service", "result": "restarted"}));
    finish(&mut app);
    assert!(!has_button(&mut app, Lang::Ja, TextId::Retry));

    // 停止に失敗し、どのデバイスの結果も届かなかった
    let mut app = writing_two(Lang::Ja, TextId::WriteAndRestart, &[]);
    helper(
        &mut app,
        json!({"event": "service", "result": "stop_failed"}),
    );
    finish(&mut app);
    push_button(&mut app, Lang::Ja, TextId::Retry);
    assert!(matches!(app.screen(), ScreenId::Devices));
    let mut all = vec![devices.le, devices.classic[0].clone()];
    all.sort();
    assert_eq!(selected(&app), all);
}

// C-5
#[test]
fn restarting_later_keeps_the_result_of_writing() {
    let devices = typical();
    for lang in LANGS {
        let mut app = writing_two(lang, TextId::WriteOnly, &[&devices.le]);
        helper(&mut app, replaced_event(&devices.le, "kept"));
        helper(&mut app, device_event(&devices.classic[0], "created"));
        helper(&mut app, json!({"event": "service", "result": "skipped"}));
        finish(&mut app);
        let effects = push_button(&mut app, lang, TextId::RestartNow);
        assert_eq!(
            request(&effects),
            json!({"version": 1, "action": "restart"})
        );
        helper(&mut app, json!({"event": "ready", "version": 1}));
        helper(&mut app, json!({"event": "service", "result": "restarted"}));
        finish(&mut app);
        assert!(matches!(app.screen(), ScreenId::Result));
        assert_shows(&mut app, lang, TextId::ServiceRestarted);
        assert_shows(&mut app, lang, TextId::BackupAt);
    }
}

/// 確認画面から送る（アドレス、replace）。
fn sent_devices(app: &mut App) -> Vec<(String, bool)> {
    let effects = push_button(app, Lang::Ja, TextId::WriteAndRestart);
    let mut sent: Vec<_> = request(&effects)["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|device| {
            (
                device["address"].as_str().unwrap().to_owned(),
                device["replace"].as_bool().unwrap(),
            )
        })
        .collect();
    sent.sort();
    sent
}

// C-7
#[test]
fn already_registered_device_is_confirmed_again_as_a_replacement() {
    let devices = typical();
    let mut app = writing_two(Lang::Ja, TextId::WriteAndRestart, &[]);
    helper(&mut app, device_event(&devices.le, "already_exists"));
    helper(&mut app, device_event(&devices.classic[0], "created"));
    helper(&mut app, json!({"event": "service", "result": "restarted"}));
    finish(&mut app);
    assert!(matches!(app.screen(), ScreenId::Result));
    push_button(&mut app, Lang::Ja, TextId::Retry);
    assert!(matches!(app.screen(), ScreenId::Confirm));
    assert_shows(&mut app, Lang::Ja, TextId::WillReplace);
    assert_eq!(
        sent_devices(&mut app),
        [(devices.le, true)],
        "成功した分は送り直さない"
    );
}

// C-10
#[test]
fn mixed_failures_go_through_the_list() {
    let devices = typical();
    let mut app = writing_two(Lang::Ja, TextId::WriteAndRestart, &[]);
    helper(&mut app, device_event(&devices.le, "already_exists"));
    helper(&mut app, device_event(&devices.classic[0], "failed"));
    helper(&mut app, json!({"event": "service", "result": "restarted"}));
    finish(&mut app);
    push_button(&mut app, Lang::Ja, TextId::Retry);
    assert!(matches!(app.screen(), ScreenId::Devices));
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen(), ScreenId::Confirm));
    let mut expected = vec![(devices.le, true), (devices.classic[0].clone(), false)];
    expected.sort();
    assert_eq!(sent_devices(&mut app), expected);
}

// C-8
#[test]
fn resizing_and_guide_keep_input_and_selection() {
    let device = typical().le;
    let mut app = app(Lang::Ja);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(&[])));
    select(&mut app, &device);
    for (width, height) in [(79, 24), (80, 23), (1, 1)] {
        app.update(Event::Resize(width, height));
        assert!(matches!(app.screen(), ScreenId::TooSmall));
        app.update(Event::Resize(80, 24));
        assert!(matches!(app.screen(), ScreenId::Devices));
        assert_eq!(selected(&app), std::slice::from_ref(&device));
    }
    press(&mut app, KeyCode::Char('?'));
    assert!(matches!(app.screen(), ScreenId::Guide));
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen(), ScreenId::Devices));
    assert_eq!(selected(&app), [device]);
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
