//! AC-17: 最初の接続の状態と操作（QA 所有）。期待値は設計書 §3.11、§5.5、§6 による。

mod acceptance_connect_support;
mod acceptance_support;

use acceptance_connect_support::*;
use acceptance_support::*;

const TIME: &str = "20261226T000000Z";

/// 一覧まで進めたアプリ。`paired` は Linux に登録があるデバイス。
fn listed(lang: Lang, paired: &[&str]) -> App {
    let mut app = app(lang);
    to_devices(&mut app, &FakeRegistry::typical(), Some(bluez(paired)));
    app
}

/// systemd でない環境。
fn listed_without_systemd(lang: Lang) -> App {
    let mut env = environment(vec![Elevator::Sandbox]);
    env.systemd = false;
    let config = Config {
        lang,
        color: ColorMode::Ansi16,
        sandbox: true,
    };
    let mut app = App::new(config, env);
    to_devices(&mut app, &FakeRegistry::typical(), None);
    app
}

/// `devices` を新しく登録して再起動し、最初の接続が始まったところまで。
fn connecting(lang: Lang, devices: &[&str]) -> (App, u32) {
    let mut app = listed(lang, &[]);
    write(&mut app, lang, devices, TextId::WriteAndRestart);
    let mut events: Vec<Value> = devices.iter().map(|d| created(&id(d))).collect();
    events.extend([service("restarted"), power("ok")]);
    let early = send(&mut app, events);
    assert!(connection(&early).is_none());
    let (session, _) = connection(&complete(&mut app)).expect("接続が始まらない");
    assert!(matches!(app.screen(), ScreenId::Result));
    (app, session)
}

/// 書き込みだけを行い、再起動がまだ必要なところまで。
fn written_only(lang: Lang, devices: &[&str]) -> App {
    let mut app = listed(lang, &[]);
    write(&mut app, lang, devices, TextId::WriteOnly);
    let mut events: Vec<Value> = devices.iter().map(|d| created(&id(d))).collect();
    events.push(service("skipped"));
    let mut effects = send(&mut app, events);
    effects.extend(complete(&mut app));
    assert!(connection(&effects).is_none(), "再起動の前に接続を始めた");
    app
}

/// 結果画面の［今すぐ再起動］から、`done` まで。
fn restart_now(app: &mut App, lang: Lang) -> Vec<Effect> {
    let effects = push_button(app, lang, TextId::RestartNow);
    assert_eq!(request(&effects)["action"], "restart");
    let mut effects = send(
        app,
        vec![
            json!({"event": "ready", "version": 1}),
            service("restarted"),
            power("ok"),
        ],
    );
    effects.extend(complete(app));
    effects
}

fn to_list(app: &mut App) -> Vec<Effect> {
    let effects = press(app, KeyCode::Esc);
    assert!(matches!(app.screen(), ScreenId::Devices));
    effects
}

fn to_result(app: &mut App) {
    press(app, KeyCode::Char('r'));
    assert!(matches!(app.screen(), ScreenId::Result));
}

/// `devices` だけがつながっている BlueZ の状態。
fn connected_in_bluez(devices: &[&str]) -> Event {
    Event::Bluez(Some(bluez(devices)))
}

// ---- 始める時（設計書 §3.11 の表） ----

// T-1721
#[test]
fn only_devices_without_a_service_list_are_connected_after_done() {
    let d = typical();
    let [first, second] = [&d.classic[0], &d.classic[1]];
    for services in ["none", "dropped_invalid", "dropped_kind"] {
        let mut app = listed(Lang::Ja, &[second, &d.le]);
        write(
            &mut app,
            Lang::Ja,
            &[first, second, &d.le],
            TextId::WriteAndRestart,
        );
        // 応答の順によらず、一覧と同じ順に試す
        let early = send(
            &mut app,
            vec![
                replaced(&id(&d.le), "kept", TIME),
                replaced(&id(second), services, TIME),
                created(&id(first)),
                service("restarted"),
                restore(TIME),
                power("ok"),
            ],
        );
        assert!(connection(&early).is_none(), "done の前に始めた");
        let (_, devices) = connection(&complete(&mut app)).expect("接続が始まらない");
        let mut expected = vec![first.clone(), second.clone()];
        expected.sort();
        assert_eq!(devices, expected, "{services}");
    }
}

