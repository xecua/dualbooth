//! TUI の受け入れテストで共有する部品（QA 所有）。
//!
//! `App` は副作用を持たず、`Effect` を返すだけなので、ここから外部コマンドが動くことはない。
//! 公開パスや操作の順序が設計と違うときは、`pub use` と「操作」の節だけを直す。期待結果は変えない。
#![allow(dead_code, unused_imports)]

use std::fs;
use std::path::PathBuf;

pub use dualbooth_core::bluez::{BluezAdapter, BluezDevice, BluezState};
pub use dualbooth_core::keyboard::BtKeyboard;
pub use dualbooth_core::model::BdAddr;
pub use dualbooth_core::protocol::HelperEvent;
pub use dualbooth_core::source::{LoadError, Loaded, Source, StaleReason, load};
pub use dualbooth_testkit::{FakeRegistry, Sandbox};
pub use dualbooth_tui::{
    App, ColorMode, Config, Effect, Elevator, Environment, Event, Lang, ScreenId, TextId, draw,
    text,
};
pub use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
pub use serde_json::{Value, json};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use unicode_width::UnicodeWidthStr;

pub const LANGS: [Lang; 2] = [Lang::Ja, Lang::En];
pub const SIZES: [(u16, u16); 2] = [(80, 24), (120, 40)];

// ---- 準備 ----

pub fn environment(elevators: Vec<Elevator>) -> Environment {
    Environment {
        drives: vec![PathBuf::from("/mnt/windows")],
        elevators,
        systemd: true,
        untrusted_helper: None,
    }
}

pub fn app(lang: Lang) -> App {
    app_with(lang, ColorMode::Ansi16, vec![Elevator::Sandbox])
}

pub fn app_with(lang: Lang, color: ColorMode, elevators: Vec<Elevator>) -> App {
    // 昇格手段が Sandbox だけのときに sandbox で動いている、とそろえる
    let sandbox = elevators.iter().all(|e| matches!(e, Elevator::Sandbox));
    let config = Config {
        lang,
        color,
        sandbox,
    };
    App::new(config, environment(elevators))
}

/// 架空のレジストリを、一時ディレクトリのハイブ経由で読む。
pub fn loaded(registry: &FakeRegistry) -> Loaded {
    let dir = Sandbox::new();
    let path = dir.path().join("SYSTEM");
    fs::write(&path, registry.hive()).unwrap();
    match load(&Source::SystemHive(path)) {
        Ok(loaded) => loaded,
        Err(_) => panic!("架空のハイブを読めない"),
    }
}

/// "0a1b2c000001" を "0A:1B:2C:00:00:01" にする。
pub fn colon(address: &str) -> String {
    address
        .to_ascii_uppercase()
        .as_bytes()
        .chunks(2)
        .map(|pair| String::from_utf8_lossy(pair).into_owned())
        .collect::<Vec<_>>()
        .join(":")
}

pub fn addr(text: &str) -> BdAddr {
    match text.parse() {
        Ok(address) => address,
        Err(_) => panic!("アドレスでない: {text}"),
    }
}

/// `typical` の（アダプター、Classic 2 台、BLE 1 台）。
pub struct Typical {
    pub adapter: String,
    pub classic: Vec<String>,
    pub le: String,
}

pub fn typical() -> Typical {
    let registry = FakeRegistry::typical();
    let adapter = &registry.adapters[0];
    Typical {
        adapter: colon(adapter.address),
        classic: adapter.classic.iter().map(|(a, _)| colon(a)).collect(),
        le: colon(adapter.le[0].address),
    }
}

/// `paired` のデバイスだけが Linux 側に登録されている状態。
pub fn bluez(paired: &[&str]) -> BluezState {
    let adapter = typical().adapter;
    BluezState {
        adapters: vec![BluezAdapter {
            address: addr(&adapter),
            path: "/org/bluez/hci0".to_owned(),
            powered: true,
        }],
        devices: paired
            .iter()
            .map(|device| BluezDevice {
                adapter: addr(&adapter),
                address: addr(device),
                name: Some("Linux Name".to_owned()),
                paired: true,
                connected: true,
                path: format!("/org/bluez/hci0/dev_{}", device.replace(':', "_")),
            })
            .collect(),
    }
}

// ---- 操作 ----

pub fn press(app: &mut App, code: KeyCode) -> Vec<Effect> {
    app.update(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

pub fn ctrl_c(app: &mut App) -> Vec<Effect> {
    app.update(Event::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    )))
}

