//! 最初の接続と、裏で続く接続の順番待ち（QA 所有）。
//!
//! 期待値は brief.md の AC-7、AC-8、AC-11、AC-12、P-17 と、設計書（20261227-lazy-modal-ui）の
//! §5.3〜§5.5、§6.6 の表による。`K-` は §6.6 の番号。

mod acceptance_connect_support;
mod acceptance_support;

use acceptance_connect_support::*;
use acceptance_support::*;

const TIME: &str = "20261226T000000Z";
/// systemd でない環境で示す、手動で再起動するコマンド。空白を除いた形。
const MANUAL_RESTART: &str = "rc-servicebluetoothrestart";
/// systemd の環境で示すもの。
const SYSTEMD_RESTART: &str = "systemctlrestartbluetooth";

/// 一覧まで進めたアプリ。4 台とも名前がある。`paired` は Linux に登録があるデバイス。
fn listed(lang: Lang, paired: &[&str]) -> App {
    let mut app = app(lang);
    to_devices(&mut app, &four_devices(), Some(bluez(paired)));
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
    to_devices(&mut app, &four_devices(), None);
    app
}

/// `device` を新しく登録して再起動し、最初の接続が始まったところまで。
fn connecting(lang: Lang, device: &str) -> (App, u32) {
    let mut app = listed(lang, &[]);
    let session = write_and_connect(&mut app, lang, device);
    (app, session)
}

/// `waiting` を順に「書き込みだけ」にしてから、`device` を再起動まで進めたところ。
/// `device` を試していて、`waiting` は順番待ち。
fn connecting_with_queue(lang: Lang, device: &str, waiting: &[&str]) -> (App, u32) {
    let mut app = listed(lang, &[]);
    for other in waiting {
        write_only(&mut app, lang, other);
    }
    let session = write_and_connect(&mut app, lang, device);
    (app, session)
}

/// `state` の結果で、最初の接続が終わったところまで。
fn ended(lang: Lang, device: &str, state: ConnectState) -> App {
    let (mut app, session) = connecting(lang, device);
    assert!(connection(&end_with(&mut app, session, device, state)).is_none());
    app
}

/// systemd でない環境で書き込み、手動で再起動したつもりで［もう一度接続する］を選んで、終わったところまで。
fn ended_without_systemd(lang: Lang, device: &str, state: ConnectState) -> App {
    let mut app = listed_without_systemd(lang);
    write_only(&mut app, lang, device);
    let session = connects(&push_button(&mut app, lang, TextId::ConnectAgain), device);
    end_with(&mut app, session, device, state);
    app
}

/// `Services` を引き継いだ置き換えとして `device` を書き込む。再起動はしない。
#[track_caller]
fn replace_only(app: &mut App, lang: Lang, device: &str) {
    write(app, lang, device, TextId::WriteOnly);
    let events = vec![replaced(&id(device), "kept", TIME), service("skipped")];
    let mut effects = send(app, events);
    effects.extend(complete(app));
    assert!(connection(&effects).is_none());
}

/// 結果の［サービスを再起動］から、`done` まで。
#[track_caller]
fn restart_now(app: &mut App, lang: Lang) -> Vec<Effect> {
    let effects = push_button(app, lang, TextId::RestartNow);
    assert_eq!(request(&effects)["action"], "restart");
    finish_restart(app)
}

fn finish_restart(app: &mut App) -> Vec<Effect> {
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

/// `devices` だけがつながっている BlueZ の状態。
fn connected_in_bluez(devices: &[&str]) -> Event {
    Event::Bluez(Some(bluez(devices)))
}

/// メイン画面に戻り、行の状態を確かめる。
#[track_caller]
fn assert_rows(app: &mut App, lang: Lang, rows: &[(&str, Row)]) {
    to_main(app);
    for (device, row) in rows {
        assert_row(app, lang, device, *row);
    }
}

// ---- 画面の調べ方 ----

type Ids = &'static [fn() -> TextId];

/// 下までスクロールした分も含めて、`id` の文が出ている回数。値を埋め込まない文にだけ使う。
fn times(app: &mut App, lang: Lang, id: TextId) -> usize {
    whole(app).matches(&joined(&[text(lang, id)])).count()
}

#[track_caller]
fn assert_nowhere(app: &mut App, lang: Lang, ids: &[fn() -> TextId]) {
    let whole = whole(app);
    for id in ids {
        let template = text(lang, id());
        assert!(
            !contains_text(&whole, template),
            "「{template}」が出ている: {whole}"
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

// ---- 始める時 ----

// T-1721
#[test]
fn only_a_device_without_a_service_list_is_connected_after_done() {
    for services in ["none", "dropped_invalid", "dropped_kind", "kept"] {
        let mut app = listed(Lang::Ja, &[MOUSE]);
        write(&mut app, Lang::Ja, MOUSE, TextId::WriteAndRestart);
        let early = send(
            &mut app,
            vec![
                replaced(&id(MOUSE), services, TIME),
                service("restarted"),
                restore(TIME),
                power("ok"),
            ],
        );
        assert!(connection(&early).is_none(), "done の前に始めた");
        let started = connection(&complete(&mut app)).map(|(_, device)| device);
        let expected = (services != "kept").then(|| MOUSE.to_owned());
        assert_eq!(started, expected, "{services}");
    }
    // 新しく登録したものも対象。write_and_connect が確かめる
    connecting(Lang::Ja, MOUSE);
}

// T-1722
#[test]
fn a_helper_that_ends_without_done_after_the_restart_also_starts_it() {
    let mut app = listed(Lang::Ja, &[]);
    write(&mut app, Lang::Ja, KEYBOARD, TextId::WriteAndRestart);
    send(
        &mut app,
        vec![created(&id(KEYBOARD)), service("restarted"), power("ok")],
    );
    connects(&helper_exits(&mut app, 1, true, false), KEYBOARD);
}

// T-1723
#[test]
fn nothing_is_connected_when_the_services_were_kept() {
    for lang in LANGS {
        let mut app = listed(lang, &[KEYBOARD]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(KEYBOARD), "kept", TIME),
                service("restarted"),
                power("ok"),
            ],
        );
        assert!(connection(&complete(&mut app)).is_none());
        for button in [TextId::ConnectAgain, TextId::StopConnecting] {
            assert!(!has_button(&mut app, lang, button));
        }
        assert_shows(&mut app, lang, TextId::NoFirstConnect);
        assert_rows(&mut app, lang, &[(KEYBOARD, Row::Done)]);
    }
}

// T-1724
#[test]
fn a_device_that_the_helper_reconnected_is_done() {
    for lang in LANGS {
        for result in ["connected", "failed", "not_found"] {
            let mut app = listed(lang, &[MOUSE]);
            write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
            send(
                &mut app,
                vec![
                    replaced(&id(MOUSE), "dropped_invalid", TIME),
                    service("restarted"),
                    power("ok"),
                    reconnect(MOUSE, result),
                ],
            );
            let effects = complete(&mut app);
            if result == "connected" {
                assert!(connection(&effects).is_none(), "済んだものを試した");
                assert_shows(&mut app, lang, TextId::FirstConnectDone);
            } else {
                connects(&effects, MOUSE);
            }
        }
    }
}

// T-1725、K-9: 前に「書き込みだけ」にしたものも、書いた順に 1 台ずつ続けて接続する（P-17）
#[test]
fn devices_written_earlier_are_connected_one_by_one_after_a_restart() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        write_only(&mut app, lang, KEYBOARD);
        assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
        assert_shows(&mut app, lang, TextId::RestartToConnect);
        assert_hides(&mut app, lang, TextId::RestartManuallyToConnect);
        assert!(has_button(&mut app, lang, TextId::RestartNow));
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        // 一覧の順ではなく、書いた順になることを見分けられるように選ぶ
        write_only(&mut app, lang, MOUSE);
        assert_rows(
            &mut app,
            lang,
            &[
                (KEYBOARD, Row::NeedsRestart),
                (MOUSE, Row::NeedsRestart),
                (SPEAKER, Row::Empty),
            ],
        );

        let session = write_and_connect(&mut app, lang, SPEAKER);
        assert_rows(
            &mut app,
            lang,
            &[
                (SPEAKER, Row::Connecting),
                (KEYBOARD, Row::Waiting),
                (MOUSE, Row::Waiting),
            ],
        );
        // 前の書き込みの結果も、再起動が済んだことに合わせて変わる
        to_result(&mut app, KEYBOARD);
        assert_shows(&mut app, lang, TextId::RestartedLater);
        assert_nowhere(
            &mut app,
            lang,
            &[
                || TextId::ServiceSkipped,
                || TextId::RestartManually,
                || TextId::RestartNowNote,
                || TextId::RestartToConnect,
                || TextId::FirstConnectAfterRestart,
            ],
        );
        assert!(!whole(&mut app).contains(SYSTEMD_RESTART));
        assert!(!has_button(&mut app, lang, TextId::RestartNow));

        // 失敗でも成功でも、次へ進む。モーダルは勝手に開かない
        to_main(&mut app);
        let effects = end_with(&mut app, session, SPEAKER, ConnectState::Failed);
        let next = connects(&effects, KEYBOARD);
        assert!(next > session);
        assert_rows(
            &mut app,
            lang,
            &[
                (SPEAKER, Row::Unconnected),
                (KEYBOARD, Row::Connecting),
                (MOUSE, Row::Waiting),
            ],
        );
        let effects = end_with(&mut app, next, KEYBOARD, ConnectState::Connected);
        let last = connects(&effects, MOUSE);
        assert_main(&app);
        let effects = end_with(&mut app, last, MOUSE, ConnectState::Ready);
        assert!(
            connection(&effects).is_none(),
            "試したものを自動で繰り返した"
        );
        assert_rows(
            &mut app,
            lang,
            &[
                (SPEAKER, Row::Unconnected),
                (KEYBOARD, Row::Done),
                (MOUSE, Row::Done),
            ],
        );
    }
}