// T-1722
#[test]
fn a_helper_that_ends_without_done_after_the_restart_also_starts_it() {
    let device = typical().le;
    let mut app = listed(Lang::Ja, &[]);
    write(&mut app, Lang::Ja, &[&device], TextId::WriteAndRestart);
    send(
        &mut app,
        vec![created(&id(&device)), service("restarted"), power("ok")],
    );
    let effects = helper_exits(&mut app, 1, true, false);
    assert_eq!(connection(&effects).expect("接続が始まらない").1, [device]);
}

// T-1723
#[test]
fn nothing_is_connected_when_there_is_no_target() {
    let device = typical().le;
    let mut app = listed(Lang::Ja, &[&device]);
    write(&mut app, Lang::Ja, &[&device], TextId::WriteAndRestart);
    send(
        &mut app,
        vec![
            replaced(&id(&device), "kept", TIME),
            service("restarted"),
            power("ok"),
        ],
    );
    assert!(connection(&complete(&mut app)).is_none());
    for button in [TextId::ConnectAgain, TextId::StopConnecting] {
        assert!(!has_button(&mut app, Lang::Ja, button));
    }
}

// T-1724
#[test]
fn devices_that_the_helper_reconnected_are_done() {
    let d = typical();
    let in_use = [d.classic[0].as_str(), d.le.as_str()];
    let mut app = listed(Lang::Ja, &in_use);
    write(&mut app, Lang::Ja, &in_use, TextId::WriteAndRestart);
    send(
        &mut app,
        vec![
            replaced(&id(in_use[0]), "dropped_invalid", TIME),
            replaced(&id(in_use[1]), "dropped_invalid", TIME),
            service("restarted"),
            power("ok"),
            reconnect(in_use[0], "connected"),
            reconnect(in_use[1], "failed"),
        ],
    );
    let (_, devices) = connection(&complete(&mut app)).expect("接続が始まらない");
    assert_eq!(
        devices,
        [in_use[1]],
        "つながらなかった対象だけを引き続き試す"
    );
}

// T-1725
#[test]
fn write_only_starts_after_a_later_restart_for_everything_written_so_far() {
    let d = typical();
    for lang in LANGS {
        let mut app = written_only(lang, &[&d.classic[0]]);
        assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
        assert_shows(&mut app, lang, TextId::RestartToConnect);
        assert_hides(&mut app, lang, TextId::RestartManuallyToConnect);
        assert!(has_button(&mut app, lang, TextId::RestartNow));
        assert!(
            !has_button(&mut app, lang, TextId::ConnectAgain),
            "再起動が先"
        );
        // 続けて別のデバイスも書き込む
        to_list(&mut app);
        write(&mut app, lang, &[&d.le], TextId::WriteOnly);
        send(&mut app, vec![created(&id(&d.le)), service("skipped")]);
        assert!(connection(&complete(&mut app)).is_none());

        let (_, devices) = connection(&restart_now(&mut app, lang)).expect("接続が始まらない");
        assert_eq!(devices, [d.classic[0].clone(), d.le.clone()]);
    }
}

// T-1726
#[test]
fn a_failed_service_or_power_does_not_start_it() {
    let device = typical().le;
    for lang in LANGS {
        // 停止の失敗: 何も書いていない
        let mut app = listed(lang, &[]);
        write(&mut app, lang, &[&device], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![failed(&id(&device)), service("stop_failed"), power("ok")],
        );
        assert!(connection(&complete(&mut app)).is_none());
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));

        // 起動の失敗: 再起動がまだ必要
        let mut app = listed(lang, &[]);
        write(&mut app, lang, &[&device], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(&id(&device)), service("start_failed")],
        );
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
        assert_shows(&mut app, lang, TextId::RestartToConnect);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));

        // 電源が戻らない（T-1525 に足した条件）
        let mut app = listed(lang, &[]);
        write(&mut app, lang, &[&device], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                created(&id(&device)),
                service("restarted"),
                power("timeout"),
            ],
        );
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        assert_shows(&mut app, lang, TextId::FirstConnectPowerOff);
        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        assert_eq!(
            connection(&effects).expect("接続が始まらない").1,
            std::slice::from_ref(&device)
        );
    }
}