pub fn helper(app: &mut App, event: Value) -> Vec<Effect> {
    let event: HelperEvent =
        serde_json::from_value(event).expect("設計書 §5.3 の応答を解釈できない");
    app.update(Event::Helper(event))
}

pub fn helper_exits(app: &mut App, code: i32, ready_seen: bool, done_seen: bool) -> Vec<Effect> {
    app.update(Event::HelperExited {
        code: Some(code),
        ready_seen,
        done_seen,
    })
}

/// 入手方法（0 = C ドライブ、1 = ハイブ、2 = .reg）を選び、場所の指定へ進む。
pub fn open_location(app: &mut App, method: usize) {
    for _ in 0..method {
        press(app, KeyCode::Down);
    }
    press(app, KeyCode::Enter);
    assert!(matches!(app.screen(), ScreenId::Location));
}

pub fn load_effect(effects: &[Effect]) -> Option<&Source> {
    effects.iter().find_map(|effect| match effect {
        Effect::Load(source) => Some(source),
        _ => None,
    })
}

/// 検出済みの C ドライブを選び、読み込みを始める。
pub fn start_loading(app: &mut App) {
    open_location(app, 0);
    let effects = press(app, KeyCode::Enter);
    assert!(load_effect(&effects).is_some(), "読み込みが始まらない");
    assert!(matches!(app.screen(), ScreenId::Loading));
}

pub fn deliver(app: &mut App, loaded: Loaded, state: Option<BluezState>) {
    app.update(Event::Loaded(Ok(loaded)));
    app.update(Event::Bluez(state));
    app.update(Event::Keyboards(Vec::new()));
}

pub fn to_devices(app: &mut App, registry: &FakeRegistry, state: Option<BluezState>) {
    start_loading(app);
    deliver(app, loaded(registry), state);
    assert!(matches!(app.screen(), ScreenId::Devices));
}

/// 選択中のデバイスのアドレス。順序によらず比べられるように並べ替える。
pub fn selected(app: &App) -> Vec<String> {
    let mut devices: Vec<String> = app
        .selected()
        .iter()
        .map(|(_, device)| device.to_string())
        .collect();
    devices.sort();
    devices
}

/// 画面の見た目に頼らず、`App::selected` の変化だけを見て 1 台を選ぶ。
#[track_caller]
pub fn select(app: &mut App, device: &str) {
    let before = selected(app);
    assert!(!before.iter().any(|d| d == device), "{device} は選択済み");
    // 一覧は端で折り返さないので、先頭から探す
    for _ in 0..200 {
        press(app, KeyCode::Up);
    }
    for _ in 0..200 {
        press(app, KeyCode::Char(' '));
        let now = selected(app);
        if now.len() == before.len() + 1 && now.iter().any(|d| d == device) {
            return;
        }
        if now != before {
            press(app, KeyCode::Char(' '));
            assert_eq!(
                selected(app),
                before,
                "Space をもう一度押しても元に戻らない"
            );
        }
        press(app, KeyCode::Down);
    }
    panic!("{device} を選べない");
}

pub fn to_confirm(app: &mut App, devices: &[&str]) {
    for device in devices {
        select(app, device);
    }
    press(app, KeyCode::Enter);
    assert!(matches!(app.screen(), ScreenId::Confirm));
}

/// フォーカス中のボタンは `>[ ラベル ]<`（設計書 §5.5）。→ で移り、Enter で押す。
#[track_caller]
pub fn push_button(app: &mut App, lang: Lang, id: TextId) -> Vec<Effect> {
    let label = text(lang, id);
    let focused = format!(">[ {label} ]<");
    for _ in 0..10 {
        if lines(app, 120, 40)
            .iter()
            .any(|line| line.contains(&focused))
        {
            return press(app, KeyCode::Enter);
        }
        press(app, KeyCode::Right);
    }
    panic!("ボタン「{label}」にフォーカスできない");
}

/// ボタンがあるか。フォーカスの有無は問わない。
pub fn has_button(app: &mut App, lang: Lang, id: TextId) -> bool {
    let label = format!("[ {} ]", text(lang, id));
    lines(app, 120, 40).iter().any(|line| line.contains(&label))
}

#[track_caller]
pub fn request(effects: &[Effect]) -> Value {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::RunHelper { request, .. } => Some(serde_json::to_value(request).unwrap()),
            _ => None,
        })
        .expect("補助コマンドを起動しない")
}

pub fn runs_helper(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::RunHelper { .. }))
}

pub fn quits(effects: &[Effect]) -> bool {
    effects.iter().any(|effect| matches!(effect, Effect::Quit))
}

