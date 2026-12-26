//! AC-17: 最初の接続の状態と操作（QA 所有）。期待値は設計書 §3.11、§5.5、§6 による。

mod acceptance_connect_support;
mod acceptance_support;

use acceptance_connect_support::*;
use acceptance_support::*;

const TIME: &str = "20261226T000000Z";
/// systemd でない環境で示す、手動で再起動するコマンド。空白を除いた形。
const MANUAL_RESTART: &str = "rc-servicebluetoothrestart";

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

/// 1 台ずつ試して、`states` の結果になったことを伝える。
fn settle(app: &mut App, session: u32, states: &[(&str, ConnectState)]) {
    for (device, state) in states {
        report(app, session, &id(device), ConnectState::Connecting);
        report(app, session, &id(device), *state);
    }
}

fn devices_of<'a>(states: &[(&'a str, ConnectState)]) -> Vec<&'a str> {
    states.iter().map(|(device, _)| *device).collect()
}

/// `states` の結果で、最初の接続が終わったところまで。
fn ended(lang: Lang, states: &[(&str, ConnectState)]) -> App {
    let (mut app, session) = connecting(lang, &devices_of(states));
    settle(&mut app, session, states);
    finish_connecting(&mut app, session);
    app
}

/// systemd でない環境で書き込み、手動で再起動したつもりで［もう一度接続する］を選んで、終わったところまで。
fn ended_without_systemd(lang: Lang, states: &[(&str, ConnectState)]) -> App {
    let mut app = listed_without_systemd(lang);
    write_only(&mut app, lang, &devices_of(states));
    let effects = push_button(&mut app, lang, TextId::ConnectAgain);
    let (session, _) = connection(&effects).expect("接続が始まらない");
    settle(&mut app, session, states);
    finish_connecting(&mut app, session);
    app
}

/// 一覧から、`devices` を新しく登録する。再起動はしない。
fn write_only(app: &mut App, lang: Lang, devices: &[&str]) {
    write(app, lang, devices, TextId::WriteOnly);
    let mut events: Vec<Value> = devices.iter().map(|d| created(&id(d))).collect();
    events.push(service("skipped"));
    let mut effects = send(app, events);
    effects.extend(complete(app));
    assert!(connection(&effects).is_none(), "再起動の前に接続を始めた");
}

/// 一覧から、`Services` を引き継いだ置き換えとして `device` を書き込む。再起動はしない。
fn replace_only(app: &mut App, lang: Lang, device: &str) {
    write(app, lang, &[device], TextId::WriteOnly);
    let events = vec![replaced(&id(device), "kept", TIME), service("skipped")];
    let mut effects = send(app, events);
    effects.extend(complete(app));
    assert!(connection(&effects).is_none());
}

/// 書き込みだけを行い、再起動がまだ必要なところまで。
fn written_only(lang: Lang, devices: &[&str]) -> App {
    let mut app = listed(lang, &[]);
    write_only(&mut app, lang, devices);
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

// ---- 画面の調べ方 ----

/// 下までスクロールした分も含めて、`id` の文が出ている回数。値を埋め込まない文にだけ使う。
fn times(app: &mut App, lang: Lang, id: TextId) -> usize {
    whole(app).matches(&joined(&[text(lang, id)])).count()
}

#[track_caller]
fn assert_nowhere(app: &mut App, lang: Lang, ids: &[fn() -> TextId]) {
    for id in ids {
        assert_eq!(
            times(app, lang, id()),
            0,
            "「{}」が出ている",
            text(lang, id())
        );
    }
}

/// `!` で始まる行に出ていること。
#[track_caller]
fn assert_warns(app: &mut App, lang: Lang, id: TextId) {
    assert_shows(app, lang, id);
    let head: String = joined(&[text(lang, id)]).chars().take(12).collect();
    let expected = format!("!{head}");
    let lines = lines(app, 120, 40);
    assert!(
        lines.iter().any(|l| joined(&[l]).starts_with(&expected)),
        "「{}」に ! が付いていない:\n{}",
        text(lang, id),
        lines.join("\n")
    );
}

/// `first` が `second` より上に出ていること。
#[track_caller]
fn assert_above(app: &mut App, lang: Lang, first: TextId, second: TextId) {
    let screen = whole(app);
    let at = |id| {
        let text = text(lang, id);
        screen
            .find(&joined(&[text]))
            .unwrap_or_else(|| panic!("「{text}」がない: {screen}"))
    };
    assert!(at(first) < at(second), "順が逆: {screen}");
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

// ---- systemd でない環境（設計書 §6 の「再起動の要否」） ----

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

        // 再起動したかどうかは分からないので、していない場合のためにコマンドを残す
        assert_shows(&mut app, lang, TextId::RestartIfNotDone);
        assert_shows(&mut app, lang, TextId::RestartManuallyOther);
        assert!(whole(&mut app).contains(MANUAL_RESTART));
        assert_nowhere(
            &mut app,
            lang,
            &[|| TextId::ServiceSkipped, || TextId::RestartManually],
        );
        assert_quits_only_on_the_second_press(&mut app, lang, "未接続あり");

        // 「見えません」だけなら、再起動の忘れも挙げる
        let mut app = ended_without_systemd(lang, &[(&device, ConnectState::NotFound)]);
        assert_warns(&mut app, lang, TextId::FirstConnectNotFoundManual);
        assert_shows(&mut app, lang, TextId::RestartIfNotDone);
        assert_nowhere(
            &mut app,
            lang,
            &[
                || TextId::FirstConnectNotFound,
                || TextId::FirstConnectPending,
                || TextId::NotFoundHelp,
            ],
        );
    }
}