// T-1727
#[test]
fn without_systemd_the_user_starts_it_after_a_manual_restart() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = listed_without_systemd(lang);
        write(&mut app, lang, &[&device], TextId::WriteOnly);
        send(&mut app, vec![created(&id(&device)), service("skipped")]);
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
        assert_shows(&mut app, lang, TextId::RestartManuallyToConnect);
        assert_hides(&mut app, lang, TextId::RestartToConnect);
        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        assert!(!runs_helper(&effects));
        let (session, _) = connection(&effects).expect("接続が始まらない");

        // 一度試した後は、再起動ではなく、接続できなかったことを伝える
        report(&mut app, session, &id(&device), ConnectState::Failed);
        finish_connecting(&mut app, session);
        assert_shows(&mut app, lang, TextId::FirstConnectPending);
        assert_hides(&mut app, lang, TextId::FirstConnectAfterRestart);
        assert_hides(&mut app, lang, TextId::RestartManuallyToConnect);
    }
}

// ---- 経過の表示 ----

// T-1728
#[test]
fn before_done_the_user_is_told_to_wait_instead_of_turning_devices_on() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        write(&mut app, lang, &[&device], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(&id(&device)), service("restarted"), power("ok")],
        );
        assert_shows(&mut app, lang, TextId::FirstConnectSoon);
        assert_hides(&mut app, lang, TextId::FirstConnect);
        for button in [TextId::ConnectAgain, TextId::StopConnecting] {
            assert!(!has_button(&mut app, lang, button), "done の前");
        }
    }
}

// T-1729
#[test]
fn the_device_being_connected_is_named() {
    let d = typical();
    for lang in LANGS {
        let (mut app, session) = connecting(lang, &[&d.classic[0], &d.le]);
        for (device, remaining) in [(&d.classic[0], 2), (&d.le, 1)] {
            report(&mut app, session, &id(device), ConnectState::Connecting);
            assert_shows(&mut app, lang, TextId::FirstConnect);
            // 残りの台数は今のデバイスを含むので、最後の 1 台でも 1 台
            let screen = first_page(&mut app);
            assert_connecting_now(&screen, lang, &name_of(device), remaining);
            assert_shows(&mut app, lang, TextId::Connecting);
            assert!(has_button(&mut app, lang, TextId::StopConnecting));
            assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
            report(&mut app, session, &id(device), ConnectState::Connected);
        }
        finish_connecting(&mut app, session);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_shows(&mut app, lang, TextId::Reconnected);
        for button in [TextId::ConnectAgain, TextId::StopConnecting] {
            assert!(!has_button(&mut app, lang, button));
        }
    }
}

/// 終わったときの状態ごとの、（状態、短い文、今すること、もう一度接続できるか）。
type Outcome = (
    fn() -> ConnectState,
    fn() -> TextId,
    fn() -> Vec<TextId>,
    bool,
);

const OUTCOMES: [Outcome; 7] = [
    (
        || ConnectState::Connected,
        || TextId::Reconnected,
        || vec![TextId::FirstConnectDone],
        false,
    ),
    (
        || ConnectState::Ready,
        || TextId::ConnectReady,
        || vec![TextId::FirstConnectDone],
        false,
    ),
    (
        || ConnectState::Failed,
        || TextId::ConnectFailed,
        || vec![TextId::FirstConnectPending, TextId::FirstConnectHelp],
        true,
    ),
    (
        || ConnectState::KeyRejected,
        || TextId::ConnectKeyRejected,
        || vec![TextId::FirstConnectPending, TextId::FirstConnectHelp],
        true,
    ),
    (
        || ConnectState::NotFound,
        || TextId::ConnectNotFound,
        || vec![TextId::FirstConnectPending, TextId::FirstConnectHelp],
        true,
    ),
    (
        || ConnectState::PowerOff,
        || TextId::ConnectPowerOff,
        || vec![TextId::FirstConnectPowerOff],
        true,
    ),
    (
        || ConnectState::Unavailable,
        || TextId::ConnectUnavailable,
        || vec![TextId::FirstConnectManually],
        true,
    ),
];

// T-1730
#[test]
fn every_outcome_tells_the_state_and_what_to_do() {
    let device = typical().le;
    for lang in LANGS {
        for (state, label, actions, can_retry) in OUTCOMES {
            let (mut app, session) = connecting(lang, &[&device]);
            report(&mut app, session, &id(&device), ConnectState::Connecting);
            report(&mut app, session, &id(&device), state());
            finish_connecting(&mut app, session);
            assert_shows(&mut app, lang, label());
            for action in actions() {
                assert_shows(&mut app, lang, action);
            }
            assert_eq!(has_button(&mut app, lang, TextId::ConnectAgain), can_retry);
            assert!(!has_button(&mut app, lang, TextId::StopConnecting));

            // コマンドを示すのは、アプリからは試せないときだけ
            let command = joined(&[format!("bluetoothctl connect {device}")]);
            assert_eq!(
                whole(&mut app).contains(&command),
                matches!(state(), ConnectState::Unavailable)
            );
        }
    }
}