// T-1725: ［サービスを再起動］から始めても同じ。選んだデバイスが先
#[test]
fn restarting_now_connects_that_device_first_and_then_the_others() {
    let lang = Lang::Ja;
    let mut app = listed(lang, &[]);
    for device in [KEYBOARD, MOUSE, SPEAKER] {
        write_only(&mut app, lang, device);
    }
    to_result(&mut app, MOUSE);
    let mut session = connects(&restart_now(&mut app, lang), MOUSE);
    let mut previous = MOUSE;
    for device in [KEYBOARD, SPEAKER] {
        let effects = end_with(&mut app, session, previous, ConnectState::Connected);
        session = connects(&effects, device);
        previous = device;
    }
    let effects = end_with(&mut app, session, previous, ConnectState::Connected);
    assert!(connection(&effects).is_none());
}

// T-1726
#[test]
fn a_failed_service_or_power_does_not_start_it() {
    for lang in LANGS {
        // 停止の失敗: 何も書いていない
        let mut app = listed(lang, &[]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![failed(&id(KEYBOARD)), service("stop_failed"), power("ok")],
        );
        assert!(connection(&complete(&mut app)).is_none());
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));

        // 起動の失敗: 再起動がまだ必要
        let mut app = listed(lang, &[]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(&id(KEYBOARD)), service("start_failed")],
        );
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
        assert_shows(&mut app, lang, TextId::RestartToConnect);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        assert!(has_button(&mut app, lang, TextId::RestartNow));

        // 電源が戻らない
        let mut app = listed(lang, &[]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                created(&id(KEYBOARD)),
                service("restarted"),
                power("timeout"),
            ],
        );
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        assert_shows(&mut app, lang, TextId::FirstConnectPowerOff);
        connects(&push_button(&mut app, lang, TextId::ConnectAgain), KEYBOARD);
    }
}

// ---- systemd でない環境 ----

// T-1727
#[test]
fn without_systemd_the_user_starts_it_after_a_manual_restart() {
    for lang in LANGS {
        let mut app = listed_without_systemd(lang);
        write_only(&mut app, lang, KEYBOARD);
        assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
        assert_shows(&mut app, lang, TextId::RestartManuallyToConnect);
        assert_hides(&mut app, lang, TextId::RestartToConnect);
        assert!(!has_button(&mut app, lang, TextId::RestartNow));
        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        assert!(!runs_helper(&effects));
        let session = connects(&effects, KEYBOARD);

        // 一度試した後は、再起動ではなく、接続できなかったことを伝える
        end_with(&mut app, session, KEYBOARD, ConnectState::Failed);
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

        // 「見えません」なら、再起動の忘れも挙げる
        let mut app = ended_without_systemd(lang, KEYBOARD, ConnectState::NotFound);
        assert_warns(&mut app, lang, TextId::FirstConnectNotFoundManual);
        assert_shows(&mut app, lang, TextId::RestartIfNotDone);
        assert_nowhere(
            &mut app,
            lang,
            &[
                || TextId::FirstConnectNotFound,
                || TextId::FirstConnectPending,
            ],
        );
    }
}

// T-1727: 済めば、新しい設定が読まれたとみなす
#[test]
fn without_systemd_nothing_is_left_once_the_device_is_connected() {
    for lang in LANGS {
        for state in [ConnectState::Connected, ConnectState::Ready] {
            let mut app = ended_without_systemd(lang, KEYBOARD, state);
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

// T-1727: つながった 1 台より前に書いたものも読まれているので、続けて接続する（設計書 §5.4 の規則 2）
#[test]
fn without_systemd_a_connection_proves_that_earlier_writes_were_read() {
    for lang in LANGS {
        let mut app = listed_without_systemd(lang);
        write_only(&mut app, lang, MOUSE);
        write_only(&mut app, lang, KEYBOARD);
        write_only(&mut app, lang, SPEAKER);
        to_result(&mut app, KEYBOARD);
        let session = connects(&push_button(&mut app, lang, TextId::ConnectAgain), KEYBOARD);
        let effects = end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
        let next = connects(&effects, MOUSE);
        // 後から書いたものは、読まれたかどうか分からない
        let effects = end_with(&mut app, next, MOUSE, ConnectState::Connected);
        assert!(connection(&effects).is_none());
        assert_rows(
            &mut app,
            lang,
            &[
                (MOUSE, Row::Done),
                (KEYBOARD, Row::Done),
                (SPEAKER, Row::NeedsRestart),
            ],
        );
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
    for lang in LANGS {
        for state in [ConnectState::Connected, ConnectState::Failed] {
            let mut app = ended_without_systemd(lang, KEYBOARD, state);
            write_only(&mut app, lang, MOUSE);
            assert_shows(&mut app, lang, TextId::FirstConnectAfterRestart);
            assert_shows(&mut app, lang, TextId::RestartManuallyToConnect);
            assert_manual_restart_is_needed(&mut app, lang, "別のデバイスの後");
            assert_quits_only_on_the_second_press(&mut app, lang, "別のデバイスの後");
        }

        // 書けなければ、新しい設定はないので戻らない
        let mut app = ended_without_systemd(lang, KEYBOARD, ConnectState::Connected);
        write(&mut app, lang, MOUSE, TextId::WriteOnly);
        send(&mut app, vec![failed(&id(MOUSE)), service("skipped")]);
        complete(&mut app);
        assert_shows(&mut app, lang, TextId::ServiceNotNeeded);
        assert_nowhere(
            &mut app,
            lang,
            &[|| TextId::ServiceSkipped, || TextId::RestartIfNotDone],
        );
        assert!(quits(&press(&mut app, KeyCode::Char('q'))));

        // 途中で終わったら、書けたかどうかが分からないので戻る
        let mut app = ended_without_systemd(lang, KEYBOARD, ConnectState::Connected);
        write(&mut app, lang, MOUSE, TextId::WriteOnly);
        // 補助コマンドは、書き込みを始める前に段階を知らせる
        send(&mut app, vec![json!({"event": "stage", "name": "writing"})]);
        helper_exits(&mut app, 1, true, false);
        assert_quits_only_on_the_second_press(&mut app, lang, "途中で終わった後");

        // 対象でなければ、再起動したことを確かめる手がかりがない
        let mut app = listed_without_systemd(lang);
        replace_only(&mut app, lang, MOUSE);
        assert_manual_restart_is_needed(&mut app, lang, "引き継いだだけ");
        assert_quits_only_on_the_second_press(&mut app, lang, "引き継いだだけ");
    }
}

// ---- 経過の表示 ----

// T-1728
#[test]
fn before_done_the_user_is_told_to_wait_instead_of_turning_the_device_on() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(&id(KEYBOARD)), service("restarted"), power("ok")],
        );
        assert_shows(&mut app, lang, TextId::FirstConnectSoon);
        assert_shows(&mut app, lang, TextId::ConnectingClose);
        assert_hides(&mut app, lang, TextId::FirstConnect);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectWait]);
        for button in [TextId::ConnectAgain, TextId::StopConnecting] {
            assert!(!has_button(&mut app, lang, button), "done の前");
        }
        // 待てば自動で始まる
        assert_rows(&mut app, lang, &[(KEYBOARD, Row::Waiting)]);
        connects(&complete(&mut app), KEYBOARD);
        // 閉じていても始まり、モーダルは開かない
        assert_main(&app);
        assert_rows(&mut app, lang, &[(KEYBOARD, Row::Connecting)]);
    }
}