// T-1727: 全台が済めば、新しい設定が読まれたとみなす
#[test]
fn without_systemd_nothing_is_left_once_every_device_is_connected() {
    let device = typical().le;
    for lang in LANGS {
        for state in [ConnectState::Connected, ConnectState::Ready] {
            let mut app = ended_without_systemd(lang, &[(&device, state)]);
            assert_shows(&mut app, lang, TextId::FirstConnectDone);
            assert_nowhere(
                &mut app,
                lang,
                &[
                    || TextId::FirstConnectAfterRestart,
                    || TextId::RestartIfNotDone,
                    || TextId::ServiceSkipped,
                    || TextId::RestartManually,
                    || TextId::RestartManuallyOther,
                ],
            );
            assert!(!whole(&mut app).contains(MANUAL_RESTART));
            assert!(quits(&press(&mut app, KeyCode::Char('q'))));
        }
    }
}

#[track_caller]
fn assert_manual_restart_is_needed(app: &mut App, lang: Lang, place: &str) {
    assert_shows(app, lang, TextId::ServiceSkipped);
    assert!(whole(app).contains(MANUAL_RESTART), "{place}");
    assert_nowhere(
        app,
        lang,
        &[|| TextId::RestartIfNotDone, || TextId::FirstConnectDone],
    );
}

// T-1727、C-19: 新しい設定は、もう一度再起動するまで読まれない
#[test]
fn without_systemd_another_write_needs_another_restart() {
    let d = typical();
    let other = d.classic[0].as_str();
    for lang in LANGS {
        for state in [ConnectState::Connected, ConnectState::Failed] {
            let mut app = ended_without_systemd(lang, &[(&d.le, state)]);
            to_list(&mut app);
            write_only(&mut app, lang, &[other]);
            assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
            assert_shows(&mut app, lang, TextId::RestartManuallyToConnect);
            assert_manual_restart_is_needed(&mut app, lang, "別のデバイスの後");
            assert_quits_only_on_the_second_press(&mut app, lang, "別のデバイスの後");
        }

        // 1 台も書けなければ、新しい設定はないので戻らない
        let mut app = ended_without_systemd(lang, &[(&d.le, ConnectState::Connected)]);
        to_list(&mut app);
        write(&mut app, lang, &[other], TextId::WriteOnly);
        send(&mut app, vec![failed(&id(other)), service("skipped")]);
        complete(&mut app);
        assert_nowhere(
            &mut app,
            lang,
            &[|| TextId::ServiceSkipped, || TextId::RestartIfNotDone],
        );
        assert!(quits(&press(&mut app, KeyCode::Char('q'))));

        // 途中で終わったら、書けたかどうかが分からないので戻る
        let mut app = ended_without_systemd(lang, &[(&d.le, ConnectState::Connected)]);
        to_list(&mut app);
        write(&mut app, lang, &[other], TextId::WriteOnly);
        // 補助コマンドは、書き込みを始める前に段階を知らせる（設計書 §5.3）
        send(&mut app, vec![json!({"event": "stage", "name": "writing"})]);
        helper_exits(&mut app, 1, true, false);
        assert_quits_only_on_the_second_press(&mut app, lang, "途中で終わった後");

        // 対象がなければ、再起動したことを確かめる手がかりがない（設計書 §5.5）
        let mut app = listed_without_systemd(lang);
        replace_only(&mut app, lang, other);
        assert_manual_restart_is_needed(&mut app, lang, "引き継いだだけ");
        assert_quits_only_on_the_second_press(&mut app, lang, "引き継いだだけ");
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
        // 待てば自動で始まる
        assert_shows(&mut app, lang, TextId::ConnectWaiting);
        assert_nowhere(
            &mut app,
            lang,
            &[|| TextId::ConnectNotYet, || TextId::FirstConnectWait],
        );
        for button in [TextId::ConnectAgain, TextId::StopConnecting] {
            assert!(!has_button(&mut app, lang, button), "done の前");
        }
    }
}