// ---- もう一度接続する、やめる ----

// T-1731
#[test]
fn trying_again_needs_no_authentication_and_skips_what_is_done() {
    let d = typical();
    let all = [d.classic[0].as_str(), d.classic[1].as_str(), d.le.as_str()];
    let (mut app, session) = connecting(Lang::Ja, &all);
    report(&mut app, session, &id(all[0]), ConnectState::Connected);
    report(&mut app, session, &id(all[1]), ConnectState::Ready);
    report(&mut app, session, &id(all[2]), ConnectState::Failed);
    finish_connecting(&mut app, session);

    let effects = push_button(&mut app, Lang::Ja, TextId::ConnectAgain);
    assert!(!runs_helper(&effects), "認証が要る");
    assert_eq!(
        connection(&effects),
        Some((session + 1, vec![all[2].to_owned()]))
    );
}

// T-1732
#[test]
fn stopping_and_starting_again_ignores_what_the_old_session_reports() {
    let device = typical().le;
    for lang in LANGS {
        let (mut app, old) = connecting(lang, &[&device]);
        report(&mut app, old, &id(&device), ConnectState::Connecting);
        let effects = push_button(&mut app, lang, TextId::StopConnecting);
        assert!(stops_connecting(&effects) && !runs_helper(&effects));
        assert_shows(&mut app, lang, TextId::ConnectWaiting);
        assert!(!has_button(&mut app, lang, TextId::StopConnecting));

        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        let (new, _) = connection(&effects).expect("接続が始まらない");
        assert_eq!(new, old + 1);
        report(&mut app, new, &id(&device), ConnectState::Connecting);
        // 前の接続の後始末が、後から届く
        report(&mut app, old, &id(&device), ConnectState::Connected);
        finish_connecting(&mut app, old);
        assert_shows(&mut app, lang, TextId::Connecting);
        assert!(has_button(&mut app, lang, TextId::StopConnecting));
        report(&mut app, new, &id(&device), ConnectState::Failed);
        finish_connecting(&mut app, new);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
    }
}

// T-1733
#[test]
fn focus_stays_on_the_same_button_and_falls_back_to_back() {
    let d = typical();
    for lang in LANGS {
        // 1 台は書き込みに失敗し、［やり直す］もある
        let mut app = listed(lang, &[]);
        write(
            &mut app,
            lang,
            &[&d.classic[0], &d.le],
            TextId::WriteAndRestart,
        );
        send(
            &mut app,
            vec![
                failed(&id(&d.classic[0])),
                created(&id(&d.le)),
                service("restarted"),
                power("ok"),
            ],
        );
        let (session, _) = connection(&complete(&mut app)).expect("接続が始まらない");
        assert_eq!(focused_button(&mut app), text(lang, TextId::Back));

        // ［接続をやめる］が［もう一度接続する］に替わっても、［やり直す］のまま
        focus_button(&mut app, lang, TextId::Retry);
        report(&mut app, session, &id(&d.le), ConnectState::Failed);
        finish_connecting(&mut app, session);
        assert_eq!(focused_button(&mut app), text(lang, TextId::Retry));

        // フォーカスしていたボタンが消えたら［戻る］
        let effects = push_button_from_back(&mut app, lang, TextId::ConnectAgain);
        let (session, _) = connection(&effects).expect("接続が始まらない");
        focus_button_from_back(&mut app, lang, TextId::StopConnecting);
        report(&mut app, session, &id(&d.le), ConnectState::Connected);
        finish_connecting(&mut app, session);
        assert_eq!(focused_button(&mut app), text(lang, TextId::Back));
    }
}

/// → だけでは左のボタンに戻れないので、左端から探す。
fn focus_button_from_back(app: &mut App, lang: Lang, id: TextId) {
    for _ in 0..10 {
        press(app, KeyCode::Left);
    }
    focus_button(app, lang, id);
}

