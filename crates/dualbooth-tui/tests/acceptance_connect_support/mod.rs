//! 最初の接続（AC-17）と 1 画面目（AC-17、AC-18）のテストで共有する部品（QA 所有）。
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

/// `typical` での名前。
pub fn name_of(device: &str) -> String {
    FakeRegistry::typical()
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
pub fn connection(effects: &[Effect]) -> Option<(u32, Vec<String>)> {
    let mut found = effects.iter().filter_map(|effect| match effect {
        Effect::Connect { session, devices } => Some((
            *session,
            devices.iter().map(|(_, d)| d.to_string()).collect(),
        )),
        _ => None,
    });
    let first = found.next();
    assert!(found.next().is_none(), "接続を 2 回始めた");
    first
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

pub fn to_top(app: &mut App) {
    for _ in 0..200 {
        press(app, KeyCode::Up);
    }
}

/// 一覧で、選んだものがちょうど `devices` になるようにする。前の選択が残っていてもよい。
#[track_caller]
pub fn choose(app: &mut App, devices: &[&str]) {
    assert!(matches!(app.screen(), ScreenId::Devices));
    let mut wanted: Vec<String> = devices.iter().map(|d| (*d).to_owned()).collect();
    wanted.sort();
    to_top(app);
    for _ in 0..200 {
        if selected(app) == wanted {
            return;
        }
        let before = selected(app);
        press(app, KeyCode::Char(' '));
        let now = selected(app);
        let toggled = before
            .iter()
            .find(|d| !now.contains(d))
            .or_else(|| now.iter().find(|d| !before.contains(d)));
        if toggled.is_some_and(|d| wanted.contains(d) != now.contains(d)) {
            press(app, KeyCode::Char(' '));
        }
        press(app, KeyCode::Down);
    }
    panic!("{wanted:?} だけを選べない");
}

/// 一覧で `devices` だけを選んで確認画面へ進み、`button` で書き込みを始める。
#[track_caller]
pub fn write(app: &mut App, lang: Lang, devices: &[&str], button: TextId) {
    choose(app, devices);
    press(app, KeyCode::Enter);
    assert!(matches!(app.screen(), ScreenId::Confirm));
    start_writing(app, lang, button);
}

/// ボタンへフォーカスを移す。押さない。
#[track_caller]
pub fn focus_button(app: &mut App, lang: Lang, id: TextId) {
    let label = text(lang, id);
    for _ in 0..10 {
        if focused_button(app) == label {
            return;
        }
        press(app, KeyCode::Right);
    }
    panic!("ボタン「{label}」にフォーカスできない");
}

/// フォーカスのあるボタンのラベル。
#[track_caller]
pub fn focused_button(app: &mut App) -> String {
    lines(app, 120, 40)
        .iter()
        .find_map(|line| {
            let (_, rest) = line.split_once(">[ ")?;
            Some(rest.split_once(" ]<")?.0.to_owned())
        })
        .expect("フォーカスのあるボタンがない")
}

/// スクロールしなくても全体が入る高さで描いた文字。
pub fn whole(app: &mut App) -> String {
    joined(&lines(app, 80, 600))
}

/// 80×24 で、スクロールしない状態の文字。
pub fn first_page(app: &mut App) -> String {
    joined(&lines(app, 80, 24))
}

/// `FirstConnectNow` の全体が、`name` と `remaining`（今のデバイスを含む、済んでいない台数）を入れた形で
/// 画面にあること（設計書 §6）。名前と台数の順は言語によって違ってよい。
#[track_caller]
pub fn assert_connecting_now(screen: &str, lang: Lang, name: &str, remaining: usize) {
    let template = text(lang, TextId::FirstConnectNow);
    let mut parts = Vec::new();
    let mut rest = template;
    while let Some((head, tail)) = rest.split_once('{') {
        parts.push(joined(&[head]));
        rest = tail.split_once('}').map_or("", |(_, after)| after);
    }
    parts.push(joined(&[rest]));
    let [before, between, after] = &parts[..] else {
        panic!("名前と台数の 2 つを入れる文のはず: {template}");
    };
    // 台数の単位（「台」「device」「devices」）は、文の側にあっても値の側にあってもよい
    let counts = ["", "台", "device", "devices"].map(|unit| format!("{remaining}{unit}"));
    let is_shown = shown_forms(name).iter().any(|name| {
        counts.iter().any(|count| {
            screen.contains(&format!("{before}{name}{between}{count}{after}"))
                || screen.contains(&format!("{before}{count}{between}{name}{after}"))
        })
    });
    assert!(
        is_shown,
        "「{template}」が、{name}、残り {remaining} 台で出ていない: {screen}"
    );
}

/// 画面での名前の形。40 桁までの名前はそのまま、超える名前は `..` で終わる 40 桁（設計書 §6）。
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