// T-1737: 終わっても自動では始まらないときは、始まるように言わない
#[test]
fn before_done_the_user_is_not_promised_a_connection_that_will_not_start() {
    let d = typical();
    let unpromised: [fn() -> TextId; 4] = [
        || TextId::FirstConnectSoon,
        || TextId::FirstConnectPowerOff,
        || TextId::FirstConnectPending,
        || TextId::ConnectWaiting,
    ];
    for lang in LANGS {
        // 電源が戻らない
        let mut app = listed(lang, &[]);
        write(&mut app, lang, &[&d.le], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(&id(&d.le)), service("restarted"), power("timeout")],
        );
        assert_shows(&mut app, lang, TextId::FirstConnectWait);
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        assert_shows(&mut app, lang, TextId::ConnectNotYet);
        assert_nowhere(&mut app, lang, &unpromised);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectPowerOff);
        assert_shows(&mut app, lang, TextId::ConnectNotYet);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectWait]);

        // 前に書いた対象が残っていて、停止に失敗した
        let mut app = ended(lang, &[(&d.le, ConnectState::Failed)]);
        to_list(&mut app);
        write(&mut app, lang, &[&d.classic[0]], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                failed(&id(&d.classic[0])),
                service("stop_failed"),
                power("ok"),
            ],
        );
        assert_shows(&mut app, lang, TextId::FirstConnectWait);
        assert_nowhere(&mut app, lang, &unpromised);
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectPending);
        assert_shows(&mut app, lang, TextId::ServiceStopFailed);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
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

// T-1736
#[test]
fn guidance_while_connecting_is_about_the_device_to_try_next() {
    let d = typical();
    let first = d.classic[0].as_str();
    for lang in LANGS {
        // 巡回の間。鍵を拒否したデバイスは、もう試さない
        let (mut app, session) = connecting(lang, &[first, &d.le]);
        settle(
            &mut app,
            session,
            &[
                (first, ConnectState::KeyRejected),
                (&d.le, ConnectState::Failed),
            ],
        );
        let screen = first_page(&mut app);
        assert_connecting_now(&screen, lang, &name_of(&d.le), 2);

        // 片方の電源が切れていても、もう片方の接続中は、押せないボタンを案内しない
        let (mut app, session) = connecting(lang, &[first, &d.le]);
        settle(&mut app, session, &[(first, ConnectState::PowerOff)]);
        report(&mut app, session, &id(&d.le), ConnectState::Connecting);
        assert_shows(&mut app, lang, TextId::FirstConnect);
        assert_shows(&mut app, lang, TextId::ConnectPowerOff);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectPowerOff]);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        report(&mut app, session, &id(&d.le), ConnectState::Failed);
        finish_connecting(&mut app, session);
        assert_warns(&mut app, lang, TextId::FirstConnectPowerOff);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnect]);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));

        // 最後の結果が届いてから終わるまでは、試しているデバイスがない
        let (mut app, session) = connecting(lang, &[first]);
        settle(&mut app, session, &[(first, ConnectState::KeyRejected)]);
        assert_shows(&mut app, lang, TextId::FirstConnect);
        assert_hides(&mut app, lang, TextId::FirstConnectNow);
    }
}

