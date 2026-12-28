//! 最初の接続と 1 画面目のテストで共有する部品（QA 所有）。
//!
//! `App` は副作用を持たないので、ここから `busctl` や補助コマンドが動くことはない。
//! 使う側で `acceptance_support` も読み込む。
#![allow(dead_code)]

pub use dualbooth_core::connect::ConnectState;
use unicode_width::UnicodeWidthStr;

use crate::acceptance_support::*;

/// （アダプター、デバイス）のアドレス。
pub type Id = (String, String);

pub fn id(device: &str) -> Id {
    (typical().adapter, device.to_owned())
}

/// `typical` の 3 台に、名前のないデバイスの名前と、もう 1 台を足したもの。
pub fn four_devices() -> FakeRegistry {
    let mut registry = FakeRegistry::typical();
    let key: Vec<u8> = (0x80..0x90).collect();
    registry.adapters[0].classic.push(("0a1b2c000005", key));
    registry
        .names
        .push(("0a1b2c000003", "Example Speaker".to_owned()));
    registry
        .names
        .push(("0a1b2c000005", "Example Gamepad".to_owned()));
    registry
}

/// `four_devices` のアドレス。どれにも名前がある。
pub const MOUSE: &str = "0A:1B:2C:00:00:02";
pub const SPEAKER: &str = "0A:1B:2C:00:00:03";
pub const GAMEPAD: &str = "0A:1B:2C:00:00:05";
pub const KEYBOARD: &str = "C0:FF:EE:00:00:04";

/// `four_devices` での名前。
pub fn name_of(device: &str) -> String {
    four_devices()
        .names
        .iter()
        .find(|(address, _)| colon(address) == device)
        .map(|(_, name)| name.clone())
        .expect("名前のあるデバイスを使う")
}

// ---- 応答 ----

pub const BACKUPS: &str = "/var/lib/dualbooth/backups";

pub fn created(id: &Id) -> Value {
    json!({"event": "device", "adapter": id.0, "address": id.1, "result": "created"})
}

pub fn failed(id: &Id) -> Value {
    json!({"event": "device", "adapter": id.0, "address": id.1, "result": "failed"})
}

pub fn replaced(id: &Id, services: &str, time: &str) -> Value {
    json!({
        "event": "device", "adapter": id.0, "address": id.1, "result": "replaced",
        "backup": format!("{BACKUPS}/{time}/{}/{}/info", id.0, id.1), "services": services
    })
}

pub fn restore(time: &str) -> Value {
    json!({"event": "restore", "script": format!("{BACKUPS}/{time}/restore.sh")})
}

pub fn service(result: &str) -> Value {
    match result {
        "start_failed" => {
            json!({"event": "service", "result": result, "retry_scheduled": true})
        }
        _ => json!({"event": "service", "result": result}),
    }
}

pub fn power(result: &str) -> Value {
    json!({"event": "power", "result": result})
}

pub fn reconnect(device: &str, result: &str) -> Value {
    json!({"event": "reconnect", "address": device, "result": result})
}

pub fn send(app: &mut App, events: Vec<Value>) -> Vec<Effect> {
    events
        .into_iter()
        .flat_map(|event| helper(app, event))
        .collect()
}

/// `done` と終了を伝える。どちらで始めてもよいので、戻り値をまとめる。
pub fn complete(app: &mut App) -> Vec<Effect> {
    let mut effects = helper(app, json!({"event": "done"}));
    effects.extend(helper_exits(app, 0, true, true));
    effects
}

// ---- 最初の接続 ----

/// `Effect::Connect` の（session、対象のデバイス）。2 回以上は出ない。
#[track_caller]
pub fn connection(effects: &[Effect]) -> Option<(u32, String)> {
    let mut found = effects.iter().filter_map(|effect| match effect {
        Effect::Connect { session, device } => Some((*session, device.1.to_string())),
        _ => None,
    });
    let first = found.next();
    assert!(found.next().is_none(), "接続を 2 回始めた");
    first
}

/// `device` への接続が始まっていること。戻り値は session。
#[track_caller]
pub fn connects(effects: &[Effect], device: &str) -> u32 {
    let (session, started) = connection(effects).expect("接続が始まらない");
    assert_eq!(started, device);
    session
}