fn push_button_from_back(app: &mut App, lang: Lang, id: TextId) -> Vec<Effect> {
    focus_button_from_back(app, lang, id);
    press(app, KeyCode::Enter)
}

// T-1734
#[test]
fn a_connection_made_elsewhere_counts_only_when_the_state_can_be_trusted() {
    let device = typical().le;
    let lang = Lang::Ja;

    // 巡回が終わった後なら使う（デスクトップの設定から接続した場合など）
    let (mut app, session) = connecting(lang, &[&device]);
    report(&mut app, session, &id(&device), ConnectState::Failed);
    finish_connecting(&mut app, session);
    app.update(connected_in_bluez(&[&device]));
    assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
    assert_shows(&mut app, lang, TextId::FirstConnectDone);

    // 接続を試している間は使わない
    let (mut app, session) = connecting(lang, &[&device]);
    report(&mut app, session, &id(&device), ConnectState::Connecting);
    app.update(connected_in_bluez(&[&device]));
    report(&mut app, session, &id(&device), ConnectState::Failed);
    finish_connecting(&mut app, session);
    assert!(has_button(&mut app, lang, TextId::ConnectAgain));

    // 途中でやめてから、次に試すまでの間は使わない
    let (mut app, session) = connecting(lang, &[&device]);
    report(&mut app, session, &id(&device), ConnectState::Connecting);
    push_button(&mut app, lang, TextId::StopConnecting);
    app.update(connected_in_bluez(&[&device]));
    let effects = push_button(&mut app, lang, TextId::ConnectAgain);
    assert!(connection(&effects).is_some());

    // 再起動がまだ必要な間は使わない
    let mut app = written_only(lang, &[&device]);
    app.update(connected_in_bluez(&[&device]));
    let effects = restart_now(&mut app, lang);
    assert_eq!(connection(&effects).expect("接続が始まらない").1, [device]);
}

// ---- 操作の組み合わせ（設計書 §6 の表） ----

// C-11
#[test]
fn leaving_the_result_keeps_connecting() {
    let d = typical();
    for lang in LANGS {
        let (mut app, session) = connecting(lang, &[&d.classic[0], &d.le]);
        assert!(!stops_connecting(&to_list(&mut app)));
        assert_shows(&mut app, lang, TextId::ConnectPending);
        // 別の入力を読み込んでも続ける
        press(&mut app, KeyCode::Esc);
        let mut effects = press(&mut app, KeyCode::Enter);
        app.update(Event::Loaded(Ok(loaded(&FakeRegistry::typical()))));
        effects.extend(app.update(Event::Bluez(Some(bluez(&[])))));
        assert!(!stops_connecting(&effects));

        report(
            &mut app,
            session,
            &id(&d.classic[0]),
            ConnectState::Connected,
        );
        report(&mut app, session, &id(&d.le), ConnectState::Failed);
        finish_connecting(&mut app, session);
        to_result(&mut app);
        assert_shows(&mut app, lang, TextId::Reconnected);
        assert_shows(&mut app, lang, TextId::ConnectFailed);
    }
}

// C-12
#[test]
fn writing_while_connecting_stops_it_before_the_authentication() {
    let d = typical();
    for lang in LANGS {
        let (mut app, session) = connecting(lang, &[&d.le]);
        report(&mut app, session, &id(&d.le), ConnectState::Connecting);
        to_list(&mut app);
        choose(&mut app, &[&d.classic[0]]);
        press(&mut app, KeyCode::Enter);
        let effects = push_button(&mut app, lang, TextId::WriteOnly);
        let stop = effects
            .iter()
            .position(|effect| matches!(effect, Effect::StopConnecting));
        let run = effects
            .iter()
            .position(|effect| matches!(effect, Effect::RunHelper { .. }));
        assert!(
            stop.is_some() && stop < run,
            "先に接続をやめてから認証へ進む"
        );

        // 認証を取り消しても、自動では再開しない
        assert!(connection(&helper_exits(&mut app, 126, false, false)).is_none());
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen(), ScreenId::Confirm));
        press(&mut app, KeyCode::Esc);
        to_result(&mut app);
        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        assert_eq!(
            connection(&effects),
            Some((session + 1, vec![d.le.clone()]))
        );
    }
}