/// 終わったときの状態ごとの、（状態、短い文、今すること、出さない文、もう一度接続できるか）。
type Outcome = (
    ConnectState,
    fn() -> TextId,
    &'static [fn() -> TextId],
    &'static [fn() -> TextId],
    bool,
);

const OUTCOMES: [Outcome; 7] = [
    (
        ConnectState::Connected,
        || TextId::Reconnected,
        &[|| TextId::FirstConnectDone],
        &[],
        false,
    ),
    (
        ConnectState::Ready,
        || TextId::ConnectReady,
        &[|| TextId::FirstConnectDone],
        &[],
        false,
    ),
    (
        ConnectState::Failed,
        || TextId::ConnectFailed,
        &[|| TextId::FirstConnectPending, || TextId::FirstConnectHelp],
        &[],
        true,
    ),
    // 電源を入れ直しても直らないので、電源の案内は出さない
    (
        ConnectState::KeyRejected,
        || TextId::ConnectKeyRejected,
        &[
            || TextId::FirstConnectKeyRejected,
            || TextId::KeyRejectedHelp,
        ],
        &[|| TextId::FirstConnectPending, || TextId::FirstConnectHelp],
        true,
    ),
    (
        ConnectState::NotFound,
        || TextId::ConnectNotFound,
        &[|| TextId::FirstConnectNotFound],
        &[
            || TextId::FirstConnectPending,
            || TextId::FirstConnectHelp,
            // 「今すること」に同じ対処がある
            || TextId::NotFoundHelp,
        ],
        true,
    ),
    (
        ConnectState::PowerOff,
        || TextId::ConnectPowerOff,
        &[|| TextId::FirstConnectPowerOff],
        &[],
        true,
    ),
    (
        ConnectState::Unavailable,
        || TextId::ConnectUnavailable,
        &[|| TextId::FirstConnectManually],
        &[],
        true,
    ),
];

// T-1730
#[test]
fn every_outcome_tells_the_state_and_what_to_do() {
    let device = typical().le;
    for lang in LANGS {
        for (state, label, actions, hidden, can_retry) in OUTCOMES {
            let mut app = ended(lang, &[(&device, state)]);
            assert_shows(&mut app, lang, label());
            for action in actions {
                assert_shows(&mut app, lang, action());
                assert_eq!(times(&mut app, lang, action()), 1, "同じ文が 2 回出ている");
            }
            assert_nowhere(&mut app, lang, hidden);
            assert_eq!(has_button(&mut app, lang, TextId::ConnectAgain), can_retry);
            assert!(!has_button(&mut app, lang, TextId::StopConnecting));

            // コマンドを示すのは、アプリからは試せないときだけ
            let command = joined(&[format!("bluetoothctl connect {device}")]);
            assert_eq!(
                whole(&mut app).contains(&command),
                state == ConnectState::Unavailable
            );
        }
    }
}

// T-1735: 混ざったときも、それぞれの対処が画面のどこかにある
#[test]
fn mixed_outcomes_keep_the_remedy_of_each_device() {
    let d = typical();
    let pair = |first, second| [(d.classic[0].as_str(), first), (d.le.as_str(), second)];
    for lang in LANGS {
        let mut app = ended(lang, &pair(ConnectState::KeyRejected, ConnectState::Failed));
        assert_shows(&mut app, lang, TextId::FirstConnectPending);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectKeyRejected]);
        assert_eq!(times(&mut app, lang, TextId::KeyRejectedHelp), 1);

        let mut app = ended(lang, &pair(ConnectState::NotFound, ConnectState::Failed));
        assert_shows(&mut app, lang, TextId::FirstConnectPending);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectNotFound]);
        assert_eq!(times(&mut app, lang, TextId::NotFoundHelp), 1);

        // 並ぶ順によらず、鍵の拒否を先に出す
        for states in [
            pair(ConnectState::KeyRejected, ConnectState::NotFound),
            pair(ConnectState::NotFound, ConnectState::KeyRejected),
        ] {
            let mut app = ended(lang, &states);
            assert_warns(&mut app, lang, TextId::FirstConnectKeyRejected);
            assert_warns(&mut app, lang, TextId::FirstConnectNotFound);
            assert_above(
                &mut app,
                lang,
                TextId::FirstConnectKeyRejected,
                TextId::FirstConnectNotFound,
            );
            assert_eq!(times(&mut app, lang, TextId::KeyRejectedHelp), 1);
            assert_nowhere(
                &mut app,
                lang,
                &[|| TextId::FirstConnectPending, || TextId::NotFoundHelp],
            );
            assert!(has_button(&mut app, lang, TextId::ConnectAgain));
        }
    }
}