/// 先に接続をやめてから、認証（補助コマンドの起動）へ進むこと。
#[track_caller]
pub fn assert_stops_before_running(effects: &[Effect]) {
    let at = |is: fn(&Effect) -> bool| effects.iter().position(is);
    let stop = at(|e| matches!(e, Effect::StopConnecting));
    let run = at(|e| matches!(e, Effect::RunHelper { .. }));
    assert!(stop.is_some() && stop < run, "中止が認証より先でない");
}

pub fn stops_connecting(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::StopConnecting))
}

pub fn report(app: &mut App, session: u32, id: &Id, state: ConnectState) -> Vec<Effect> {
    app.update(Event::Connect {
        session,
        device: (addr(&id.0), addr(&id.1)),
        state,
    })
}

pub fn finish_connecting(app: &mut App, session: u32) -> Vec<Effect> {
    app.update(Event::ConnectFinished { session })
}

// ---- 操作 ----

/// 一覧から、処理済みの `device` の結果を開く。
#[track_caller]
pub fn to_result(app: &mut App, device: &str) {
    to_main(app);
    open_device(app, device);
    assert_eq!(app.modals(), [ScreenId::Result]);
    assert_eq!(target(app).as_deref(), Some(device));
}

/// 一覧から `device` の確認まで進む。処理済みなら、結果から［書き込み直す］か［やり直す］を選ぶ。
#[track_caller]
pub fn review(app: &mut App, lang: Lang, device: &str) {
    to_main(app);
    open_device(app, device);
    if matches!(app.screen(), ScreenId::Result) {
        let id = if has_button(app, lang, TextId::WriteAgain) {
            TextId::WriteAgain
        } else {
            TextId::Retry
        };
        push_button(app, lang, id);
        assert_eq!(app.modals(), [ScreenId::Result, ScreenId::Confirm]);
    }
    assert!(matches!(app.screen(), ScreenId::Confirm));
    assert_eq!(target(app).as_deref(), Some(device));
}

/// 一覧から `device` の確認へ進み、`button` で書き込みを始める。
#[track_caller]
pub fn write(app: &mut App, lang: Lang, device: &str, button: TextId) {
    review(app, lang, device);
    start_writing(app, lang, button);
}

/// 新しく登録する。再起動はしない。
#[track_caller]
pub fn write_only(app: &mut App, lang: Lang, device: &str) {
    write(app, lang, device, TextId::WriteOnly);
    let mut effects = send(app, vec![created(&id(device)), service("skipped")]);
    effects.extend(complete(app));
    assert!(connection(&effects).is_none(), "再起動の前に接続を始めた");
}

/// 新しく登録して再起動し、`device` の最初の接続が始まったところまで。戻り値は session。
#[track_caller]
pub fn write_and_connect(app: &mut App, lang: Lang, device: &str) -> u32 {
    write(app, lang, device, TextId::WriteAndRestart);
    let events = vec![created(&id(device)), service("restarted"), power("ok")];
    let early = send(app, events);
    assert!(connection(&early).is_none(), "done の前に始めた");
    let session = connects(&complete(app), device);
    assert_eq!(app.modals(), [ScreenId::Result]);
    session
}

/// 試した結果が `state` になって終わったことを伝える。戻り値は、続けて出た `Effect`。
pub fn end_with(app: &mut App, session: u32, device: &str, state: ConnectState) -> Vec<Effect> {
    let mut effects = report(app, session, &id(device), ConnectState::Connecting);
    effects.extend(report(app, session, &id(device), state));
    effects.extend(finish_connecting(app, session));
    effects
}

/// スクロールしなくても全体が入る高さで描いた、モーダルの文字。
pub fn whole(app: &mut App) -> String {
    joined(&lines(app, 80, 600))
}

/// 80×24 で、スクロールしない状態の、モーダルの文字。
pub fn first_page(app: &mut App) -> String {
    joined(&lines(app, 80, 24))
}

/// モーダルでの名前の形。40 桁までの名前はそのまま、超える名前は `..` で終わる 40 桁（設計書 §6.4）。
fn shown_forms(name: &str) -> Vec<String> {
    if name.width() <= 40 {
        return vec![joined(&[name])];
    }
    // 全角の境目で 1 桁余ることがある
    name.char_indices()
        .map(|(at, _)| &name[..at])
        .filter(|head| (36..=38).contains(&head.width()))
        .map(|head| format!("{}..", joined(&[head])))
        .collect()
}

pub fn shows_name(screen: &str, name: &str) -> bool {
    shown_forms(name).iter().any(|form| screen.contains(form))
}

// ---- 描画を調べる状態 ----