// T-1737、K-19: 終わっても自動では始まらないときは、始まるように言わない
#[test]
fn before_done_the_user_is_not_promised_a_connection_that_will_not_start() {
    let unpromised: Ids = &[
        || TextId::FirstConnectSoon,
        || TextId::FirstConnectPowerOff,
        || TextId::FirstConnectPending,
    ];
    for lang in LANGS {
        // 電源が戻らない
        let mut app = listed(lang, &[]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                created(&id(KEYBOARD)),
                service("restarted"),
                power("timeout"),
            ],
        );
        assert_shows(&mut app, lang, TextId::FirstConnectWait);
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        assert_nowhere(&mut app, lang, unpromised);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        assert_rows(&mut app, lang, &[(KEYBOARD, Row::Finishing)]);
        assert!(connection(&complete(&mut app)).is_none());
        assert_rows(&mut app, lang, &[(KEYBOARD, Row::Unconnected)]);
        to_result(&mut app, KEYBOARD);
        assert_shows(&mut app, lang, TextId::FirstConnectPowerOff);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectWait]);

        // 前に書いた対象が残っていて、別のデバイスの書き込みで停止に失敗した
        let mut app = ended(lang, KEYBOARD, ConnectState::Failed);
        write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![failed(&id(MOUSE)), service("stop_failed"), power("ok")],
        );
        to_result(&mut app, KEYBOARD);
        assert_shows_filled(&mut app, lang, TextId::OtherProcessing, &name_of(MOUSE));
        assert_nowhere(&mut app, lang, unpromised);
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectPending);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
        to_result(&mut app, MOUSE);
        assert_shows(&mut app, lang, TextId::ServiceStopFailed);
    }
}

// T-1729、K-18
#[test]
fn the_attempt_and_the_line_are_shown_on_each_device() {
    for lang in LANGS {
        let (mut app, session) = connecting_with_queue(lang, MOUSE, &[KEYBOARD]);
        report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
        for id in [
            TextId::FirstConnect,
            TextId::ConnectingClose,
            TextId::StopStopsQueue,
        ] {
            assert_shows(&mut app, lang, id);
        }
        assert!(has_button(&mut app, lang, TextId::StopConnecting));
        for button in [TextId::ConnectAgain, TextId::WriteAgain, TextId::Retry] {
            assert!(!has_button(&mut app, lang, button), "{button:?}");
        }

        // 詳細にも経過が出る
        to_main(&mut app);
        focus_device(&mut app, MOUSE);
        for width in [80, 120] {
            let detail = detail(&mut app, width);
            assert!(contains_text(&detail, text(lang, TextId::Connecting)));
        }

        // 順番待ちの側には、何を待っているかと、先に試すとどうなるかが 1 つの文で出る
        to_result(&mut app, KEYBOARD);
        assert_shows_queued(&mut app, lang, MOUSE);
        assert_nowhere(
            &mut app,
            lang,
            &[|| TextId::OtherConnecting, || TextId::FirstConnect],
        );
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
        assert!(!has_button(&mut app, lang, TextId::StopConnecting));

        // 順番が来たら、開いているモーダルもそのまま進む
        let effects = end_with(&mut app, session, MOUSE, ConnectState::Connected);
        let session = connects(&effects, KEYBOARD);
        report(&mut app, session, &id(KEYBOARD), ConnectState::Connecting);
        assert_eq!(app.modals(), [ScreenId::Result]);
        assert_eq!(target(&app).as_deref(), Some(KEYBOARD));
        assert_shows(&mut app, lang, TextId::FirstConnect);
        assert_nowhere(&mut app, lang, &[|| TextId::StopStopsQueue]);
        end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
        for device in [MOUSE, KEYBOARD] {
            to_result(&mut app, device);
            assert_shows(&mut app, lang, TextId::FirstConnectDone);
            assert_shows(&mut app, lang, TextId::Reconnected);
            for button in [TextId::ConnectAgain, TextId::StopConnecting] {
                assert!(!has_button(&mut app, lang, button));
            }
        }
    }
}

#[track_caller]
fn assert_shows_queued(app: &mut App, lang: Lang, trying: &str) {
    assert_shows_filled(app, lang, TextId::FirstConnectQueued, &name_of(trying));
}

// T-1736: 押せないボタンを案内しない
#[test]
fn guidance_while_connecting_is_about_that_device() {
    for lang in LANGS {
        let mut app = ended(lang, MOUSE, ConnectState::PowerOff);
        let session = write_and_connect(&mut app, lang, KEYBOARD);
        report(&mut app, session, &id(KEYBOARD), ConnectState::Connecting);
        assert_shows(&mut app, lang, TextId::FirstConnect);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectPowerOff]);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        // もう片方の結果には、案内と、それに合うボタンがある
        to_result(&mut app, MOUSE);
        assert_warns(&mut app, lang, TextId::FirstConnectPowerOff);
        assert_shows(&mut app, lang, TextId::ConnectPowerOff);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
        assert_shows_filled(&mut app, lang, TextId::OtherConnecting, &name_of(KEYBOARD));

        // 最後の結果が届いてから終わるまでの間
        let (mut app, session) = connecting(lang, MOUSE);
        report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
        report(&mut app, session, &id(MOUSE), ConnectState::KeyRejected);
        assert_shows(&mut app, lang, TextId::FirstConnect);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        finish_connecting(&mut app, session);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnect]);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
    }
}

/// 終わったときの状態ごとの、（状態、短い文、今すること、出さない文、もう一度接続できるか）。
type Outcome = (ConnectState, fn() -> TextId, Ids, Ids, bool);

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
        &[|| TextId::FirstConnectPending, || TextId::FirstConnectHelp],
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
        &[|| TextId::FirstConnectManually, || TextId::ConnectCommand],
        &[],
        true,
    ),
];

#[track_caller]
fn assert_outcome(app: &mut App, lang: Lang, device: &str, outcome: &Outcome) {
    let (state, label, actions, hidden, can_retry) = outcome;
    to_result(app, device);
    assert_shows(app, lang, label());
    for action in *actions {
        assert_shows(app, lang, action());
        assert_eq!(times(app, lang, action()), 1, "同じ文が 2 回出ている");
    }
    assert_nowhere(app, lang, hidden);
    assert_eq!(has_button(app, lang, TextId::ConnectAgain), *can_retry);
    assert!(!has_button(app, lang, TextId::StopConnecting));

    // コマンドを示すのは、アプリからは試せないときだけ
    let command = joined(&[format!("bluetoothctl connect {device}")]);
    assert_eq!(
        whole(app).contains(&command),
        *state == ConnectState::Unavailable
    );
    let row = if *can_retry {
        Row::Unconnected
    } else {
        Row::Done
    };
    assert_rows(app, lang, &[(device, row)]);
}

// T-1730
#[test]
fn every_outcome_tells_the_state_and_what_to_do() {
    for lang in LANGS {
        for outcome in &OUTCOMES {
            let mut app = ended(lang, KEYBOARD, outcome.0);
            assert_outcome(&mut app, lang, KEYBOARD, outcome);
        }
    }
}

// N-1104（T-1735 の代わり）: 続けて処理しても、デバイスごとの結果に、それぞれの対処が出る
#[test]
fn each_device_keeps_its_own_remedy() {
    for lang in LANGS {
        for first in &OUTCOMES {
            for second in &OUTCOMES {
                let mut app = ended(lang, KEYBOARD, first.0);
                let session = write_and_connect(&mut app, lang, MOUSE);
                let effects = end_with(&mut app, session, MOUSE, second.0);
                // 前に試したものは、再起動しても自動では試し直さない
                assert!(connection(&effects).is_none());
                assert_outcome(&mut app, lang, KEYBOARD, first);
                assert_outcome(&mut app, lang, MOUSE, second);
            }
        }
    }
}

const COMPLETION_AND_WAITING: Ids = &[
    || TextId::FirstConnectDone,
    || TextId::FirstConnectWait,
    || TextId::FirstConnectSoon,
    || TextId::OtherProcessing,
];