/// 確認画面から書き込みを始め、`ready` まで進める。戻り値は要求。
pub fn start_writing(app: &mut App, lang: Lang, button: TextId) -> Value {
    let effects = push_button(app, lang, button);
    let request = request(&effects);
    helper(app, json!({"event": "ready", "version": 1}));
    assert!(matches!(app.screen(), ScreenId::Writing));
    request
}

pub fn device_event(device: &str, result: &str) -> Value {
    json!({
        "event": "device", "adapter": typical().adapter, "address": device, "result": result
    })
}

pub fn replaced_event(device: &str, services: &str) -> Value {
    json!({
        "event": "device", "adapter": typical().adapter, "address": device, "result": "replaced",
        "backup": "/var/lib/dualbooth/backups/20261224T000000Z/x/y/info", "services": services
    })
}

pub fn finish(app: &mut App) {
    helper(app, json!({"event": "done"}));
    helper_exits(app, 0, true, true);
}

// ---- 描画 ----

pub fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    app.update(Event::Resize(width, height));
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(app, frame)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    assert_no_secrets(&joined(&buffer_lines(&buffer)));
    buffer
}

/// 全角文字の後ろの空きセルを除いた行。
pub fn buffer_lines(buffer: &Buffer) -> Vec<String> {
    (0..buffer.area.height)
        .map(|y| {
            let mut line = String::new();
            let mut x = 0;
            while x < buffer.area.width {
                let symbol = buffer[(x, y)].symbol();
                line.push_str(symbol);
                x += u16::try_from(symbol.width().max(1)).unwrap();
            }
            line
        })
        .collect()
}

pub fn lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
    buffer_lines(&render(app, width, height))
}

/// 折り返しと枠を無視して文言を探すため、空白と罫線を除いてつなぐ。
pub fn joined<S: AsRef<str>>(lines: &[S]) -> String {
    lines
        .iter()
        .flat_map(|line| line.as_ref().chars())
        .filter(|c| !c.is_whitespace() && !('\u{2500}'..='\u{257f}').contains(c))
        .collect()
}

/// 文言の `{…}` は値が入る場所とみなし、その前後がすべてあるかを調べる。
pub fn contains_text(screen: &str, template: &str) -> bool {
    let mut rest = template;
    let mut parts = Vec::new();
    while let Some(open) = rest.find('{') {
        parts.push(&rest[..open]);
        rest = match rest[open..].find('}') {
            Some(close) => &rest[open + close + 1..],
            None => "",
        };
    }
    parts.push(rest);
    parts.iter().all(|part| screen.contains(&joined(&[part])))
}

pub fn shows(app: &mut App, lang: Lang, id: TextId) -> bool {
    let screen = joined(&lines(app, 120, 40));
    contains_text(&screen, text(lang, id))
}

#[track_caller]
pub fn assert_shows(app: &mut App, lang: Lang, id: TextId) {
    let template = text(lang, id);
    let lines = lines(app, 120, 40);
    assert!(
        contains_text(&joined(&lines), template),
        "「{template}」がない:\n{}",
        lines.join("\n")
    );
}

#[track_caller]
pub fn assert_hides(app: &mut App, lang: Lang, id: TextId) {
    let template = text(lang, id);
    let lines = lines(app, 120, 40);
    assert!(
        !contains_text(&joined(&lines), template),
        "「{template}」が出ている:\n{}",
        lines.join("\n")
    );
}

/// `typical` の鍵が、そのまま・逆順・バイト区切りのどれでも画面にないこと（AC-13）。
#[track_caller]
pub fn assert_no_secrets(screen: &str) {
    let registry = FakeRegistry::typical();
    let adapter = &registry.adapters[0];
    let mut keys: Vec<Vec<u8>> = adapter.classic.iter().map(|(_, key)| key.clone()).collect();
    keys.extend(adapter.le.iter().filter_map(|le| le.ltk.clone()));
    keys.extend(adapter.le.iter().filter_map(|le| le.irk.clone()));
    assert!(keys.len() >= 4);
    let hex_only: String = screen
        .chars()
        .filter(|c| !matches!(c, ':' | ',' | '-'))
        .collect::<String>()
        .to_ascii_uppercase();
    for key in keys {
        let forward: String = key.iter().map(|b| format!("{b:02X}")).collect();
        let backward: String = key.iter().rev().map(|b| format!("{b:02X}")).collect();
        for hex in [forward, backward] {
            assert!(!hex_only.contains(&hex[..16]), "画面に鍵が出ている");
            assert!(!hex_only.contains(&hex[16..]), "画面に鍵が出ている");
        }
    }
}