/// 全画面と、全種類のモーダルの状態。名前は失敗時の表示に使う。
pub fn states(lang: Lang, color: ColorMode) -> Vec<(&'static str, App)> {
    let d = typical();
    let new = || app_with(lang, color, vec![Elevator::Sandbox]);
    let listed = |registry: FakeRegistry, state: Option<BluezState>| {
        let mut app = new();
        to_devices(&mut app, &registry, state);
        app
    };
    let typical_list = || listed(FakeRegistry::typical(), Some(bluez(&[&d.le])));
    let mut states = vec![("入手方法", new())];
    let mut app = new();
    press(&mut app, KeyCode::Esc);
    states.push(("一覧（読み込み前）", app));

    for (method, name) in ["手順 1", "手順 2", "手順 3"].into_iter().enumerate() {
        let mut app = new();
        for _ in 0..method {
            press(&mut app, KeyCode::Down);
        }
        press(&mut app, KeyCode::Char('?'));
        assert!(matches!(app.screen(), ScreenId::Guide));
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
    // 前の一覧の上に重なったもの
    let mut app = typical_list();
    press(&mut app, KeyCode::Char('o'));
    start_loading(&mut app);
    states.push(("読み込み中（2 回目）", app));
    let mut app = new();
    start_loading(&mut app);
    let mut stale = loaded(&FakeRegistry::typical());
    stale.stale = vec![StaleReason::LogsIncomplete, StaleReason::Hibernated];
    app.update(Event::Loaded(Ok(stale)));
    assert!(matches!(app.screen(), ScreenId::Stale));
    states.push(("鮮度の警告", app));
    let mut app = new();
    start_loading(&mut app);
    app.update(Event::Loaded(Err(LoadError::NoBluetoothKeys)));
    assert!(matches!(app.screen(), ScreenId::Error));
    states.push(("0 件", app));

    states.push(("一覧", typical_list()));
    states.push(("一覧（不明）", listed(FakeRegistry::typical(), None)));
    for (name, registry) in [
        ("一覧（長い名前）", FakeRegistry::long_names()),
        ("一覧（50 台）", FakeRegistry::many()),
        ("一覧（書き込み不可）", FakeRegistry::unwritable()),
    ] {
        states.push((name, listed(registry, Some(bluez(&[])))));
    }

    let mut app = typical_list();
    to_confirm(&mut app, &d.classic[0]);
    states.push(("確認（新規）", app));
    let mut app = typical_list();
    to_confirm(&mut app, &d.le);
    states.push(("確認（置き換え）", app));
    let mut app = listed(FakeRegistry::long_names(), None);
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen(), ScreenId::Confirm));
    states.push(("確認（長い名前）", app));

    let mut app = typical_list();
    to_confirm(&mut app, &d.le);
    push_button(&mut app, lang, TextId::WriteAndRestart);
    states.push(("認証待ち", app));
    let writing = || {
        let mut app = typical_list();
        to_confirm(&mut app, &d.le);
        start_writing(&mut app, lang, TextId::WriteAndRestart);
        app
    };
    let mut app = writing();
    helper(&mut app, json!({"event": "stage", "name": "writing"}));
    states.push(("書き込み中", app));
    let mut app = writing();
    helper(&mut app, json!({"event": "busy"}));
    helper_exits(&mut app, 1, true, false);
    assert!(matches!(app.screen(), ScreenId::Error));
    states.push(("補助コマンドのエラー", app));
    let mut app = writing();
    helper(&mut app, replaced_event(&d.le, "dropped_kind"));
    helper(
        &mut app,
        json!({"event": "service", "result": "start_failed", "retry_scheduled": true}),
    );
    finish(&mut app);
    assert!(matches!(app.screen(), ScreenId::Result));
    states.push(("結果", app));

    let connected = || {
        let mut app = typical_list();
        let session = write_and_connect(&mut app, lang, &d.classic[0]);
        report(
            &mut app,
            session,
            &id(&d.classic[0]),
            ConnectState::Connecting,
        );
        app
    };
    states.push(("接続中", connected()));
    let mut app = connected();
    to_main(&mut app);
    states.push(("一覧（接続中）", app));
    let mut app = connected();
    to_main(&mut app);
    press(&mut app, KeyCode::Char('o'));
    start_loading(&mut app);
    deliver(&mut app, loaded(&FakeRegistry::dual()), Some(bluez(&[])));
    states.push(("一覧（読み込み元にないデバイス）", app));
    states
}