// T-1738、K-19
#[test]
fn completion_is_told_only_after_the_helper_has_ended() {
    for lang in LANGS {
        // 対象は補助コマンドがつなぎ直した。使用中だった別のデバイスは、まだ
        let mut app = listed(lang, &[MOUSE, KEYBOARD]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(KEYBOARD), "dropped_invalid", TIME),
                service("restarted"),
                power("ok"),
                reconnect(KEYBOARD, "connected"),
                reconnect(MOUSE, "trying"),
            ],
        );
        assert_nowhere(&mut app, lang, COMPLETION_AND_WAITING);
        send(&mut app, vec![reconnect(MOUSE, "failed")]);
        assert_nowhere(&mut app, lang, COMPLETION_AND_WAITING);
        assert!(connection(&complete(&mut app)).is_none());
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_warns(&mut app, lang, TextId::WakeDeviceHelp);
        // §6.5 の順
        assert_above(
            &mut app,
            lang,
            TextId::FirstConnectDone,
            TextId::WakeDeviceHelp,
        );

        // 前に済んだデバイスの結果を、別のデバイスの後処理中に開く
        let mut app = ended(lang, KEYBOARD, ConnectState::Connected);
        write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![failed(&id(MOUSE)), service("stop_failed"), power("ok")],
        );
        to_result(&mut app, KEYBOARD);
        assert_nowhere(&mut app, lang, COMPLETION_AND_WAITING);
        complete(&mut app);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        to_result(&mut app, MOUSE);
        assert_shows(&mut app, lang, TextId::ServiceStopFailed);
    }
}

// K-19: 順番待ちのデバイスを、別のデバイスの後処理中に開く
#[test]
fn a_device_in_line_is_promised_a_connection_while_another_is_finishing() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        write_only(&mut app, lang, KEYBOARD);
        write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(&id(MOUSE)), service("restarted"), power("ok")],
        );
        to_result(&mut app, KEYBOARD);
        assert_shows(&mut app, lang, TextId::FirstConnectSoon);
        assert_nowhere(&mut app, lang, &[|| TextId::OtherProcessing]);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        assert_rows(
            &mut app,
            lang,
            &[(MOUSE, Row::Waiting), (KEYBOARD, Row::Waiting)],
        );
        connects(&complete(&mut app), MOUSE);
    }
}

// T-1738: 対象でなければ、最初の接続が要らないことだけを伝える
#[test]
fn a_device_that_needs_no_first_connection_is_not_told_to_connect() {
    for lang in LANGS {
        let mut app = listed(lang, &[KEYBOARD]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(KEYBOARD), "kept", TIME),
                service("restarted"),
                power("timeout"),
            ],
        );
        assert_nowhere(&mut app, lang, COMPLETION_AND_WAITING);
        // 対象でなくても、アダプターの電源が戻らないことは分かる
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        complete(&mut app);
        assert_shows(&mut app, lang, TextId::PowerNotRestored);
        assert_shows(&mut app, lang, TextId::NoFirstConnect);
        assert_nowhere(&mut app, lang, COMPLETION_AND_WAITING);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectPowerOff]);
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
    }
}

// T-1740: 終わったのか、まだ操作が要るのかが分からなくならないようにする
#[test]
fn completion_is_not_told_while_a_restart_is_needed() {
    for lang in LANGS {
        let replaced_after_connecting = || {
            let mut app = ended(lang, KEYBOARD, ConnectState::Connected);
            assert_shows(&mut app, lang, TextId::FirstConnectDone);
            replace_only(&mut app, lang, MOUSE);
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
                || TextId::NoFirstConnect,
                || TextId::FirstConnectAfterRestart,
            ],
        );
        assert!(connection(&restart_now(&mut app, lang)).is_none());
        assert_shows(&mut app, lang, TextId::NoFirstConnect);
        assert_rows(&mut app, lang, &[(MOUSE, Row::Done), (KEYBOARD, Row::Done)]);
        assert!(quits(&press(&mut app, KeyCode::Char('q'))));
        assert_quits_only_on_the_second_press(&mut replaced_after_connecting(), lang, "再起動前");

        let mut app = ended_without_systemd(lang, KEYBOARD, ConnectState::Connected);
        replace_only(&mut app, lang, MOUSE);
        assert_manual_restart_is_needed(&mut app, lang, "systemd でない環境");
    }
}

// ---- もう一度接続する、やめる ----

// T-1731
#[test]
fn trying_again_needs_no_authentication_and_skips_what_is_done() {
    let lang = Lang::Ja;
    let (mut app, first) = connecting_with_queue(lang, MOUSE, &[SPEAKER, KEYBOARD]);
    let effects = end_with(&mut app, first, MOUSE, ConnectState::Failed);
    let second = connects(&effects, SPEAKER);
    let effects = end_with(&mut app, second, SPEAKER, ConnectState::Connected);
    let third = connects(&effects, KEYBOARD);
    end_with(&mut app, third, KEYBOARD, ConnectState::Ready);

    to_result(&mut app, MOUSE);
    let effects = push_button(&mut app, lang, TextId::ConnectAgain);
    assert!(!runs_helper(&effects), "認証が要る");
    assert_eq!(connection(&effects), Some((third + 1, MOUSE.to_owned())));
    let effects = end_with(&mut app, third + 1, MOUSE, ConnectState::Failed);
    assert!(connection(&effects).is_none(), "済んだものを試し直した");
}

// T-1732
#[test]
fn stopping_and_starting_again_ignores_what_the_old_session_reports() {
    for lang in LANGS {
        let (mut app, old) = connecting(lang, MOUSE);
        report(&mut app, old, &id(MOUSE), ConnectState::Connecting);
        let effects = push_button(&mut app, lang, TextId::StopConnecting);
        assert!(stops_connecting(&effects) && !runs_helper(&effects));
        assert_eq!(app.modals(), [ScreenId::Result], "モーダルは開いたまま");
        // やめた後は、待っても進まない
        assert_shows(&mut app, lang, TextId::ConnectNotYet);
        assert!(!has_button(&mut app, lang, TextId::StopConnecting));

        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        let new = connects(&effects, MOUSE);
        assert_eq!(new, old + 1);
        report(&mut app, new, &id(MOUSE), ConnectState::Connecting);
        // 前の接続の後始末が、後から届く
        report(&mut app, old, &id(MOUSE), ConnectState::Connected);
        report(&mut app, old, &id(MOUSE), ConnectState::Waiting);
        assert!(finish_connecting(&mut app, old).is_empty());
        assert!(has_button(&mut app, lang, TextId::StopConnecting));
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectDone]);
        end_with(&mut app, new, MOUSE, ConnectState::Failed);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));
    }
}

// N-801: 中止した直後に「つながった」と届いたら、始め直していなければ使う（設計書 §5.4）
#[test]
fn a_connection_made_just_before_stopping_is_not_lost() {
    for lang in LANGS {
        let (mut app, session) = connecting(lang, MOUSE);
        report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
        push_button(&mut app, lang, TextId::StopConnecting);
        report(&mut app, session, &id(MOUSE), ConnectState::Connected);
        finish_connecting(&mut app, session);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_rows(&mut app, lang, &[(MOUSE, Row::Done)]);

        // 書き直した後に届いたものは、新しい設定の結果ではない
        let (mut app, session) = connecting(lang, MOUSE);
        push_button(&mut app, lang, TextId::StopConnecting);
        write_only(&mut app, lang, MOUSE);
        report(&mut app, session, &id(MOUSE), ConnectState::Connected);
        assert_rows(&mut app, lang, &[(MOUSE, Row::NeedsRestart)]);
    }
}

/// 待っても変わらない結果の、（状態、短い文、残る対処）。
type Settled = (ConnectState, fn() -> TextId, fn() -> TextId);

const SETTLED: [Settled; 4] = [
    (
        ConnectState::KeyRejected,
        || TextId::ConnectKeyRejected,
        || TextId::KeyRejectedHelp,
    ),
    (
        ConnectState::NotFound,
        || TextId::ConnectNotFound,
        || TextId::FirstConnectNotFound,
    ),
    (
        ConnectState::PowerOff,
        || TextId::ConnectPowerOff,
        || TextId::FirstConnectPowerOff,
    ),
    (
        ConnectState::Unavailable,
        || TextId::ConnectUnavailable,
        || TextId::FirstConnectManually,
    ),
];

#[track_caller]
fn assert_settled(app: &mut App, lang: Lang, (_, label, help): Settled) {
    assert_shows(app, lang, label());
    assert_eq!(times(app, lang, help()), 1, "対処が残っていない");
    assert_nowhere(app, lang, &[|| TextId::ConnectNotYet]);
}

// T-1739、C-20: 待っても変わらない結果は、次に試すまで残す
#[test]
fn stopping_keeps_what_is_settled_and_its_remedy() {
    for lang in LANGS {
        for settled in SETTLED {
            let (mut app, session) = connecting(lang, MOUSE);
            report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
            report(&mut app, session, &id(MOUSE), settled.0);
            push_button(&mut app, lang, TextId::StopConnecting);
            assert_settled(&mut app, lang, settled);
            // 後始末の知らせが届いても変わらない
            report(&mut app, session, &id(MOUSE), ConnectState::Waiting);
            finish_connecting(&mut app, session);
            assert_settled(&mut app, lang, settled);

            // 次は試し直す
            connects(&push_button(&mut app, lang, TextId::ConnectAgain), MOUSE);
            assert_nowhere(&mut app, lang, &[settled.1]);
        }
        // 巡回の途中の「応答がありません」は、まだ決まっていない
        let (mut app, session) = connecting(lang, MOUSE);
        report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
        report(&mut app, session, &id(MOUSE), ConnectState::Failed);
        push_button(&mut app, lang, TextId::StopConnecting);
        assert_shows(&mut app, lang, TextId::ConnectNotYet);
        assert_nowhere(&mut app, lang, &[|| TextId::ConnectFailed]);
    }
}