const COMPLETION_AND_WAITING: [fn() -> TextId; 3] = [
    || TextId::FirstConnectDone,
    || TextId::FirstConnectWait,
    || TextId::FirstConnectSoon,
];

// T-1738
#[test]
fn completion_is_told_only_after_the_helper_has_ended() {
    let d = typical();
    let kept = d.classic[0].as_str();
    for lang in LANGS {
        // 対象は補助コマンドがつなぎ直した。使用中だった別のデバイスは、まだ
        let mut app = listed(lang, &[kept, &d.le]);
        write(&mut app, lang, &[kept, &d.le], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(&d.le), "dropped_invalid", TIME),
                replaced(&id(kept), "kept", TIME),
                service("restarted"),
                power("ok"),
                reconnect(&d.le, "connected"),
                reconnect(kept, "trying"),
            ],
        );
        assert_shows(&mut app, lang, TextId::Reconnecting);
        assert_nowhere(&mut app, lang, &COMPLETION_AND_WAITING);
        send(&mut app, vec![reconnect(kept, "failed")]);
        assert_nowhere(&mut app, lang, &COMPLETION_AND_WAITING);
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_warns(&mut app, lang, TextId::WakeDeviceHelp);
        assert_above(
            &mut app,
            lang,
            TextId::WakeDeviceHelp,
            TextId::FirstConnectDone,
        );

        // 前の接続は全台が済んでいて、次の書き込みで停止に失敗した
        let mut app = ended(lang, &[(&d.le, ConnectState::Connected)]);
        to_list(&mut app);
        write(&mut app, lang, &[kept], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![failed(&id(kept)), service("stop_failed"), power("ok")],
        );
        assert_nowhere(&mut app, lang, &COMPLETION_AND_WAITING);
        complete(&mut app);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_shows(&mut app, lang, TextId::ServiceStopFailed);
    }
}

// T-1738: 対象がなければ、最初の接続については何も言わない
#[test]
fn nothing_is_said_about_the_first_connection_without_a_target() {
    let device = typical().le;
    for lang in LANGS {
        let mut app = listed(lang, &[&device]);
        write(&mut app, lang, &[&device], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(&device), "kept", TIME),
                service("restarted"),
                power("timeout"),
            ],
        );
        assert_nowhere(&mut app, lang, &COMPLETION_AND_WAITING);
        complete(&mut app);
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        assert_nowhere(&mut app, lang, &COMPLETION_AND_WAITING);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectPowerOff]);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
    }
}

