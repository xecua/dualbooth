//! TUI の受け入れテストで共有する部品（QA 所有）。
//!
//! `App` は副作用を持たず、`Effect` を返すだけなので、ここから外部コマンドが動くことはない。
//! 公開パスや操作の順序が設計と違うときは、`pub use` と「操作」の節だけを直す。期待結果は変えない。
#![allow(dead_code, unused_imports)]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, PoisonError};

pub use dualbooth_core::bluez::{BluezAdapter, BluezDevice, BluezState};
pub use dualbooth_core::keyboard::BtKeyboard;
pub use dualbooth_core::model::BdAddr;
pub use dualbooth_core::protocol::HelperEvent;
pub use dualbooth_core::source::{LoadError, Loaded, Source, StaleReason, load};
pub use dualbooth_testkit::{FakeRegistry, Sandbox};
pub use dualbooth_tui::ui::{Areas, areas};
pub use dualbooth_tui::{
    App, ColorMode, Config, Effect, Elevator, Environment, Event, Lang, ScreenId, TextId, draw,
    text,
};
pub use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
pub use serde_json::{Value, json};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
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

/// 架空のレジストリを、一時ディレクトリのハイブ経由で読む。同じものは 1 回だけ読む。
pub fn loaded(registry: &FakeRegistry) -> Loaded {
    static CACHE: Mutex<BTreeMap<String, Loaded>> = Mutex::new(BTreeMap::new());
    let key = format!("{registry:?}");
    // 別のテストが途中で失敗していても、読み終えたものは使える
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let read = || {
        let dir = Sandbox::new();
        let path = dir.path().join("SYSTEM");
        fs::write(&path, registry.hive()).unwrap();
        match load(&Source::SystemHive(path)) {
            Ok(loaded) => loaded,
            Err(_) => panic!("架空のハイブを読めない"),
        }
    };
    cache.entry(key).or_insert_with(read).clone()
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

/// Vim 系の別名と、読み替え先の既存のキー（設計書 §5.6）。
pub const ALIASES: [(KeyEvent, KeyCode); 8] = [
    (plain('j'), KeyCode::Down),
    (plain('k'), KeyCode::Up),
    (plain('h'), KeyCode::Left),
    (plain('l'), KeyCode::Right),
    (plain('g'), KeyCode::Home),
    (plain('G'), KeyCode::End),
    (control('d'), KeyCode::PageDown),
    (control('u'), KeyCode::PageUp),
];

pub const fn plain(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

pub const fn control(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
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

/// 一覧まで進める。モーダルは残らない。
#[track_caller]
pub fn to_devices(app: &mut App, registry: &FakeRegistry, state: Option<BluezState>) {
    start_loading(app);
    deliver(app, loaded(registry), state);
    assert_main(app);
}

/// 開いているモーダルがなく、メイン画面が前に出ていること。
#[track_caller]
pub fn assert_main(app: &App) {
    let modals = app.modals();
    assert!(modals.is_empty(), "モーダルが残っている: {modals:?}");
    assert!(matches!(app.screen(), ScreenId::Devices));
}

/// Esc だけでメイン画面へ戻る。1 回につき、ちょうど 1 つ閉じる（AC-13）。
#[track_caller]
pub fn to_main(app: &mut App) -> Vec<Effect> {
    let mut effects = Vec::new();
    while !app.modals().is_empty() {
        let before = app.modals();
        effects.extend(press(app, KeyCode::Esc));
        assert_eq!(
            app.modals(),
            before[..before.len() - 1],
            "Esc で 1 段閉じない"
        );
    }
    assert_main(app);
    effects
}

/// 一覧でフォーカスのあるデバイスのアドレス。
pub fn focused(app: &App) -> Option<String> {
    app.focused().map(|(_, device)| device.to_string())
}

/// 確認・進行・結果のモーダルが扱うデバイスのアドレス。
pub fn target(app: &App) -> Option<String> {
    app.target().map(|(_, device)| device.to_string())
}

/// 一覧で `device` へ移る。見た目に頼らず、`App::focused` だけを見る。
#[track_caller]
pub fn focus_device(app: &mut App, device: &str) {
    assert_main(app);
    press(app, KeyCode::Home);
    for _ in 0..200 {
        if focused(app).as_deref() == Some(device) {
            return;
        }
        let before = app.focused();
        press(app, KeyCode::Down);
        assert_ne!(app.focused(), before, "{device} が一覧にない");
    }
    panic!("{device} に移れない");
}

/// `device` へ移って Enter を押す。
#[track_caller]
pub fn open_device(app: &mut App, device: &str) -> Vec<Effect> {
    focus_device(app, device);
    press(app, KeyCode::Enter)
}

/// まだ処理していない `device` の確認を開く。
#[track_caller]
pub fn to_confirm(app: &mut App, device: &str) {
    let effects = open_device(app, device);
    assert_eq!(app.modals(), [ScreenId::Confirm]);
    assert_eq!(target(app).as_deref(), Some(device));
    // 開くたびに、登録と使用中のキーボードを調べ直す（設計書 §5.3）
    assert!(effects.iter().any(|e| matches!(e, Effect::QueryBluez)));
    assert!(effects.iter().any(|e| matches!(e, Effect::ReadKeyboards)));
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

/// ボタンへフォーカスを移す。押さない。フォーカス中のボタンは `>[ ラベル ]<`。
#[track_caller]
pub fn focus_button(app: &mut App, lang: Lang, id: TextId) {
    let label = text(lang, id);
    for _ in 0..5 {
        press(app, KeyCode::Left);
    }
    for _ in 0..5 {
        if focused_button(app) == label {
            return;
        }
        press(app, KeyCode::Right);
    }
    panic!(
        "ボタン「{label}」にフォーカスできない:\n{}",
        lines(app, 120, 40).join("\n")
    );
}

#[track_caller]
pub fn push_button(app: &mut App, lang: Lang, id: TextId) -> Vec<Effect> {
    focus_button(app, lang, id);
    press(app, KeyCode::Enter)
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

/// 確認から書き込みを始め、`ready` まで進める。戻り値は要求。対象は常に 1 台（AC-5）。
#[track_caller]
pub fn start_writing(app: &mut App, lang: Lang, button: TextId) -> Value {
    let device = target(app).expect("対象がない");
    let effects = push_button(app, lang, button);
    let request = request(&effects);
    let devices = request["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 1, "1 台だけを渡していない");
    assert_eq!(devices[0]["address"], device.as_str());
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

// ---- 一覧の行の「状態」（設計書 §5.5 の row_state） ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Writing,
    Connecting,
    Waiting,
    Finishing,
    NeedsRestart,
    Unknown,
    NotWritten,
    Unconnected,
    Done,
    Unwritable,
    Experimental,
    Empty,
}

impl Row {
    pub fn label(self, lang: Lang) -> &'static str {
        let (ja, en) = match self {
            Self::Writing => ("書込中", "Writing"),
            Self::Connecting => ("接続中", "Connecting"),
            Self::Waiting => ("接続待ち", "Waiting"),
            Self::Finishing => ("後処理中", "Finishing"),
            Self::NeedsRestart => ("! 要再起動", "! Restart"),
            Self::Unknown => ("! 結果不明", "! Unknown"),
            Self::NotWritten => ("! 書込失敗", "! Not written"),
            Self::Unconnected => ("! 未接続", "! Unconnected"),
            Self::Done => ("完了", "Done"),
            Self::Unwritable => ("書込不可", "Unwritable"),
            Self::Experimental => ("実験的", "Experimental"),
            Self::Empty => ("", ""),
        };
        match lang {
            Lang::Ja => ja,
            Lang::En => en,
        }
    }
}

/// 一覧でフォーカスのある行。枠と、頭の `>` を除く。
#[track_caller]
pub fn focused_row(app: &mut App, width: u16, height: u16) -> String {
    let rows: Vec<String> = pane(app, Pane::List, width, height)
        .iter()
        .filter_map(|line| Some(line.strip_prefix('│')?.strip_prefix('>')?.to_owned()))
        .collect();
    assert_eq!(rows.len(), 1, "フォーカスのある行が 1 つでない: {rows:?}");
    rows[0].trim_matches(['│', ' ']).to_owned()
}

/// `device` の行の「状態」が `row` であること。80×24 のメイン画面で確かめる。
#[track_caller]
pub fn assert_row(app: &mut App, lang: Lang, device: &str, row: Row) {
    focus_device(app, device);
    let line = focused_row(app, 80, 24);
    let statuses = [
        TextId::StatusPaired,
        TextId::StatusNotPaired,
        TextId::StatusUnknown,
    ];
    let label = row.label(lang);
    let rest = line
        .strip_suffix(label)
        .unwrap_or_else(|| panic!("{device} の状態が「{label}」でない: {line}"));
    // 状態の左は、いつも「Linux 側」の列
    assert!(
        statuses
            .iter()
            .any(|&id| rest.trim_end().ends_with(text(lang, id))),
        "{device} の状態が「{label}」だけでない: {line}"
    );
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

/// `area` の中の行。全角文字の後ろの空きセルは除く。
pub fn region(buffer: &Buffer, area: Rect) -> Vec<String> {
    (area.top()..area.bottom())
        .map(|y| {
            let mut line = String::new();
            let mut x = area.left();
            while x < area.right() {
                let symbol = buffer[(x, y)].symbol();
                line.push_str(symbol);
                x += u16::try_from(symbol.width().max(1)).unwrap();
            }
            line
        })
        .collect()
}

pub fn buffer_lines(buffer: &Buffer) -> Vec<String> {
    region(buffer, buffer.area)
}

/// 画面全体の行。背後のメイン画面も含む。
pub fn screen_lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
    buffer_lines(&render(app, width, height))
}

/// 最前面のモーダルの行（枠を含む）。モーダルがなければ画面全体。
pub fn lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let buffer = render(app, width, height);
    let modal = areas(app).and_then(|areas| areas.modal);
    region(&buffer, modal.unwrap_or(buffer.area))
}

#[derive(Clone, Copy, Debug)]
pub enum Pane {
    Source,
    List,
    Detail,
}

/// ペインの行（枠を含む）。モーダルが重なっていれば、その部分も含む。
#[track_caller]
pub fn pane(app: &mut App, pane: Pane, width: u16, height: u16) -> Vec<String> {
    let buffer = render(app, width, height);
    let areas = areas(app).expect("ペインの範囲がない");
    region(
        &buffer,
        match pane {
            Pane::Source => areas.source,
            Pane::List => areas.list,
            Pane::Detail => areas.detail,
        },
    )
}

/// 詳細ペインの全体。スクロールしなくても入る高さで描く。
#[track_caller]
pub fn detail(app: &mut App, width: u16) -> String {
    assert_main(app);
    joined(&pane(app, Pane::Detail, width, 600))
}

/// 利用者が読む文。最前面のモーダルか、なければ各ペインと、その外の見出し・知らせ・キー案内。
///
/// 背後の画面の文は、弱めて見えているだけなので含めない。
pub fn visible_text(app: &mut App, width: u16, height: u16) -> String {
    let buffer = render(app, width, height);
    let Some(areas) = areas(app) else {
        return joined(&buffer_lines(&buffer));
    };
    let whole = buffer.area;
    let header = Rect::new(0, 0, whole.width, areas.source.top());
    let below = areas.detail.bottom();
    let footer = Rect::new(0, below, whole.width, whole.height - below);
    let main = match areas.modal {
        Some(modal) => vec![modal],
        None => vec![areas.source, areas.list, areas.detail],
    };
    let parts: Vec<String> = [header]
        .into_iter()
        .chain(main)
        .chain([footer])
        .map(|area| joined(&region(&buffer, area)))
        .collect();
    // 範囲をまたいで文がつながらないようにする
    parts.join("\n")
}

/// ペインの下の、知らせとキー案内。
pub fn footer(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let buffer = render(app, width, height);
    let below = areas(app).expect("ペインの範囲がない").detail.bottom();
    region(&buffer, Rect::new(0, below, width, height - below))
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

/// 文言の `{}` に値を順に入れた形。
pub fn filled(lang: Lang, id: TextId, values: &[&str]) -> String {
    let mut parts = text(lang, id).split("{}");
    let mut out = parts.next().unwrap().to_owned();
    for (part, value) in parts.zip(values) {
        out.push_str(value);
        out.push_str(part);
    }
    out
}

/// 値を入れた文の全体が出ていること。
#[track_caller]
pub fn assert_shows_filled(app: &mut App, lang: Lang, id: TextId, value: &str) {
    let expected = joined(&[filled(lang, id, &[value])]);
    assert!(
        visible_text(app, 120, 40).contains(&expected),
        "「{expected}」がない:\n{}",
        screen_lines(app, 120, 40).join("\n")
    );
}

pub fn shows(app: &mut App, lang: Lang, id: TextId) -> bool {
    contains_text(&visible_text(app, 120, 40), text(lang, id))
}

#[track_caller]
pub fn assert_shows(app: &mut App, lang: Lang, id: TextId) {
    let template = text(lang, id);
    assert!(
        contains_text(&visible_text(app, 120, 40), template),
        "「{template}」がない:\n{}",
        screen_lines(app, 120, 40).join("\n")
    );
}

#[track_caller]
pub fn assert_hides(app: &mut App, lang: Lang, id: TextId) {
    let template = text(lang, id);
    assert!(
        !contains_text(&visible_text(app, 120, 40), template),
        "「{template}」が出ている:\n{}",
        screen_lines(app, 120, 40).join("\n")
    );
}

/// `typical` の鍵の前半と後半。そのままの順と、逆順。
static SECRETS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let registry = FakeRegistry::typical();
    let adapter = &registry.adapters[0];
    let mut keys: Vec<Vec<u8>> = adapter.classic.iter().map(|(_, key)| key.clone()).collect();
    keys.extend(adapter.le.iter().filter_map(|le| le.ltk.clone()));
    keys.extend(adapter.le.iter().filter_map(|le| le.irk.clone()));
    assert!(keys.len() >= 4);
    let hex = |bytes: &mut dyn Iterator<Item = &u8>| -> String {
        bytes.map(|b| format!("{b:02X}")).collect()
    };
    keys.iter()
        .flat_map(|key| [hex(&mut key.iter()), hex(&mut key.iter().rev())])
        .flat_map(|hex| [hex[..16].to_owned(), hex[16..].to_owned()])
        .collect()
});

/// 鍵が、そのまま・逆順・バイト区切りのどれでも画面にないこと（P-13）。
#[track_caller]
pub fn assert_no_secrets(screen: &str) {
    let hex_only: String = screen
        .chars()
        .filter(|c| !matches!(c, ':' | ',' | '-'))
        .collect::<String>()
        .to_ascii_uppercase();
    for part in SECRETS.iter() {
        assert!(!hex_only.contains(part), "画面に鍵が出ている");
    }
}