// T-1739、C-20: 別のデバイスの書き込みで中断したときも同じ
#[test]
fn another_write_keeps_what_is_settled_and_its_remedy() {
    for lang in LANGS {
        for settled in SETTLED {
            let mut app = ended(lang, MOUSE, settled.0);
            let session = write_and_connect(&mut app, lang, KEYBOARD);
            report(&mut app, session, &id(KEYBOARD), ConnectState::Connecting);
            review(&mut app, lang, SPEAKER);
            let effects = push_button(&mut app, lang, TextId::WriteOnly);
            assert_stops_before_running(&effects);
            helper_exits(&mut app, 126, false, false);
            to_result(&mut app, MOUSE);
            assert_settled(&mut app, lang, settled);
            to_result(&mut app, KEYBOARD);
            assert_shows(&mut app, lang, TextId::ConnectNotYet);
        }
    }
}

// T-1733
#[test]
fn focus_stays_on_the_same_button_and_falls_back_to_close() {
    for lang in LANGS {
        let mut app = ended(lang, MOUSE, ConnectState::Failed);
        to_result(&mut app, MOUSE);
        assert_eq!(focused_button(&mut app), text(lang, TextId::Back));

        // 間の［もう一度接続する］が消えても、［書き込み直す］のまま
        focus_button(&mut app, lang, TextId::WriteAgain);
        app.update(connected_in_bluez(&[MOUSE]));
        assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
        assert_eq!(focused_button(&mut app), text(lang, TextId::WriteAgain));

        // フォーカスしていたボタンが消えたら［閉じる］
        let (mut app, session) = connecting(lang, MOUSE);
        focus_button(&mut app, lang, TextId::StopConnecting);
        end_with(&mut app, session, MOUSE, ConnectState::Connected);
        assert_eq!(focused_button(&mut app), text(lang, TextId::Back));
    }
}

// T-1734
#[test]
fn a_connection_made_elsewhere_counts_only_when_the_state_can_be_trusted() {
    let lang = Lang::Ja;
    let device = KEYBOARD;

    // 試行が終わった後なら使う（デスクトップの設定から接続した場合など）
    let mut app = ended(lang, device, ConnectState::Failed);
    app.update(connected_in_bluez(&[device]));
    assert!(!has_button(&mut app, lang, TextId::ConnectAgain));
    assert_shows(&mut app, lang, TextId::FirstConnectDone);

    // 接続を試している間は使わない
    let (mut app, session) = connecting(lang, device);
    report(&mut app, session, &id(device), ConnectState::Connecting);
    app.update(connected_in_bluez(&[device]));
    end_with(&mut app, session, device, ConnectState::Failed);
    assert!(has_button(&mut app, lang, TextId::ConnectAgain));

    // 途中でやめてから、次に試すまでの間は使わない
    let (mut app, session) = connecting(lang, device);
    report(&mut app, session, &id(device), ConnectState::Connecting);
    push_button(&mut app, lang, TextId::StopConnecting);
    app.update(connected_in_bluez(&[device]));
    connects(&push_button(&mut app, lang, TextId::ConnectAgain), device);

    // 再起動がまだ必要な間は使わない
    let mut app = listed(lang, &[]);
    write_only(&mut app, lang, device);
    app.update(connected_in_bluez(&[device]));
    connects(&restart_now(&mut app, lang), device);
}

// T-1734、C-17: 鍵の拒否の直後は、下位の接続がまだ残っている
#[test]
fn a_rejected_key_is_not_taken_as_connected() {
    for lang in LANGS {
        let rejected_but_linked = || {
            let mut app = ended(lang, KEYBOARD, ConnectState::KeyRejected);
            to_main(&mut app);
            app.update(connected_in_bluez(&[KEYBOARD]));
            to_result(&mut app, KEYBOARD);
            app
        };
        let mut app = rejected_but_linked();
        assert_shows(&mut app, lang, TextId::ConnectKeyRejected);
        assert_nowhere(&mut app, lang, &[|| TextId::FirstConnectDone]);
        assert_quits_only_on_the_second_press(&mut rejected_but_linked(), lang, "鍵の拒否");

        // もう一度試せば済みになる
        let session = connects(&push_button(&mut app, lang, TextId::ConnectAgain), KEYBOARD);
        end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
        assert_shows(&mut app, lang, TextId::FirstConnectDone);
        assert_nowhere(&mut app, lang, &[|| TextId::ConnectKeyRejected]);
    }
}

// T-1734、C-18: キーを押して戻した後も、警告が残り続けないようにする
#[test]
fn a_device_that_came_back_later_is_no_longer_warned_about() {
    for lang in LANGS {
        let mut app = listed(lang, &[MOUSE]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                created(&id(KEYBOARD)),
                service("restarted"),
                power("ok"),
                reconnect(MOUSE, "failed"),
            ],
        );
        let session = connects(&complete(&mut app), KEYBOARD);
        assert_warns(&mut app, lang, TextId::WakeDeviceHelp);
        // ほかのデバイスの接続を試している間の状態は使わない
        app.update(connected_in_bluez(&[MOUSE]));
        assert_warns(&mut app, lang, TextId::WakeDeviceHelp);

        end_with(&mut app, session, KEYBOARD, ConnectState::Ready);
        to_main(&mut app);
        app.update(connected_in_bluez(&[MOUSE]));
        to_result(&mut app, KEYBOARD);
        assert_eq!(times(&mut app, lang, TextId::Reconnected), 1);
        assert_nowhere(
            &mut app,
            lang,
            &[|| TextId::WakeDevice, || TextId::WakeDeviceHelp],
        );
    }
}

// ---- 操作の組み合わせ（設計書 §6.6） ----

// N-701、K-14
#[test]
fn closing_keeps_connecting_and_enter_returns_to_the_same_modal() {
    for lang in LANGS {
        let (mut app, session) = connecting(lang, MOUSE);
        report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
        let before = whole(&mut app);
        for close in [KeyCode::Esc, KeyCode::Enter] {
            assert_eq!(focused_button(&mut app), text(lang, TextId::Back));
            assert!(!stops_connecting(&press(&mut app, close)));
            assert_main(&app);
            assert_row(&mut app, lang, MOUSE, Row::Connecting);
            press(&mut app, KeyCode::Enter);
            assert_eq!(app.modals(), [ScreenId::Result]);
            assert_eq!(whole(&mut app), before);
        }
        // 戻ったモーダルから中止できる
        assert!(stops_connecting(&push_button(
            &mut app,
            lang,
            TextId::StopConnecting
        )));
        assert_rows(&mut app, lang, &[(MOUSE, Row::Unconnected)]);
    }
}

// C-11、K-1、K-15
#[test]
fn reading_another_location_keeps_the_attempt_and_the_line() {
    for lang in LANGS {
        for registry in [four_devices(), FakeRegistry::dual()] {
            let (mut app, session) = connecting_with_queue(lang, MOUSE, &[KEYBOARD]);
            report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
            let mut effects = to_main(&mut app);
            effects.extend(press(&mut app, KeyCode::Char('o')));
            effects.extend(press(&mut app, KeyCode::Enter));
            effects.extend(press(&mut app, KeyCode::Enter));
            assert!(load_effect(&effects).is_some());
            effects.extend(app.update(Event::Loaded(Ok(loaded(&registry)))));
            effects.extend(app.update(Event::Bluez(Some(bluez(&[])))));
            assert!(!stops_connecting(&effects));
            assert_rows(
                &mut app,
                lang,
                &[(MOUSE, Row::Connecting), (KEYBOARD, Row::Waiting)],
            );

            // 順番が来ても、モーダルは開かない
            let effects = end_with(&mut app, session, MOUSE, ConnectState::Connected);
            let session = connects(&effects, KEYBOARD);
            assert_main(&app);
            end_with(&mut app, session, KEYBOARD, ConnectState::Failed);
            assert_rows(
                &mut app,
                lang,
                &[(MOUSE, Row::Done), (KEYBOARD, Row::Unconnected)],
            );
            to_result(&mut app, KEYBOARD);
            assert_shows(&mut app, lang, TextId::ConnectFailed);
        }
    }
}