// C-13
#[test]
fn writing_a_connected_device_again_decides_the_target_anew() {
    let device = typical().le;
    for (services, is_target) in [("kept", false), ("dropped_invalid", true)] {
        let (mut app, session) = connecting(Lang::Ja, &[&device]);
        report(&mut app, session, &id(&device), ConnectState::Connected);
        finish_connecting(&mut app, session);
        to_list(&mut app);
        write(&mut app, Lang::Ja, &[&device], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(&device), services, TIME),
                service("restarted"),
                power("ok"),
            ],
        );
        assert_eq!(
            connection(&complete(&mut app)).is_some(),
            is_target,
            "{services}"
        );
    }
}

// C-14
#[test]
fn a_later_restart_connects_only_what_is_left() {
    let d = typical();
    let lang = Lang::Ja;
    let (mut app, session) = connecting(lang, &[&d.classic[0]]);
    report(
        &mut app,
        session,
        &id(&d.classic[0]),
        ConnectState::Connected,
    );
    finish_connecting(&mut app, session);
    to_list(&mut app);
    write(&mut app, lang, &[&d.le], TextId::WriteOnly);
    send(&mut app, vec![created(&id(&d.le)), service("skipped")]);
    assert!(connection(&complete(&mut app)).is_none());
    let (_, devices) = connection(&restart_now(&mut app, lang)).expect("接続が始まらない");
    assert_eq!(devices, [d.le]);
}

// ---- 終了 ----

#[track_caller]
fn assert_quits_only_on_the_second_press(app: &mut App, lang: Lang, place: &str) {
    let q = KeyCode::Char('q');
    assert!(!quits(&press(app, q)), "{place}: 1 回目で終了した");
    assert_shows(app, lang, TextId::QuitPending);
    // ほかのキーで取り消す
    press(app, KeyCode::Down);
    assert_hides(app, lang, TextId::QuitPending);
    assert!(!quits(&press(app, q)), "{place}: 取り消されていない");
    assert!(quits(&press(app, q)), "{place}: 2 回目で終了しない");
}

// C-15（T-1402 に足した条件）
#[test]
fn quitting_with_something_left_needs_a_second_press_on_every_screen() {
    let d = typical();
    for lang in LANGS {
        // 再起動がまだ必要
        assert_quits_only_on_the_second_press(&mut written_only(lang, &[&d.le]), lang, "結果");

        let mut app = written_only(lang, &[&d.le]);
        press(&mut app, KeyCode::Char('?'));
        assert!(matches!(app.screen(), ScreenId::Guide));
        assert_quits_only_on_the_second_press(&mut app, lang, "取得手順");

        let mut app = written_only(lang, &[&d.le]);
        to_list(&mut app);
        assert_quits_only_on_the_second_press(&mut app, lang, "一覧");

        let to_confirm_again = || {
            let mut app = written_only(lang, &[&d.le]);
            to_list(&mut app);
            choose(&mut app, &[&d.classic[0]]);
            press(&mut app, KeyCode::Enter);
            assert!(matches!(app.screen(), ScreenId::Confirm));
            app
        };
        assert_quits_only_on_the_second_press(&mut to_confirm_again(), lang, "確認");

        let mut app = to_confirm_again();
        push_button(&mut app, lang, TextId::WriteOnly);
        helper_exits(&mut app, 126, false, false);
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_quits_only_on_the_second_press(&mut app, lang, "エラー");

        // 接続中と、接続できなかった後
        let (mut app, _) = connecting(lang, &[&d.le]);
        assert_quits_only_on_the_second_press(&mut app, lang, "接続中");
        let (mut app, session) = connecting(lang, &[&d.le]);
        report(&mut app, session, &id(&d.le), ConnectState::Failed);
        finish_connecting(&mut app, session);
        assert_quits_only_on_the_second_press(&mut app, lang, "未接続");

        // Ctrl+C は常に 1 回
        assert!(quits(&ctrl_c(&mut written_only(lang, &[&d.le]))));
        let (mut app, _) = connecting(lang, &[&d.le]);
        assert!(quits(&ctrl_c(&mut app)));
    }
}

// C-16
#[test]
fn quitting_with_nothing_left_needs_one_press() {
    let device = typical().le;
    let q = KeyCode::Char('q');
    for state in [|| ConnectState::Connected, || ConnectState::Ready] {
        let (mut app, session) = connecting(Lang::Ja, &[&device]);
        report(&mut app, session, &id(&device), state());
        finish_connecting(&mut app, session);
        assert!(quits(&press(&mut app, q)));
    }
}