// T-1740: 終わったのか、まだ操作が要るのかが分からなくならないようにする
#[test]
fn completion_is_not_told_while_a_restart_is_needed() {
    let d = typical();
    let kept = d.classic[0].as_str();
    for lang in LANGS {
        let replaced_after_connecting = || {
            let mut app = ended(lang, &[(&d.le, ConnectState::Connected)]);
            assert_shows(&mut app, lang, TextId::FirstConnectDone);
            to_list(&mut app);
            replace_only(&mut app, lang, kept);
            app
        };
        let mut app = replaced_after_connecting();
        assert_shows(&mut app, lang, TextId::ServiceSkipped);
        assert!(has_button(&mut app, lang, TextId::RestartNow));
        assert_nowhere(
            &mut app,
            lang,
            &[
                || TextId::FirstConnectDone,
                || TextId::FirstConnectAfterRestart,
            ],
        );
        assert!(connection(&restart_now(&mut app, lang)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_quits_only_on_the_second_press(&mut replaced_after_connecting(), lang, "再起動前");

        let mut app = ended_without_systemd(lang, &[(&d.le, ConnectState::Connected)]);
        to_list(&mut app);
        replace_only(&mut app, lang, kept);
        assert_manual_restart_is_needed(&mut app, lang, "systemd でない環境");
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
    let d = typical();
    let device = d.classic[0].as_str();
    for lang in LANGS {
        let (mut app, old) = connecting(lang, &[device, &d.le]);
        report(&mut app, old, &id(device), ConnectState::Connecting);
        // 2 台目は、待てば順番が来る
        assert_shows(&mut app, lang, TextId::ConnectWaiting);
        assert_nowhere(&mut app, lang, &[|| TextId::ConnectNotYet]);
        let effects = push_button(&mut app, lang, TextId::StopConnecting);
        assert!(stops_connecting(&effects) && !runs_helper(&effects));
        // やめた後は、待っても進まない
        assert_shows(&mut app, lang, TextId::ConnectNotYet);
        assert_nowhere(&mut app, lang, &[|| TextId::ConnectWaiting]);
        assert!(!has_button(&mut app, lang, TextId::StopConnecting));

        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        let (new, _) = connection(&effects).expect("接続が始まらない");
        assert_eq!(new, old + 1);
        report(&mut app, new, &id(device), ConnectState::Connecting);
        // 前の接続の後始末が、後から届く
        report(&mut app, old, &id(device), ConnectState::Connected);
        finish_connecting(&mut app, old);
        assert_shows(&mut app, lang, TextId::Connecting);
        assert!(has_button(&mut app, lang, TextId::StopConnecting));
        report(&mut app, new, &id(device), ConnectState::Failed);
        report(&mut app, new, &id(&d.le), ConnectState::Failed);
        finish_connecting(&mut app, new);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
    }
}

/// 結果が確定した状態ごとの、（状態、短い文、順 7 に残る対処、やめた後の「今すること」）。
type Settled = (
    ConnectState,
    fn() -> TextId,
    Option<fn() -> TextId>,
    fn() -> TextId,
);

const SETTLED: [Settled; 4] = [
    (
        ConnectState::KeyRejected,
        || TextId::ConnectKeyRejected,
        Some(|| TextId::KeyRejectedHelp),
        || TextId::FirstConnectPending,
    ),
    (
        ConnectState::NotFound,
        || TextId::ConnectNotFound,
        Some(|| TextId::NotFoundHelp),
        || TextId::FirstConnectPending,
    ),
    (
        ConnectState::PowerOff,
        || TextId::ConnectPowerOff,
        None,
        || TextId::FirstConnectPowerOff,
    ),
    (
        ConnectState::Unavailable,
        || TextId::ConnectUnavailable,
        None,
        || TextId::FirstConnectManually,
    ),
];

/// 途中でやめた後、確定した結果だけが残っていること。
#[track_caller]
fn assert_only_settled_remains(app: &mut App, lang: Lang, (_, label, help, action): Settled) {
    assert_shows(app, lang, label());
    if let Some(help) = help {
        assert_eq!(times(app, lang, help()), 1, "対処が残っていない");
    }
    assert_shows(app, lang, action());
    assert_shows(app, lang, TextId::ConnectNotYet);
    assert_nowhere(
        app,
        lang,
        &[
            || TextId::ConnectFailed,
            || TextId::Connecting,
            || TextId::ConnectWaiting,
        ],
    );
}

// T-1739、C-20: 待っても変わらない結果は、次に試すまで残す（設計書 §3.11 の手順 4）
#[test]
fn stopping_keeps_what_is_settled_and_its_remedy() {
    let d = typical();
    let all = [d.classic[0].as_str(), d.classic[1].as_str(), d.le.as_str()];
    for lang in LANGS {
        for settled in SETTLED {
            let (mut app, session) = connecting(lang, &all);
            settle(
                &mut app,
                session,
                &[(all[0], settled.0), (all[1], ConnectState::Failed)],
            );
            report(&mut app, session, &id(all[2]), ConnectState::Connecting);
            push_button(&mut app, lang, TextId::StopConnecting);
            assert_only_settled_remains(&mut app, lang, settled);
            // 後始末の知らせが届いても変わらない
            for device in [all[1], all[2]] {
                report(&mut app, session, &id(device), ConnectState::Waiting);
            }
            finish_connecting(&mut app, session);
            assert_only_settled_remains(&mut app, lang, settled);

            // 次は、確定していたものも含めて試し直す
            let effects = push_button(&mut app, lang, TextId::ConnectAgain);
            assert_eq!(
                connection(&effects).expect("接続が始まらない").1,
                all.map(str::to_owned)
            );
            assert_shows(&mut app, lang, TextId::ConnectWaiting);
            assert_nowhere(&mut app, lang, &[settled.1, || TextId::ConnectNotYet]);
        }
    }
}

// T-1739、C-20: 別のデバイスの書き込みで中断したときも同じ
#[test]
fn another_write_keeps_what_is_settled_and_its_remedy() {
    let d = typical();
    let first = d.classic[0].as_str();
    for lang in LANGS {
        for settled in SETTLED {
            let (mut app, session) = connecting(lang, &[first, &d.le]);
            settle(&mut app, session, &[(first, settled.0)]);
            report(&mut app, session, &id(&d.le), ConnectState::Connecting);
            to_list(&mut app);
            choose(&mut app, &[&d.classic[1]]);
            press(&mut app, KeyCode::Enter);
            let effects = push_button(&mut app, lang, TextId::WriteOnly);
            assert!(stops_connecting(&effects) && runs_helper(&effects));
            helper_exits(&mut app, 126, false, false);
            press(&mut app, KeyCode::Esc);
            assert!(matches!(app.screen(), ScreenId::Confirm));
            press(&mut app, KeyCode::Esc);
            to_result(&mut app);
            assert_only_settled_remains(&mut app, lang, settled);
        }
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

// T-1734、C-17: 鍵の拒否の直後は、下位の接続がまだ残っている
#[test]
fn a_rejected_key_is_not_taken_as_connected() {
    let device = typical().le;
    for lang in LANGS {
        let rejected_but_linked = || {
            let mut app = ended(lang, &[(&device, ConnectState::KeyRejected)]);
            to_list(&mut app);
            app.update(connected_in_bluez(&[&device]));
            to_result(&mut app);
            app
        };
        let mut app = rejected_but_linked();
        assert_shows(&mut app, lang, TextId::ConnectKeyRejected);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectDone]);
        assert_quits_only_on_the_second_press(&mut rejected_but_linked(), lang, "鍵の拒否");

        // デスクトップの設定でつなぎ直した場合も、もう一度試せば済みになる
        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        let (session, _) = connection(&effects).expect("接続が始まらない");
        settle(&mut app, session, &[(&device, ConnectState::Connected)]);
        finish_connecting(&mut app, session);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_nowhere(&mut app, lang, &[|| TextId::ConnectKeyRejected]);
    }
}

// T-1734、C-18: キーを押して戻した後も、警告が残り続けないようにする
#[test]
fn a_device_that_came_back_later_is_no_longer_warned_about() {
    let d = typical();
    let kept = d.classic[0].as_str();
    for lang in LANGS {
        let mut app = listed(lang, &[kept]);
        write(&mut app, lang, &[kept, &d.le], TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(kept), "kept", TIME),
                created(&id(&d.le)),
                service("restarted"),
                power("ok"),
                reconnect(kept, "failed"),
            ],
        );
        let (session, _) = connection(&complete(&mut app)).expect("接続が始まらない");
        assert_warns(&mut app, lang, TextId::WakeDeviceHelp);
        // ほかのデバイスの接続を試している間の状態は使わない
        app.update(connected_in_bluez(&[kept]));
        assert_shows(&mut app, lang, TextId::WakeDevice);

        settle(&mut app, session, &[(&d.le, ConnectState::Ready)]);
        finish_connecting(&mut app, session);
        assert_nowhere(&mut app, lang, &[|| TextId::Reconnected]);
        to_list(&mut app);
        app.update(connected_in_bluez(&[kept]));
        to_result(&mut app);
        assert_shows(&mut app, lang, TextId::Reconnected);
        assert_nowhere(
            &mut app,
            lang,
            &[|| TextId::WakeDevice, || TextId::WakeDeviceHelp],
        );
    }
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