// C-12、K-5、K-6
#[test]
fn writing_while_connecting_stops_it_before_the_authentication() {
    for lang in LANGS {
        for button in [|| TextId::WriteOnly, || TextId::WriteAndRestart] {
            let (mut app, session) = connecting(lang, KEYBOARD);
            report(&mut app, session, &id(KEYBOARD), ConnectState::Connecting);
            to_main(&mut app);
            to_confirm(&mut app, MOUSE);
            // 承認の前に分かる。確認を開いただけでは中止しない
            assert_shows_filled(&mut app, lang, TextId::ConfirmAborts, &name_of(KEYBOARD));
            assert_nowhere(&mut app, lang, &[|| TextId::ConfirmAbortsQueue]);
            let effects = push_button(&mut app, lang, button());
            assert_stops_before_running(&effects);

            // 認証を取り消しても、自動では再開しない
            assert!(connection(&helper_exits(&mut app, 126, false, false)).is_none());
            assert!(finish_connecting(&mut app, session).is_empty());
            assert_rows(&mut app, lang, &[(KEYBOARD, Row::Unconnected)]);
            to_result(&mut app, KEYBOARD);
            // 書き直さずに、もう一度試せる
            let effects = push_button(&mut app, lang, TextId::ConnectAgain);
            assert!(!runs_helper(&effects));
            assert_eq!(connection(&effects), Some((session + 1, KEYBOARD.into())));
        }
    }
}

// N-802: 中止する接続がなくなっただけなら、確認のフォーカスを戻さない（設計書 §5.3）
#[test]
fn the_confirmation_follows_the_attempt_that_would_be_stopped() {
    for lang in LANGS {
        let (mut app, session) = connecting(lang, KEYBOARD);
        to_main(&mut app);
        to_confirm(&mut app, MOUSE);
        focus_button(&mut app, lang, TextId::WriteAndRestart);
        end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
        assert_nowhere(&mut app, lang, &[|| TextId::ConfirmAborts]);
        assert_eq!(
            focused_button(&mut app),
            text(lang, TextId::WriteAndRestart)
        );

        // 置き換えになると分かったら、確かめ直してもらう
        app.update(Event::Bluez(Some(bluez(&[MOUSE]))));
        assert_shows(&mut app, lang, TextId::ConfirmReplace);
        assert_eq!(focused_button(&mut app), text(lang, TextId::Back));
    }
}

// K-7
#[test]
fn connecting_again_stops_another_attempt_but_keeps_the_line() {
    for lang in LANGS {
        let mut app = ended(lang, MOUSE, ConnectState::Failed);
        write_only(&mut app, lang, KEYBOARD);
        let old = write_and_connect(&mut app, lang, SPEAKER);
        report(&mut app, old, &id(SPEAKER), ConnectState::Connecting);
        to_result(&mut app, MOUSE);
        assert_shows_filled(&mut app, lang, TextId::OtherConnecting, &name_of(SPEAKER));
        let effects = push_button(&mut app, lang, TextId::ConnectAgain);
        assert!(!runs_helper(&effects));
        let new = connects(&effects, MOUSE);
        assert_rows(
            &mut app,
            lang,
            &[
                (MOUSE, Row::Connecting),
                (SPEAKER, Row::Unconnected),
                (KEYBOARD, Row::Waiting),
            ],
        );
        // 中止した側の「つながった」は使い、ほかの知らせは使わない
        report(&mut app, old, &id(SPEAKER), ConnectState::Connected);
        assert!(finish_connecting(&mut app, old).is_empty());
        assert_rows(
            &mut app,
            lang,
            &[(MOUSE, Row::Connecting), (SPEAKER, Row::Done)],
        );
        let effects = end_with(&mut app, new, MOUSE, ConnectState::Failed);
        let last = connects(&effects, KEYBOARD);
        let effects = end_with(&mut app, last, KEYBOARD, ConnectState::Failed);
        assert!(connection(&effects).is_none());
    }
}

// K-16
#[test]
fn stopping_also_cancels_the_line_until_the_next_restart() {
    for lang in LANGS {
        let (mut app, session) = connecting_with_queue(lang, MOUSE, &[KEYBOARD]);
        report(&mut app, session, &id(MOUSE), ConnectState::Connecting);
        assert_shows(&mut app, lang, TextId::StopStopsQueue);
        push_button(&mut app, lang, TextId::StopConnecting);
        assert!(finish_connecting(&mut app, session).is_empty());
        let unconnected = [(MOUSE, Row::Unconnected), (KEYBOARD, Row::Unconnected)];
        assert_rows(&mut app, lang, &unconnected);
        to_result(&mut app, KEYBOARD);
        assert_shows(&mut app, lang, TextId::FirstConnectPending);
        assert!(has_button(&mut app, lang, TextId::ConnectAgain));

        // 次の再起動の後に、まだ試していない側だけが続く
        let session = write_and_connect(&mut app, lang, SPEAKER);
        let effects = end_with(&mut app, session, SPEAKER, ConnectState::Connected);
        let session = connects(&effects, KEYBOARD);
        let effects = end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
        assert!(
            connection(&effects).is_none(),
            "中止したものを自動で再開した"
        );
    }
}

// K-17
#[test]
fn writing_a_third_device_stops_the_attempt_and_postpones_the_line() {
    for lang in LANGS {
        let (mut app, old) = connecting_with_queue(lang, MOUSE, &[KEYBOARD]);
        report(&mut app, old, &id(MOUSE), ConnectState::Connecting);
        to_main(&mut app);
        to_confirm(&mut app, SPEAKER);
        assert_shows_filled(&mut app, lang, TextId::ConfirmAborts, &name_of(MOUSE));
        assert_shows(&mut app, lang, TextId::ConfirmAbortsQueue);
        assert_stops_before_running(&push_button(&mut app, lang, TextId::WriteAndRestart));
        assert!(finish_connecting(&mut app, old).is_empty());
        send(
            &mut app,
            vec![
                json!({"event": "ready", "version": 1}),
                created(&id(SPEAKER)),
                service("restarted"),
                power("ok"),
            ],
        );
        let session = connects(&complete(&mut app), SPEAKER);
        assert_rows(
            &mut app,
            lang,
            &[
                (SPEAKER, Row::Connecting),
                (KEYBOARD, Row::Waiting),
                (MOUSE, Row::Unconnected),
            ],
        );
        let effects = end_with(&mut app, session, SPEAKER, ConnectState::Failed);
        let session = connects(&effects, KEYBOARD);
        let effects = end_with(&mut app, session, KEYBOARD, ConnectState::Failed);
        assert!(
            connection(&effects).is_none(),
            "中止したものを自動で再開した"
        );
        // 中止された側は、書き直さずに試せる
        to_result(&mut app, MOUSE);
        connects(&push_button(&mut app, lang, TextId::ConnectAgain), MOUSE);
    }
}

// K-18
#[test]
fn a_device_in_line_can_be_tried_first() {
    for lang in LANGS {
        let (mut app, old) = connecting_with_queue(lang, MOUSE, &[KEYBOARD, SPEAKER]);
        report(&mut app, old, &id(MOUSE), ConnectState::Connecting);
        to_result(&mut app, SPEAKER);
        assert_shows_queued(&mut app, lang, MOUSE);
        let new = connects(&push_button(&mut app, lang, TextId::ConnectAgain), SPEAKER);
        assert!(finish_connecting(&mut app, old).is_empty());
        assert_rows(
            &mut app,
            lang,
            &[
                (SPEAKER, Row::Connecting),
                (MOUSE, Row::Unconnected),
                (KEYBOARD, Row::Waiting),
            ],
        );
        let effects = end_with(&mut app, new, SPEAKER, ConnectState::Connected);
        let last = connects(&effects, KEYBOARD);
        let effects = end_with(&mut app, last, KEYBOARD, ConnectState::Connected);
        assert!(connection(&effects).is_none());
    }
}

// K-21
#[test]
fn the_line_waits_for_the_power_and_goes_on_after_one_is_tried() {
    for lang in LANGS {
        let mut app = listed(lang, &[]);
        write_only(&mut app, lang, KEYBOARD);
        write(&mut app, lang, MOUSE, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(&id(MOUSE)), service("restarted"), power("timeout")],
        );
        assert!(connection(&complete(&mut app)).is_none());
        assert_rows(
            &mut app,
            lang,
            &[(MOUSE, Row::Unconnected), (KEYBOARD, Row::Unconnected)],
        );
        for device in [MOUSE, KEYBOARD] {
            to_result(&mut app, device);
            assert_shows(&mut app, lang, TextId::FirstConnectPowerOff);
            assert_shows(&mut app, lang, TextId::PowerNotRestored);
        }
        // 電源を入れてから、順番待ちの後ろの 1 台を試す
        let session = connects(&push_button(&mut app, lang, TextId::ConnectAgain), KEYBOARD);
        assert_nowhere(&mut app, lang, &[|| TextId::PowerNotRestored]);
        let effects = end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
        let session = connects(&effects, MOUSE);
        let effects = end_with(&mut app, session, MOUSE, ConnectState::Connected);
        assert!(connection(&effects).is_none());
    }
}

// K-22
#[test]
fn restarting_for_one_device_stops_the_attempt_of_another() {
    for lang in LANGS {
        let mut app = ended(lang, MOUSE, ConnectState::Failed);
        write_only(&mut app, lang, KEYBOARD);
        write_only(&mut app, lang, SPEAKER);
        to_result(&mut app, MOUSE);
        let old = connects(&push_button(&mut app, lang, TextId::ConnectAgain), MOUSE);
        report(&mut app, old, &id(MOUSE), ConnectState::Connecting);

        to_result(&mut app, SPEAKER);
        assert_shows_filled(&mut app, lang, TextId::OtherConnecting, &name_of(MOUSE));
        let effects = push_button(&mut app, lang, TextId::RestartNow);
        assert_stops_before_running(&effects);
        assert_eq!(request(&effects)["action"], "restart");
        assert!(finish_connecting(&mut app, old).is_empty());
        let session = connects(&finish_restart(&mut app), SPEAKER);
        assert_rows(
            &mut app,
            lang,
            &[
                (SPEAKER, Row::Connecting),
                (KEYBOARD, Row::Waiting),
                (MOUSE, Row::Unconnected),
            ],
        );
        let effects = end_with(&mut app, session, SPEAKER, ConnectState::Connected);
        let session = connects(&effects, KEYBOARD);
        let effects = end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
        assert!(
            connection(&effects).is_none(),
            "中止したものを自動で再開した"
        );
    }
}

// C-13
#[test]
fn writing_a_connected_device_again_decides_the_target_anew() {
    for (services, is_target) in [("kept", false), ("dropped_invalid", true)] {
        let mut app = ended(Lang::Ja, KEYBOARD, ConnectState::Connected);
        write(&mut app, Lang::Ja, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(KEYBOARD), services, TIME),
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
    let lang = Lang::Ja;
    let mut app = ended(lang, MOUSE, ConnectState::Connected);
    write_only(&mut app, lang, KEYBOARD);
    let session = connects(&restart_now(&mut app, lang), KEYBOARD);
    let effects = end_with(&mut app, session, KEYBOARD, ConnectState::Connected);
    assert!(connection(&effects).is_none(), "済んだものを試し直した");
}

// N-803: 遅れて届いた前の補助コマンドの終了通知を、次の書き込みの失敗と取り違えない
#[test]
fn a_late_exit_of_the_previous_helper_does_not_end_the_next_one() {
    let lang = Lang::Ja;
    let mut app = listed(lang, &[]);
    write(&mut app, lang, MOUSE, TextId::WriteOnly);
    send(
        &mut app,
        vec![
            created(&id(MOUSE)),
            service("skipped"),
            json!({"event": "done"}),
        ],
    );
    write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
    helper_exits(&mut app, 0, true, true);
    assert!(matches!(app.screen(), ScreenId::Writing));
    send(
        &mut app,
        vec![created(&id(KEYBOARD)), service("restarted"), power("ok")],
    );
    connects(&complete(&mut app), KEYBOARD);
}

// ---- 起動の失敗が残っている間（K-23、K-24） ----

fn start_failed(is_scheduled: bool) -> Value {
    json!({"event": "service", "result": "start_failed", "retry_scheduled": is_scheduled})
}

/// サービスが止まっていることと、次にすることが、結果に出ていること。
#[track_caller]
fn assert_start_failure_is_told(app: &mut App, lang: Lang, is_scheduled: bool) {
    assert_shows(app, lang, TextId::ServiceStartFailed);
    assert_eq!(
        times(app, lang, TextId::StartRetryScheduled),
        usize::from(is_scheduled)
    );
    let shown = whole(app);
    assert!(contains_text(&shown, text(lang, TextId::RestartManually)));
    assert!(shown.contains(SYSTEMD_RESTART), "{shown}");
    assert!(has_button(app, lang, TextId::RestartNow));
    // 止まっているのに、つながっているとも、済んだとも言わない
    assert_nowhere(
        app,
        lang,
        &[|| TextId::Reconnected, || TextId::FirstConnectDone],
    );
}

/// 接続済みのデバイスには、再起動の後に接続するとは言わないこと。
#[track_caller]
fn assert_only_a_restart_is_left(app: &mut App, lang: Lang) {
    assert_eq!(times(app, lang, TextId::RestartAfterConnect), 1);
    assert_nowhere(
        app,
        lang,
        &[
            || TextId::RestartToConnect,
            || TextId::FirstConnectAfterRestart,
        ],
    );
}

/// 起動の失敗の案内が、どこにも残っていないこと。
#[track_caller]
fn assert_start_failure_is_over(app: &mut App, lang: Lang) {
    assert_nowhere(
        app,
        lang,
        &[
            || TextId::ServiceStartFailed,
            || TextId::StartRetryScheduled,
            || TextId::RestartManually,
            || TextId::RestartAfterConnect,
        ],
    );
    assert!(!whole(app).contains(SYSTEMD_RESTART));
    assert!(!has_button(app, lang, TextId::RestartNow));
}

/// `state` で済んだ KEYBOARD を書き直し、書き込みとサービスの起動の両方に失敗した結果。
fn rewrite_and_start_failed(lang: Lang, state: ConnectState, is_scheduled: bool) -> App {
    let mut app = ended(lang, KEYBOARD, state);
    write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
    let events = vec![failed(&id(KEYBOARD)), start_failed(is_scheduled)];
    send(&mut app, events);
    assert!(connection(&complete(&mut app)).is_none());
    app
}

/// ［サービスを再起動］が成功すると、書けなかったことを残して、接続済みの表示に戻ること。
#[track_caller]
fn assert_restart_brings_back_the_connected_device(app: &mut App, lang: Lang) {
    let effects = restart_now(app, lang);
    assert!(connection(&effects).is_none(), "済んだものを接続し直した");
    assert_start_failure_is_over(app, lang);
    assert_shows(app, lang, TextId::ResultFailed);
    assert_shows(app, lang, TextId::FirstConnectDone);
    assert_rows(app, lang, &[(KEYBOARD, Row::NotWritten)]);
    assert!(quits(&press(app, KeyCode::Char('q'))));
}

// N-1105、K-23
#[test]
fn a_failed_start_is_told_even_if_the_device_was_connected() {
    for lang in LANGS {
        for state in [ConnectState::Connected, ConnectState::Ready] {
            for is_scheduled in [true, false] {
                let mut app = rewrite_and_start_failed(lang, state, is_scheduled);
                assert_shows(&mut app, lang, TextId::ResultFailed);
                assert_start_failure_is_told(&mut app, lang, is_scheduled);
                assert_only_a_restart_is_left(&mut app, lang);
                assert!(has_button(&mut app, lang, TextId::Retry));
                assert_rows(&mut app, lang, &[(KEYBOARD, Row::NeedsRestart)]);
                to_result(&mut app, KEYBOARD);
                assert_quits_only_on_the_second_press(&mut app, lang, "起動の失敗");

                let mut app = rewrite_and_start_failed(lang, state, is_scheduled);
                assert_restart_brings_back_the_connected_device(&mut app, lang);
            }
        }
    }
}

// N-1106、K-23: 続けて「書き込みだけ」に失敗しても、サービスは止まったまま
#[test]
fn a_failed_start_is_still_told_after_another_failed_write() {
    for lang in LANGS {
        for is_scheduled in [true, false] {
            let mut app = rewrite_and_start_failed(lang, ConnectState::Connected, is_scheduled);
            write(&mut app, lang, KEYBOARD, TextId::WriteOnly);
            send(&mut app, vec![failed(&id(KEYBOARD)), service("skipped")]);
            assert!(connection(&complete(&mut app)).is_none());
            assert_shows(&mut app, lang, TextId::ResultFailed);
            assert_start_failure_is_told(&mut app, lang, is_scheduled);
            assert_only_a_restart_is_left(&mut app, lang);
            assert_nowhere(&mut app, lang, &[|| TextId::ServiceNotNeeded]);
            assert!(has_button(&mut app, lang, TextId::Retry));
            assert_rows(&mut app, lang, &[(KEYBOARD, Row::NeedsRestart)]);
            to_result(&mut app, KEYBOARD);
            assert_restart_brings_back_the_connected_device(&mut app, lang);
        }
    }
}

// N-1107、K-24: C は接続済みの MOUSE、D は対応サービスを引き継いだ KEYBOARD、B は SPEAKER
#[test]
fn a_failed_start_is_told_on_every_other_device() {
    for lang in LANGS {
        // どのデバイスの結果から再起動しても同じ
        for restarted in [MOUSE, KEYBOARD, SPEAKER] {
            let mut app = listed(lang, &[KEYBOARD]);
            let session = write_and_connect(&mut app, lang, MOUSE);
            end_with(&mut app, session, MOUSE, ConnectState::Connected);
            write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
            send(
                &mut app,
                vec![
                    replaced(&id(KEYBOARD), "kept", TIME),
                    service("restarted"),
                    power("ok"),
                    reconnect(KEYBOARD, "connected"),
                ],
            );
            assert!(connection(&complete(&mut app)).is_none());
            assert_rows(&mut app, lang, &[(MOUSE, Row::Done), (KEYBOARD, Row::Done)]);

            write(&mut app, lang, SPEAKER, TextId::WriteAndRestart);
            send(&mut app, vec![created(&id(SPEAKER)), start_failed(true)]);
            assert!(connection(&complete(&mut app)).is_none());
            assert_rows(
                &mut app,
                lang,
                &[
                    (MOUSE, Row::NeedsRestart),
                    (KEYBOARD, Row::NeedsRestart),
                    (SPEAKER, Row::NeedsRestart),
                ],
            );
            // 詳細でも、つながっているとは言わない
            for device in [MOUSE, KEYBOARD] {
                focus_device(&mut app, device);
                let shown = detail(&mut app, 80);
                assert!(!contains_text(&shown, text(lang, TextId::Reconnected)));
            }
            to_result(&mut app, MOUSE);
            assert_start_failure_is_told(&mut app, lang, true);
            assert_only_a_restart_is_left(&mut app, lang);
            // 最初の接続の対象でなければ、接続の話はしない
            to_result(&mut app, KEYBOARD);
            assert_start_failure_is_told(&mut app, lang, true);
            assert_nowhere(
                &mut app,
                lang,
                &[
                    || TextId::RestartAfterConnect,
                    || TextId::RestartToConnect,
                    || TextId::FirstConnectAfterRestart,
                    || TextId::NoFirstConnect,
                ],
            );

            // 接続を試すのは、まだ試していない SPEAKER だけ
            to_result(&mut app, restarted);
            let session = connects(&restart_now(&mut app, lang), SPEAKER);
            let effects = end_with(&mut app, session, SPEAKER, ConnectState::Connected);
            assert!(connection(&effects).is_none(), "済んだものを接続し直した");
            assert_rows(
                &mut app,
                lang,
                &[
                    (MOUSE, Row::Done),
                    (KEYBOARD, Row::Done),
                    (SPEAKER, Row::Done),
                ],
            );
            for (device, shown) in [
                (MOUSE, TextId::FirstConnectDone),
                (KEYBOARD, TextId::NoFirstConnect),
            ] {
                to_result(&mut app, device);
                assert_start_failure_is_over(&mut app, lang);
                assert_shows(&mut app, lang, shown);
            }
        }
    }
}

// ---- 終了 ----

#[track_caller]
fn assert_quits_only_on_the_second_press(app: &mut App, lang: Lang, place: &str) {
    let q = KeyCode::Char('q');
    let modals = app.modals();
    assert!(!quits(&press(app, q)), "{place}: 1 回目で終了した");
    assert_eq!(app.modals(), modals, "{place}: q で閉じた");
    // 80×24 でも全文が読める
    let shown = joined(&footer(app, 80, 24));
    assert!(
        contains_text(&shown, text(lang, TextId::QuitPending)),
        "{place}: 知らせがない: {shown}"
    );
    // ほかのキーで取り消す
    press(app, KeyCode::Down);
    assert_hides(app, lang, TextId::QuitPending);
    assert!(!quits(&press(app, q)), "{place}: 取り消されていない");
    assert!(quits(&press(app, q)), "{place}: 2 回目で終了しない");
}

// C-15、K-12
#[test]
fn quitting_with_something_left_needs_a_second_press_on_every_screen() {
    for lang in LANGS {
        // 再起動がまだ必要
        let left = || {
            let mut app = listed(lang, &[]);
            write_only(&mut app, lang, KEYBOARD);
            app
        };
        assert_quits_only_on_the_second_press(&mut left(), lang, "結果");

        let mut app = left();
        press(&mut app, KeyCode::Char('?'));
        assert!(matches!(app.screen(), ScreenId::Guide));
        assert_quits_only_on_the_second_press(&mut app, lang, "取得手順");

        let main = || {
            let mut app = left();
            to_main(&mut app);
            app
        };
        assert_quits_only_on_the_second_press(&mut main(), lang, "一覧");

        let confirming = || {
            let mut app = main();
            to_confirm(&mut app, MOUSE);
            app
        };
        assert_quits_only_on_the_second_press(&mut confirming(), lang, "確認");

        let mut app = confirming();
        push_button(&mut app, lang, TextId::WriteOnly);
        helper_exits(&mut app, 126, false, false);
        assert!(matches!(app.screen(), ScreenId::Error));
        assert_quits_only_on_the_second_press(&mut app, lang, "エラー");

        let mut app = main();
        press(&mut app, KeyCode::Char('o'));
        assert_quits_only_on_the_second_press(&mut app, lang, "入手方法");

        let reading = || {
            let mut app = main();
            press(&mut app, KeyCode::Char('o'));
            start_loading(&mut app);
            app
        };
        assert_quits_only_on_the_second_press(&mut reading(), lang, "読み込み中");
        // 候補が 1 つと入力欄なので、Down の後の q は文字になる。1 回目だけを確かめる
        let mut app = reading();
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen(), ScreenId::Location));
        assert!(!quits(&press(&mut app, KeyCode::Char('q'))), "場所の指定");
        assert!(quits(&press(&mut app, KeyCode::Char('q'))), "場所の指定");
        let mut app = reading();
        let mut stale = loaded(&four_devices());
        stale.stale = vec![StaleReason::Hibernated];
        app.update(Event::Loaded(Ok(stale)));
        assert!(matches!(app.screen(), ScreenId::Stale));
        assert_quits_only_on_the_second_press(&mut app, lang, "鮮度の警告");

        // 接続中、順番待ち、接続できなかった後
        let (mut app, _) = connecting(lang, KEYBOARD);
        assert_quits_only_on_the_second_press(&mut app, lang, "接続中");
        let (mut app, session) = connecting_with_queue(lang, MOUSE, &[KEYBOARD]);
        end_with(&mut app, session, MOUSE, ConnectState::Connected);
        assert_quits_only_on_the_second_press(&mut app, lang, "残りが接続中");
        let mut app = ended(lang, KEYBOARD, ConnectState::Failed);
        assert_quits_only_on_the_second_press(&mut app, lang, "未接続");

        // サービスを起動できなかった後
        let mut app = listed(lang, &[KEYBOARD]);
        write(&mut app, lang, KEYBOARD, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![
                replaced(&id(KEYBOARD), "kept", TIME),
                service("start_failed"),
            ],
        );
        complete(&mut app);
        assert_quits_only_on_the_second_press(&mut app, lang, "起動の失敗");

        // Ctrl+C は常に 1 回
        assert!(quits(&ctrl_c(&mut left())));
        let (mut app, _) = connecting(lang, KEYBOARD);
        assert!(quits(&ctrl_c(&mut app)));
    }
}

// N-1705、K-26: Vim 系のキーでも、終了の知らせを取り消す
#[test]
fn aliases_cancel_the_pending_quit() {
    let q = KeyCode::Char('q');
    for lang in LANGS {
        for is_in_list in [true, false] {
            for (alias, _) in ALIASES {
                let mut app = listed(lang, &[]);
                write_only(&mut app, lang, KEYBOARD);
                if is_in_list {
                    to_main(&mut app);
                }
                let modals = app.modals();
                assert!(!quits(&press(&mut app, q)));
                assert_shows(&mut app, lang, TextId::QuitPending);
                assert!(!quits(&app.update(Event::Key(alias))));
                assert_hides(&mut app, lang, TextId::QuitPending);
                assert_eq!(app.modals(), modals, "{alias:?}");
                assert!(!quits(&press(&mut app, q)), "{alias:?}: 取り消されていない");
                assert!(quits(&press(&mut app, q)));
            }
        }
    }
}

// C-16
#[test]
fn quitting_with_nothing_left_needs_one_press() {
    let q = KeyCode::Char('q');
    for state in [ConnectState::Connected, ConnectState::Ready] {
        let mut app = ended(Lang::Ja, KEYBOARD, state);
        assert!(quits(&press(&mut app, q)));
    }
}
