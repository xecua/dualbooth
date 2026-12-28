//! 描画の単体テスト。

use super::*;
use crate::app::{Button, Config, DeviceId, Effect, Environment, Event, Method};
use crate::format::{fill, short_name};
use crate::text::{GuideItem, guide};
use crate::theme::ColorMode;
use dualbooth_core::elevate::Elevator;
use dualbooth_core::protocol::{
    DeviceResult, HelperEvent, PowerResult, ReconnectResult, ServiceResult, ServicesResult,
    StageName, VERSION,
};
use dualbooth_core::{
    Adapter, BdAddr, BluezAdapter, BluezDevice, BluezState, BtKeyboard, ConnectState, Device,
    DeviceKeys, DeviceKind, LoadError, Loaded, Reason, Secret16, Side, StaleReason, Unwritable,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::KeyCode::{
    self, Char, Down, End, Enter, Esc, Home, Left, PageDown, Right,
};
use ratatui::layout::Rect;
use ratatui::style::Modifier;

const ADAPTER: BdAddr = BdAddr::new([0x0a, 0x1b, 0x2c, 0, 0, 1]);
const SMALL: (u16, u16) = (80, 24);
const LANGS: [Lang; 2] = [Lang::Ja, Lang::En];
const BACKUPS: &str = "/var/lib/dualbooth/backups";
const READY: HelperEvent = HelperEvent::Ready { version: VERSION };

fn app(lang: Lang, size: (u16, u16)) -> App {
    let config = Config {
        lang,
        color: ColorMode::Ansi16,
        sandbox: true,
    };
    let env = Environment {
        drives: vec![format!("/run/media/user/{}", "とても長い".repeat(20)).into()],
        elevators: vec![Elevator::Pkexec, Elevator::Sudo],
        systemd: true,
        untrusted_helper: Some("/home/user/src/dualbooth/target/debug/helper".into()),
    };
    let mut app = App::new(config, env);
    app.update(Event::Resize(size.0, size.1));
    app
}

fn loaded() -> Loaded {
    let device = |last: u8, name: Option<&str>, kind, problems| Device {
        address: BdAddr::new([0xc0, 0xff, 0xee, 0, 0, last]),
        name: name.map(str::to_owned),
        kind,
        keys: DeviceKeys {
            link_key: Some(Secret16::new([0xab; 16])),
            le: None,
        },
        problems,
    };
    let problem = |reason| Unwritable {
        side: Side::Le,
        reason,
    };
    let long = "全角の長い名前 and half width ".repeat(8);
    Loaded {
        adapters: vec![Adapter {
            address: ADAPTER,
            devices: vec![
                device(1, Some(&long), DeviceKind::Classic, vec![]),
                device(2, None, DeviceKind::Le, vec![]),
                device(
                    3,
                    Some("Dual"),
                    DeviceKind::Dual,
                    vec![
                        problem(Reason::NotIdentityAddress),
                        problem(Reason::MissingValue("LTK")),
                    ],
                ),
            ],
        }],
        stale: vec![
            StaleReason::LogsMissing,
            StaleReason::LogsIncomplete,
            StaleReason::LogFormatUnsupported,
            StaleReason::Hibernated,
            StaleReason::HibernationUnknown,
        ],
        applied_log_entries: 0,
    }
}

fn press(app: &mut App, codes: &[KeyCode]) {
    for &code in codes {
        app.update(Event::Key(code.into()));
    }
}

fn buffer(app: &App) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(app.size.0, app.size.1)).unwrap();
    terminal.draw(|frame| draw(app, frame)).unwrap();
    terminal.backend().buffer().clone()
}

/// 範囲の中の行。全角文字の後ろの空きセルを除く。
fn lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (area.top()..area.bottom())
        .map(|y| {
            let mut line = String::new();
            let mut x = area.x;
            while x < area.right() {
                let symbol = buf[(x, y)].symbol();
                line += symbol;
                x += u16::try_from(width(symbol).max(1)).unwrap();
            }
            line
        })
        .collect()
}

fn squeeze(s: &str) -> String {
    s.split_whitespace().collect()
}

/// 枠を除いた範囲の文字。折り返しの影響を受けないよう、空白を除く。
fn shown(buf: &Buffer, area: Rect) -> String {
    let inner = Rect {
        x: area.x + 1,
        width: area.width - 2,
        ..area
    };
    let lines = lines(buf, inner).concat();
    let is_border = |c: &char| ('\u{2500}'..='\u{257f}').contains(c);
    squeeze(&lines).chars().filter(|c| !is_border(c)).collect()
}

/// どの枠も途切れず、背後の画面が見えていて、鍵が出ていないことを確かめる。
/// 最前面のモーダルの本文の全行を返す。
#[track_caller]
fn check(app: &App) -> Vec<String> {
    let buf = buffer(app);
    let screen = lines(&buf, buf.area);
    let dump = || screen.join("\n");
    let areas = areas(app).unwrap();
    for line in &screen {
        assert_eq!(width(line), usize::from(app.size.0), "{line}\n{}", dump());
    }
    let hidden = areas.modal.unwrap_or_default();
    let is_hidden = |x: u16, y: u16| {
        (hidden.left()..hidden.right()).contains(&x) && (hidden.top()..hidden.bottom()).contains(&y)
    };
    for (area, side) in [(areas.source, "│"), (areas.list, "│"), (areas.detail, "│")]
        .into_iter()
        .chain(areas.modal.map(|m| (m, "┃")))
    {
        let is_modal = side == "┃";
        for y in area.top() + 1..area.bottom() - 1 {
            for x in [area.left(), area.right() - 1] {
                if is_modal || !is_hidden(x, y) {
                    let symbol = buf[(x, y)].symbol();
                    let is_side = symbol == side || (is_modal && "┠┨".contains(symbol));
                    assert!(is_side, "({x}, {y})\n{}", dump());
                }
            }
        }
    }
    assert!(screen[0].starts_with(" dualbooth"));
    // キー案内が収まる。
    let last = screen.last().unwrap();
    assert!(!last.trim().is_empty() && last.ends_with(' '), "{last}");
    let Some((page, view)) = build(app, app.size) else {
        assert_eq!(areas.modal, None);
        return vec![];
    };
    assert_eq!(areas.modal, Some(view.area));
    assert!(view.area.top() >= 2 && view.area.bottom() <= app.size.1 - 2);
    assert!(view.area.left() >= 1 && view.area.right() < app.size.0);
    let columns = page::modal_width(app.size.0, app.screen() == ScreenId::Guide).1;
    let body: Vec<String> = page.body.iter().map(ToString::to_string).collect();
    for line in body.iter().chain(&page.buttons.map(|b| b.to_string())) {
        assert!(width(line) <= columns, "{:?}: {line}", app.screen());
    }
    assert!(
        !body.concat().to_lowercase().contains("abab"),
        "鍵が出ている"
    );
    body
}

fn id(last: u8) -> DeviceId {
    (ADAPTER, BdAddr::new([0x0a, 0x1b, 0x2c, 0, 1, last]))
}

fn device(last: u8, name: &str, kind: DeviceKind) -> Device {
    Device {
        address: id(last).1,
        name: Some(name.to_owned()),
        kind,
        keys: DeviceKeys {
            link_key: Some(Secret16::new([0xab; 16])),
            le: None,
        },
        problems: vec![],
    }
}

/// 名前の付いたデバイスを読み込み、どれも未登録と分かったところ。番号は 0 から。
fn listed(lang: Lang, size: (u16, u16), names: &[&str], kind: DeviceKind) -> App {
    let mut app = app(lang, size);
    app.env.untrusted_helper = None;
    let devices = names.iter().enumerate();
    let devices = devices.map(|(i, name)| device(i as u8, name, kind));
    press(&mut app, &[Enter, Enter]);
    app.update(Event::Loaded(Ok(Loaded {
        adapters: vec![Adapter {
            address: ADAPTER,
            devices: devices.collect(),
        }],
        stale: vec![],
        applied_log_entries: 0,
    })));
    app.update(Event::Bluez(Some(bluez(&[]))));
    app
}

fn bluez(paired: &[u8]) -> BluezState {
    BluezState {
        adapters: vec![BluezAdapter {
            address: ADAPTER,
            path: "/org/bluez/hci0".into(),
            powered: true,
        }],
        devices: paired
            .iter()
            .map(|&last| BluezDevice {
                adapter: ADAPTER,
                address: id(last).1,
                name: None,
                paired: true,
                connected: false,
                path: String::new(),
            })
            .collect(),
    }
}

fn open(app: &mut App, last: u8) {
    while app.layer().is_some() {
        press(app, &[Esc]);
    }
    press(app, &[Home]);
    press(app, &vec![Down; usize::from(last)]);
    assert_eq!(app.focused(), Some(id(last)));
    press(app, &[Enter]);
}

#[track_caller]
fn push(app: &mut App, button: Button) -> Vec<Effect> {
    let index = app.buttons().iter().position(|&b| b == button);
    press(app, &[Left; 5]);
    press(app, &vec![Right; index.expect("ボタンがない")]);
    app.update(Event::Key(Enter.into()))
}

fn send(app: &mut App, events: Vec<HelperEvent>) {
    for event in events {
        app.update(Event::Helper(event));
    }
}

fn replaced(last: u8, date: &str) -> HelperEvent {
    let (adapter, address) = id(last);
    HelperEvent::Device {
        adapter,
        address,
        result: DeviceResult::Replaced,
        backup: Some(format!("{BACKUPS}/{date}/{adapter}/{address}/info")),
        services: Some(ServicesResult::None),
    }
}

fn result_of(last: u8, result: DeviceResult) -> HelperEvent {
    HelperEvent::Device {
        adapter: id(last).0,
        address: id(last).1,
        result,
        backup: None,
        services: None,
    }
}

fn service(result: ServiceResult) -> HelperEvent {
    HelperEvent::Service {
        result,
        retry_scheduled: (result == ServiceResult::StartFailed).then_some(true),
    }
}

/// 書き込みを承認し、`device` と `result` を受け取る。`done` の直前まで。
fn write(app: &mut App, last: u8, device: HelperEvent, result: ServiceResult) {
    open(app, last);
    if app.screen() == ScreenId::Result {
        let retry = [Button::WriteAgain, Button::Retry];
        let button = retry.into_iter().find(|b| app.buttons().contains(b));
        push(app, button.unwrap());
    }
    let is_skipped = result == ServiceResult::Skipped;
    push(
        app,
        if is_skipped {
            Button::WriteOnly
        } else {
            Button::WriteAndRestart
        },
    );
    assert_eq!(app.screen(), ScreenId::Writing);
    send(app, vec![READY, device, service(result)]);
}

fn done(app: &mut App) {
    send(app, vec![HelperEvent::Done]);
    app.update(Event::HelperExited {
        code: Some(0),
        ready_seen: true,
        done_seen: true,
    });
}

/// 今の試行の経過と、その終わり。
fn tried(app: &mut App, session: u32, last: u8, state: ConnectState) {
    let device = id(last);
    app.update(Event::Connect {
        session,
        device,
        state,
    });
    app.update(Event::ConnectFinished { session });
}

/// スクロールしないで見える本文の行数。80×24 の、ボタンのあるモーダル。
const FIRST: usize = 15;

/// スクロールしないで見える本文。
fn first_screen(app: &App) -> String {
    let body = check(app);
    squeeze(&body[..body.len().min(FIRST)].concat())
}

#[test]
fn every_screen_fits_in_both_languages_and_sizes() {
    for lang in LANGS {
        for size in [SMALL, (81, 25), (100, 30), (120, 40)] {
            walk(lang, size);
        }
    }
}

/// 主な画面をひと通り進みながら確かめる。
fn walk(lang: Lang, size: (u16, u16)) {
    let mut app = app(lang, size);
    let app = &mut app;
    check(app);
    for keys in [&[Char('?')][..], &[Esc, Enter], &[Down]] {
        press(app, keys);
        check(app);
    }
    app.update(Event::Paste("/長い/パス".repeat(20)));
    check(app);
    press(app, &[Enter]);
    check(app);
    app.update(Event::Loaded(Ok(loaded())));
    check(app);
    push(app, Button::Continue);
    check(app);
    let keyboard = |name: &str, last| BtKeyboard {
        name: name.repeat(12),
        address: Some(BdAddr::new([0xc0, 0xff, 0xee, 0, 0, last])),
    };
    let ids = app.rows();
    for (i, &(adapter, address)) in ids.iter().enumerate() {
        press(app, &[Esc, Esc, Home]);
        press(app, &vec![Down; i]);
        check(app);
        press(app, &[PageDown, Enter]);
        app.update(Event::Bluez(Some(BluezState::default())));
        app.update(Event::Keyboards(vec![
            keyboard("キーボード ", 2),
            keyboard("Keyboard ", 9),
        ]));
        let body = squeeze(&check(app).concat());
        for id in [TextId::ConfirmReplaceIfExists, TextId::AdapterMissing] {
            assert!(body.contains(&squeeze(text(lang, id))), "{id:?}");
        }
        push(app, Button::WriteAndRestart);
        check(app);
        press(app, &[Enter]);
        check(app);
        app.update(Event::HelperExited {
            code: Some(126),
            ready_seen: false,
            done_seen: false,
        });
        check(app);
        press(app, &[Enter]);
        let (result, services) = [
            (DeviceResult::Replaced, Some(ServicesResult::DroppedKind)),
            (DeviceResult::AlreadyExists, None),
            (DeviceResult::Failed, None),
        ][i];
        let directory = format!("{BACKUPS}/20261224T093000Z");
        let mut events = vec![READY];
        for name in [StageName::Stopping, StageName::Writing, StageName::Starting] {
            events.push(HelperEvent::Stage { name });
        }
        events.extend([
            HelperEvent::Device {
                adapter,
                address,
                result,
                backup: Some(format!("{directory}/{adapter}/{address}/info")),
                services,
            },
            service(ServiceResult::StartFailed),
            HelperEvent::Restore {
                script: format!("{directory}/restore.sh"),
            },
            HelperEvent::Power {
                result: PowerResult::Timeout,
            },
        ]);
        for result in [ReconnectResult::Trying, ReconnectResult::Failed] {
            events.push(HelperEvent::Reconnect { address, result });
        }
        events.push(HelperEvent::Done);
        for event in events {
            app.update(Event::Helper(event));
            check(app);
        }
        app.update(Event::HelperExited {
            code: Some(0),
            ready_seen: true,
            done_seen: true,
        });
        let body = check(app);
        let restore = format!("pkexec sh {directory}/restore.sh");
        assert!(body.contains(&restore), "1 行で示す");
        assert!(body.contains(&directory));
        press(app, &[Char('q')]);
        check(app);
        press(app, &[End, Esc]);
        check(app);
        press(app, &[Char('q')]);
        check(app);
    }
}

#[test]
fn the_panes_fill_the_screen() {
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["Mouse"], DeviceKind::Classic);
        let rect = |x, y, width, height| Rect::new(x, y, width, height);
        let panes = |app: &App| {
            let areas = areas(app).unwrap();
            (areas.source, areas.list, areas.detail)
        };
        let small = (rect(0, 1, 48, 3), rect(0, 4, 48, 19), rect(48, 1, 32, 22));
        assert_eq!(panes(&app), small);
        app.update(Event::Resize(120, 40));
        let large = (rect(0, 1, 72, 3), rect(0, 4, 72, 35), rect(72, 1, 48, 38));
        assert_eq!(panes(&app), large);
        app.update(Event::Resize(79, 24));
        assert_eq!(areas(&app), None);
        app.update(Event::Resize(80, 24));
        // 知らせがあるときだけ、2 行縮む。
        app.notice = Some(Notice::QuitPending);
        assert_eq!(panes(&app).2.height, 20);
        check(&app);
    }
}

#[test]
fn the_buttons_stay_in_place_and_the_list_stays_visible() {
    for lang in LANGS {
        for size in [SMALL, (120, 40)] {
            let mut app = listed(lang, size, &["Mouse", "Pen"], DeviceKind::Classic);
            let mut bottoms = vec![];
            open(&mut app, 0);
            bottoms.push(areas(&app).unwrap().modal.unwrap().bottom());
            write(
                &mut app,
                0,
                replaced(0, "20261227T093000Z"),
                ServiceResult::Skipped,
            );
            done(&mut app);
            bottoms.push(areas(&app).unwrap().modal.unwrap().bottom());
            press(&mut app, &[Esc, Char('o')]);
            bottoms.push(areas(&app).unwrap().modal.unwrap().bottom());
            let expected = if size == SMALL { 21 } else { 29 };
            assert_eq!(bottoms, [expected; 3]);
        }
    }
}

/// 左の枠が全角文字の右半分に重なっても、行の幅が変わらない。
#[test]
fn a_wide_character_under_the_border_is_removed() {
    for spaces in 0..3 {
        // 左のペインの本文は 1 桁目から、モーダルは 3 桁目から始まる。
        let name = " ".repeat(spaces) + &"全角".repeat(12);
        let names = [name.as_str(); 12];
        let mut app = listed(Lang::Ja, SMALL, &names, DeviceKind::Classic);
        check(&app);
        open(&mut app, 3);
        check(&app);
        app.update(Event::Bluez(None));
        check(&app);
    }
}

#[test]
fn only_one_place_is_reversed() {
    let mut app = listed(Lang::Ja, SMALL, &["Mouse", "Pen"], DeviceKind::Classic);
    let reversed = |app: &App| {
        let buf = buffer(app);
        let rows =
            (0..24).filter(|&y| (0..80).any(|x| buf[(x, y)].modifier.contains(Modifier::REVERSED)));
        rows.collect::<Vec<u16>>()
    };
    assert_eq!(reversed(&app).len(), 1);
    open(&mut app, 1);
    let modal = areas(&app).unwrap().modal.unwrap();
    assert_eq!(reversed(&app), [modal.bottom() - 2]);
    let list = lines(&buffer(&app), areas(&app).unwrap().list);
    assert!(list.iter().any(|l| l.starts_with("│> Pen")), "{list:#?}");
}

#[test]
fn the_list_tells_the_state_of_every_device() {
    use TextId::*;
    for lang in LANGS {
        for size in [SMALL, (120, 40)] {
            let mut app = listed(
                lang,
                size,
                &["Mouse", "Mouse", "Keyboard", "Pen"],
                DeviceKind::Le,
            );
            let created = |last| result_of(last, DeviceResult::Created);
            write(&mut app, 2, created(2), ServiceResult::Skipped);
            done(&mut app);
            write(&mut app, 0, created(0), ServiceResult::Restarted);
            done(&mut app);
            press(&mut app, &[Esc]);
            check(&app);
            let list = lines(&buffer(&app), areas(&app).unwrap().list);
            let row = |name: &str| {
                let row = list.iter().find(|l| l.contains(name));
                row.unwrap_or_else(|| panic!("{name}: {list:#?}")).clone()
            };
            let has = |name, id| row(name).contains(text(lang, id));
            assert!(has("Mouse (01:00)", RowConnecting) && has("Mouse (01:00)", StatusPaired));
            assert!(has("Keyboard", RowWaiting));
            assert!(has("Pen", StatusNotPaired));
            // 種別の列があれば、「実験的」はそこに出る。
            let is_wide = row("Pen").contains(text(lang, KindLe));
            assert_eq!(is_wide, size.0 == 120 && row("Pen").len() > 60);
            if !is_wide {
                assert!(has("Pen", RowExperimental) && has("Mouse (01:01)", RowExperimental));
                assert!(!has("Keyboard", RowExperimental), "処理した後は進み具合");
            }
            assert!(list.last().unwrap().contains("1 / 4"), "{list:#?}");
        }
    }
}

#[test]
fn many_devices_can_all_be_reached() {
    let names: Vec<String> = (0..50)
        .map(|i| format!("{i:02} とても長い名前の機器"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &names, DeviceKind::Dual);
        for (i, name) in names.iter().enumerate() {
            let buf = buffer(&app);
            let areas = areas(&app).unwrap();
            let list = lines(&buf, areas.list);
            let start = format!("│> {i:02}");
            assert!(list.iter().any(|l| l.starts_with(&start)), "{list:#?}");
            let detail = shown(&buf, areas.detail);
            assert!(detail.contains(&squeeze(name)));
            assert!(detail.contains(&id(i as u8).1.to_string()));
            press(&mut app, &[Down]);
        }
        check(&app);
    }
}

#[test]
fn the_detail_keeps_everything_and_scrolls() {
    use TextId::*;
    let long = "とても長い名前 and long ".repeat(9);
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &[&long], DeviceKind::Dual);
        write(
            &mut app,
            0,
            replaced(0, "20261227T093000Z"),
            ServiceResult::Skipped,
        );
        done(&mut app);
        press(&mut app, &[Esc]);
        let detail = |app: &App| panes::detail(app, 29);
        let body: String = detail(&app)
            .iter()
            .map(|l| squeeze(&l.to_string()))
            .collect();
        for expected in [
            &long,
            &id(0).1.to_string(),
            &ADAPTER.to_string(),
            text(lang, KindDual),
            text(lang, StatusPaired),
            text(lang, ResultReplaced),
            text(lang, ServiceSkipped),
            text(lang, RestoreWith),
            &format!("pkexec sh {BACKUPS}/20261227T093000Z/restore.sh"),
            text(lang, BackupAt),
        ] {
            assert!(body.contains(&squeeze(expected)), "{expected}: {body}");
        }
        let has = |app: &App, id| {
            let buf = buffer(app);
            lines(&buf, areas(app).unwrap().detail)
                .last()
                .unwrap()
                .contains(text(lang, id))
        };
        assert!(has(&app, MoreBelow) && !has(&app, MoreAbove));
        press(&mut app, &[PageDown; 9]);
        assert!(!has(&app, MoreBelow) && has(&app, MoreAbove));
        check(&app);
        // 広がって余った分は、上限に合わせる。
        app.update(Event::Resize(120, 70));
        assert_eq!(app.detail_scroll, 0);
    }
}

// ---- 確認 ----

/// 名前の長さと、置き換え、キーボード、中止する接続、順番待ちの組み合わせ。
#[test]
fn the_confirmation_starts_with_what_must_be_known() {
    use TextId::*;
    let long = "とても長い名前 and long ".repeat(6);
    let path = "/home/user/dualbooth/target/debug/dualbooth-helper";
    for lang in LANGS {
        for name in ["Mouse", &long] {
            for paired in [Some(false), Some(true), None] {
                for others in 0..=2 {
                    for is_keyboard in [false, true] {
                        let names = [&*format!("A {name}"), &format!("B {name}"), "C"];
                        let mut app = listed(lang, SMALL, &names, DeviceKind::Classic);
                        let created = |last| result_of(last, DeviceResult::Created);
                        if others == 2 {
                            write(&mut app, 2, created(2), ServiceResult::Skipped);
                            done(&mut app);
                        }
                        if others > 0 {
                            write(&mut app, 1, created(1), ServiceResult::Restarted);
                            done(&mut app);
                        }
                        app.env.untrusted_helper = Some(path.into());
                        open(&mut app, 0);
                        let state = paired.map(|p| bluez(if p { &[0] } else { &[] }));
                        app.update(Event::Bluez(state));
                        if is_keyboard {
                            app.update(Event::Keyboards(vec![BtKeyboard {
                                name: long.clone(),
                                address: Some(id(0).1),
                            }]));
                        }
                        let body = check(&app);
                        let context = format!(
                            "{lang:?} {paired:?} {others} {is_keyboard}\n{}",
                            body.join("\n")
                        );
                        let shown = first_screen(&app);
                        let has = |s: &str| shown.contains(&squeeze(s));
                        let plan = match paired {
                            Some(false) => ConfirmCreate,
                            Some(true) => ConfirmReplace,
                            None => ConfirmReplaceIfExists,
                        };
                        let mut expected = vec![
                            plan,
                            ChooseWorkingInWindows,
                            WillDisconnectAll,
                            NeedsAuth,
                            WillTrust,
                        ];
                        expected.extend((paired != Some(false)).then_some(RepairedInLinux));
                        expected.extend(is_keyboard.then_some(KeyboardIsTarget));
                        expected.extend((others == 2).then_some(ConfirmAbortsQueue));
                        for id in expected {
                            assert!(has(text(lang, id)), "{id:?} {context}");
                        }
                        assert!(has(&short_name(lang, Some(names[0]))), "{context}");
                        let label = app.label(id(1), 40);
                        let aborts = fill(lang, ConfirmAborts, &[&label]);
                        assert_eq!(has(&aborts), others > 0, "{context}");
                        // root で実行するファイルは、接続の中止が重ならなければ見える。
                        if others == 0 {
                            assert!(has(text(lang, UntrustedHelperNote)), "{context}");
                            assert!(has(path), "{context}");
                        }
                        assert!(squeeze(&body.concat()).contains(&squeeze(names[0])));
                    }
                }
            }
        }
    }
}

#[test]
fn a_confirmation_during_another_run_only_tells_to_wait() {
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["A", "B"], DeviceKind::Classic);
        let created = result_of(0, DeviceResult::Created);
        write(&mut app, 0, created, ServiceResult::Restarted);
        open(&mut app, 1);
        let waits = fill(lang, TextId::ConfirmWaits, &["A"]);
        assert!(first_screen(&app).contains(&squeeze(&waits)));
        done(&mut app);
        assert!(!first_screen(&app).contains(&squeeze(&waits)));
        let aborts = fill(lang, TextId::ConfirmAborts, &["A"]);
        assert!(first_screen(&app).contains(&squeeze(&aborts)));
    }
}

// ---- 進行と結果 ----

/// 1 番を `service` の結果まで進め、`finish` の後の本文を確かめる。
#[test]
fn what_to_do_now_fits_the_first_screen() {
    use ConnectState::*;
    use TextId::*;
    type Finish = fn(&mut App);
    /// 0 番の置き換えを終える。
    fn finished(app: &mut App, state: ConnectState) {
        done(app);
        tried(app, 1, 0, state);
    }
    fn power_lost(app: &mut App) {
        let result = PowerResult::Timeout;
        send(app, vec![HelperEvent::Power { result }]);
    }
    let restarted = ServiceResult::Restarted;
    let cases: &[(ServiceResult, Finish, &[TextId])] = &[
        (
            ServiceResult::Skipped,
            done,
            &[ServiceSkipped, FirstConnectAfterRestart, RestartToConnect],
        ),
        (
            ServiceResult::StartFailed,
            done,
            &[ServiceStartFailed, StartRetryScheduled, RestartToConnect],
        ),
        (restarted, |_| (), &[FirstConnectSoon, ConnectingClose]),
        (restarted, done, &[FirstConnect, ConnectingClose]),
        (
            restarted,
            |app| finished(app, Failed),
            &[ConnectFailed, FirstConnectPending, FirstConnectHelp],
        ),
        (
            restarted,
            |app| finished(app, Unavailable),
            &[FirstConnectManually, ConnectCommand],
        ),
        (
            restarted,
            |app| finished(app, PowerOff),
            &[FirstConnectPowerOff],
        ),
        (
            restarted,
            |app| {
                power_lost(app);
                done(app);
            },
            &[FirstConnectPowerOff, PowerNotRestored],
        ),
        (
            restarted,
            |app| finished(app, KeyRejected),
            &[FirstConnectKeyRejected, KeyRejectedHelp],
        ),
        (
            restarted,
            |app| finished(app, NotFound),
            &[FirstConnectNotFound],
        ),
        (
            restarted,
            |app| finished(app, Ready),
            &[ConnectReady, FirstConnectDone],
        ),
        (
            restarted,
            |app| {
                // 0 番は「書き込みだけ」にして、別の 1 台の再起動の後に待っている。
                finished(app, Failed);
                write(
                    app,
                    0,
                    replaced(0, "20261228T093000Z"),
                    ServiceResult::Skipped,
                );
                done(app);
                let created = result_of(1, DeviceResult::Created);
                write(app, 1, created, ServiceResult::Restarted);
                done(app);
                open(app, 0);
            },
            &[RestartedLater, ConnectWaiting],
        ),
    ];
    let long = "とても長い名前 and long ".repeat(6);
    for lang in LANGS {
        for name in ["Mouse", &long] {
            for (result, finish, expected) in cases {
                let other = format!("B {name}");
                let mut app = listed(lang, SMALL, &[name, &other], DeviceKind::Classic);
                app.update(Event::Bluez(Some(bluez(&[0]))));
                write(&mut app, 0, replaced(0, "20261227T093000Z"), *result);
                finish(&mut app);
                let body = check(&app);
                let context = format!("{lang:?} {expected:?}\n{}", body.join("\n"));
                let shown = first_screen(&app);
                let has = |s: &str| shown.contains(&squeeze(s));
                for &id in *expected {
                    assert!(has(text(lang, id)), "{id:?} {context}");
                }
                assert!(has(&short_name(lang, Some(name))), "{context}");
                let directory = format!("{BACKUPS}/20261227T093000Z");
                assert!(has(&format!("pkexecsh{directory}/restore.sh")), "{context}");
                assert!(has(text(lang, BackupAt)), "{context}");
                assert!(
                    body[..FIRST.min(body.len())].contains(&directory),
                    "{context}"
                );
                // 手動のコマンドは、アプリから接続できないときだけ。
                assert_eq!(
                    body.concat().contains("bluetoothctl connect"),
                    expected.contains(&FirstConnectManually)
                );
            }
        }
    }
}

/// 接続済みのデバイスの書き直しで、書き込みと起動の両方に失敗した。
#[test]
fn a_failed_start_after_a_connection_fits_the_first_screen() {
    use TextId::*;
    let long = "とても長い名前 and long ".repeat(6);
    for lang in LANGS {
        for name in ["Mouse", &long] {
            let mut app = listed(lang, SMALL, &[name], DeviceKind::Classic);
            let date = "20261227T093000Z";
            write(&mut app, 0, replaced(0, date), ServiceResult::Restarted);
            done(&mut app);
            tried(&mut app, 1, 0, ConnectState::Connected);
            let failed = result_of(0, DeviceResult::Failed);
            write(&mut app, 0, failed, ServiceResult::StartFailed);
            done(&mut app);
            let body = check(&app);
            let shown = first_screen(&app);
            for id in [
                ResultFailed,
                ServiceStartFailed,
                StartRetryScheduled,
                RestartAfterConnect,
                RestartManually,
                RestoreWith,
                BackupAt,
            ] {
                let expected = squeeze(text(lang, id));
                assert!(shown.contains(&expected), "{id:?} {body:#?}");
            }
            let directory = format!("{BACKUPS}/{date}");
            assert!(body[..FIRST].contains(&directory), "{body:#?}");
            let all = squeeze(&body.concat());
            for id in [Reconnected, FirstConnectDone, RestartToConnect] {
                assert!(!all.contains(&squeeze(text(lang, id))), "{id:?} {body:#?}");
            }
            let expected = [Button::Back, Button::RestartNow, Button::Retry];
            assert_eq!(app.buttons(), expected);
        }
    }
}

/// 最初の接続の対象でなくても、止まっている間は「接続しました」と示さない。
#[test]
fn an_earlier_connection_is_not_shown_while_the_service_is_down() {
    use TextId::*;
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["A", "B", "C"], DeviceKind::Classic);
        let kept = HelperEvent::Device {
            adapter: id(0).0,
            address: id(0).1,
            result: DeviceResult::Replaced,
            backup: None,
            services: Some(ServicesResult::Kept),
        };
        write(&mut app, 0, kept, ServiceResult::Restarted);
        // 0 番自身と、記録のない 2 番と、一覧にないデバイス。
        let other = BdAddr::new([0x0a, 0x1b, 0x2c, 0, 9, 9]);
        for address in [id(0).1, id(2).1, other] {
            let result = ReconnectResult::Connected;
            send(&mut app, vec![HelperEvent::Reconnect { address, result }]);
        }
        done(&mut app);
        let label = crate::format::label_value(lang, ConnectionLabel, text(lang, Reconnected));
        let is_shown = |app: &mut App, last: u8| {
            while app.layer().is_some() {
                press(app, &[Esc]);
            }
            press(app, &[Home]);
            press(app, &vec![Down; usize::from(last)]);
            let detail = shown(&buffer(app), areas(app).unwrap().detail);
            detail.contains(&squeeze(&label))
        };
        assert!(is_shown(&mut app, 0) && is_shown(&mut app, 2));
        let created = result_of(1, DeviceResult::Created);
        write(&mut app, 1, created, ServiceResult::StartFailed);
        done(&mut app);
        assert!(!is_shown(&mut app, 0) && !is_shown(&mut app, 2));
        open(&mut app, 0);
        let body = check(&app);
        assert!(!body.contains(&label), "{body:#?}");
        // その回の結果なので、使用中だったデバイスの一覧は残す。
        assert!(body.iter().any(|l| l == text(lang, HeadingReconnected)));
        assert!(body.iter().any(|l| l.contains(&other.to_string())));
    }
}

#[test]
fn starting_something_that_stops_another_attempt_is_told() {
    use TextId::*;
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["A", "B", "C"], DeviceKind::Classic);
        write(
            &mut app,
            0,
            replaced(0, "20261227T093000Z"),
            ServiceResult::Skipped,
        );
        done(&mut app);
        let created = result_of(1, DeviceResult::Created);
        write(&mut app, 1, created.clone(), ServiceResult::Restarted);
        done(&mut app);
        let has = |app: &App, id| {
            let body = first_screen(app);
            body.contains(&squeeze(&fill(lang, id, &["B"])))
        };
        // 順番待ちでは、1 つの文で知らせる。
        open(&mut app, 0);
        assert!(has(&app, FirstConnectQueued) && !has(&app, OtherConnecting));
        push(&mut app, Button::ConnectAgain);
        tried(&mut app, 2, 0, ConnectState::Failed);
        // 0 番を試し終えてから、1 番を試し直す。
        open(&mut app, 1);
        push(&mut app, Button::ConnectAgain);
        open(&mut app, 0);
        assert!(has(&app, OtherConnecting) && !has(&app, FirstConnectQueued));
        // 再起動が要るデバイスでも同じ。
        write(
            &mut app,
            2,
            result_of(2, DeviceResult::Created),
            ServiceResult::Skipped,
        );
        done(&mut app);
        open(&mut app, 1);
        push(&mut app, Button::ConnectAgain);
        open(&mut app, 2);
        assert!(app.buttons().contains(&Button::RestartNow));
        assert!(has(&app, OtherConnecting));
    }
}

#[test]
fn a_restart_for_another_device_removes_the_old_advice() {
    use TextId::*;
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["A", "B"], DeviceKind::Classic);
        let created = |last| result_of(last, DeviceResult::Created);
        write(&mut app, 0, created(0), ServiceResult::Skipped);
        done(&mut app);
        write(&mut app, 1, created(1), ServiceResult::Restarted);
        open(&mut app, 0);
        let body = check(&app).join("\n");
        let shown = squeeze(&body);
        assert!(shown.contains(&squeeze(text(lang, RestartedLater))));
        for id in [ServiceSkipped, RestartManually, RestartNowNote] {
            assert!(!shown.contains(&squeeze(text(lang, id))), "{id:?} {body}");
        }
        assert!(!body.contains("systemctl"));
    }
}

#[test]
fn a_later_failure_does_not_hide_the_earlier_success() {
    use TextId::*;
    for lang in LANGS {
        for result in [DeviceResult::Failed, DeviceResult::AlreadyExists] {
            let mut app = listed(lang, SMALL, &["A"], DeviceKind::Classic);
            let first = HelperEvent::Device {
                adapter: ADAPTER,
                address: id(0).1,
                result: DeviceResult::Replaced,
                backup: None,
                services: Some(ServicesResult::DroppedKind),
            };
            write(&mut app, 0, first, ServiceResult::Skipped);
            done(&mut app);
            write(&mut app, 0, result_of(0, result), ServiceResult::Skipped);
            done(&mut app);
            let body = squeeze(&check(&app).concat());
            for id in [
                ResultStillWritten,
                ServicesNotKept,
                FirstConnectAfterRestart,
            ] {
                assert!(body.contains(&squeeze(text(lang, id))), "{id:?} {body}");
            }
            let expected = if result == DeviceResult::Failed {
                ResultFailed
            } else {
                ResultRetryExists
            };
            assert!(body.contains(&squeeze(text(lang, expected))));
        }
    }
}

#[test]
fn repeated_replacements_show_how_to_return_to_the_first_settings() {
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["A"], DeviceKind::Classic);
        let dates = ["20261224T090000Z", "20261224T100000Z", "20261224T110000Z"];
        for date in dates {
            write(&mut app, 0, replaced(0, date), ServiceResult::Skipped);
            done(&mut app);
        }
        let body = check(&app);
        let position = |line: &str| body.iter().position(|l| l == line);
        let command = |date| position(&format!("pkexec sh {BACKUPS}/{date}/restore.sh"));
        let [first, second, third] = dates.map(command);
        assert!(
            first.is_some() && first < third && third < second,
            "{body:#?}"
        );
        let label = |id| position(text(lang, id));
        assert!(label(TextId::RestoreWith) < first);
        assert!(first < label(TextId::RestoreLater));
        assert!(position(&format!("{BACKUPS}/{}", dates[0])).is_some());

        // このアプリが新しく登録したものは、元の設定のバックアップではない。
        let mut app = listed(lang, SMALL, &["A"], DeviceKind::Classic);
        let created = result_of(0, DeviceResult::Created);
        write(&mut app, 0, created, ServiceResult::Skipped);
        done(&mut app);
        write(&mut app, 0, replaced(0, dates[0]), ServiceResult::Skipped);
        done(&mut app);
        let body = check(&app);
        assert!(
            body.iter()
                .any(|l| l == text(lang, TextId::BackupOfWritten))
        );
        assert!(!body.iter().any(|l| l == text(lang, TextId::BackupAt)));
    }
}

#[test]
fn a_manual_restart_is_not_demanded_after_trying_to_connect() {
    use TextId::*;
    let command = "rc-service bluetooth restart";
    for lang in LANGS {
        let has = |app: &App, id| {
            let body = squeeze(&check(app).concat());
            body.contains(&squeeze(text(lang, id)))
        };
        let written = |state: Option<ConnectState>| {
            let mut app = listed(lang, SMALL, &["A"], DeviceKind::Classic);
            app.env.systemd = false;
            let created = result_of(0, DeviceResult::Created);
            write(&mut app, 0, created, ServiceResult::Skipped);
            done(&mut app);
            if let Some(state) = state {
                push(&mut app, Button::ConnectAgain);
                tried(&mut app, 1, 0, state);
            }
            app
        };
        let app = written(None);
        assert!(has(&app, ServiceSkipped) && has(&app, RestartManually));
        assert!(has(&app, RestartManuallyToConnect) && !has(&app, RestartIfNotDone));

        let app = written(Some(ConnectState::Failed));
        assert!(has(&app, RestartIfNotDone) && has(&app, RestartManuallyOther));
        assert!(!has(&app, ServiceSkipped) && !has(&app, RestartManually));
        assert!(check(&app).iter().any(|l| l.ends_with(command)));

        let app = written(Some(ConnectState::NotFound));
        assert!(has(&app, FirstConnectNotFoundManual) && !has(&app, FirstConnectNotFound));

        let app = written(Some(ConnectState::Connected));
        assert!(has(&app, FirstConnectDone) && has(&app, RestartedLater));
        assert!(!has(&app, RestartIfNotDone) && !check(&app).concat().contains(command));
    }
}

#[test]
fn a_device_that_did_not_return_is_shown_with_the_result() {
    use TextId::*;
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["A", "B"], DeviceKind::Classic);
        let created = result_of(0, DeviceResult::Created);
        write(&mut app, 0, created, ServiceResult::Restarted);
        let result = ReconnectResult::Failed;
        let address = id(1).1;
        send(&mut app, vec![HelperEvent::Reconnect { address, result }]);
        done(&mut app);
        let body = check(&app);
        let row = format!("- B  {address}: {}", text(lang, WakeDevice));
        assert!(body.contains(&row), "{body:#?}");
        assert!(first_screen(&app).contains(&squeeze(text(lang, WakeDeviceHelp))));
        // 一覧にあれば、その詳細にも出す。
        press(&mut app, &[Esc, Down]);
        let detail = shown(&buffer(&app), areas(&app).unwrap().detail);
        for id in [NotWrittenYet, WakeDevice, WakeDeviceHelp] {
            assert!(detail.contains(&squeeze(text(lang, id))), "{id:?}");
        }
    }
}

#[test]
fn a_sudden_end_shows_how_to_undo() {
    use TextId::*;
    for lang in LANGS {
        for is_written in [true, false] {
            let mut app = listed(lang, SMALL, &["A"], DeviceKind::Classic);
            open(&mut app, 0);
            push(&mut app, Button::WriteAndRestart);
            let name = StageName::Writing;
            send(&mut app, vec![READY, HelperEvent::Stage { name }]);
            if is_written {
                send(&mut app, vec![replaced(0, "20261224T090000Z")]);
            }
            app.update(Event::HelperExited {
                code: Some(137),
                ready_seen: true,
                done_seen: false,
            });
            let body = check(&app);
            let all = squeeze(&body.concat());
            for id in [ErrHelperDied, ServiceUnknown, HintDied, CheckService] {
                assert!(all.contains(&squeeze(text(lang, id))), "{id:?} {body:#?}");
            }
            assert!(
                body.iter()
                    .any(|l| l == "pkexec systemctl restart bluetooth")
            );
            if is_written {
                let directory = format!("{BACKUPS}/20261224T090000Z");
                let first = &body[..FIRST];
                assert!(first.contains(&format!("pkexec sh {directory}/restore.sh")));
                assert!(first.contains(&directory), "{body:#?}");
            }
        }
    }
}

#[test]
fn a_device_missing_from_the_list_tells_what_to_read() {
    for lang in LANGS {
        let mut app = listed(lang, SMALL, &["A"], DeviceKind::Classic);
        let created = result_of(0, DeviceResult::Created);
        write(&mut app, 0, created, ServiceResult::Skipped);
        done(&mut app);
        press(&mut app, &[Esc, Char('o'), Enter, Down]);
        app.update(Event::Paste("/other".into()));
        press(&mut app, &[Enter]);
        app.update(Event::Loaded(Ok(loaded())));
        push(&mut app, Button::Continue);
        let list = lines(&buffer(&app), areas(&app).unwrap().list);
        let heading = text(lang, TextId::ListNotInSource);
        assert!(list.iter().any(|l| l.contains(heading)), "{list:#?}");
        let source = shown(&buffer(&app), areas(&app).unwrap().source);
        assert!(source.contains(&squeeze(text(lang, TextId::MayBeStale))));
        press(&mut app, &[End, Enter]);
        let body = squeeze(&check(&app).concat());
        assert!(body.contains(&squeeze(text(lang, TextId::WriteFromSource))));
        assert!(body.contains("/run/media/user/"));
    }
}

// ---- そのほか ----

#[test]
fn states_and_notices_fit_their_space() {
    use TextId::*;
    let long = "とても長い名前".repeat(20);
    let address = BdAddr::new([0xff; 6]);
    for lang in LANGS {
        for id in [Reconnected, Reconnecting, WakeDevice] {
            let row = crate::format::state_row(lang, Some(&long), address, id);
            assert!(width(&row) <= 70, "{row}");
        }
        // 知らせは 2 行まで。
        for notice in [
            Notice::QuitPending,
            Notice::CannotWrite,
            Notice::ArrowToInput,
        ] {
            assert!(wrap(notice_text(lang, notice), 76).len() <= 2, "{notice:?}");
        }
    }
}

/// 80×24 での、最前面のキー案内。
#[track_caller]
fn keys(app: &App) -> String {
    check(app);
    let page = build(app, SMALL).map(|(page, _)| page);
    let keys = page.as_ref().map_or(panes::KEYS, |p| &p.keys);
    let line = page::footer(app.config.lang, theme(app), keys).to_string();
    assert!(width(&line) <= 80, "{} 桁: {line}", width(&line));
    line
}

/// Vim 系のキーは、矢印の後に添える。入力欄では文字として入るので出さない。
#[test]
fn the_keys_of_every_screen_fit() {
    for lang in LANGS {
        let mut app = app(lang, SMALL);
        let app = &mut app;
        // 入手方法、場所の指定の候補。
        assert!(keys(app).starts_with(" ↑↓/jk "));
        press(app, &[Enter]);
        assert!(keys(app).starts_with(" ↑↓/jk "));
        press(app, &[Down]);
        let input = keys(app);
        assert!(
            input.starts_with(" ↑↓ ") && !input.contains("jk"),
            "{input}"
        );
        assert!(
            input.contains("Ctrl+C") && !input.contains(" q "),
            "{input}"
        );
        press(app, &[Char('?')]);
        assert!(keys(app).starts_with(" ↑↓/jk PgUp/PgDn "));
        press(app, &[Esc, Home, Char('/'), Enter]);
        assert_eq!(app.screen(), ScreenId::Loading);
        assert!(!keys(app).contains("jk"));
        app.update(Event::Loaded(Ok(loaded())));
        assert_eq!(app.screen(), ScreenId::Stale);
        assert!(keys(app).contains("  ←→/hl "));
        push(app, Button::Continue);
        assert!(keys(app).starts_with(" ↑↓/jk Home/End "));

        let mut app = listed(lang, SMALL, &["A", "B"], DeviceKind::Classic);
        open(&mut app, 0);
        assert!(keys(&app).contains("  ←→/hl "));
        push(&mut app, Button::WriteAndRestart);
        app.update(Event::HelperExited {
            code: Some(126),
            ready_seen: false,
            done_seen: false,
        });
        assert_eq!(app.screen(), ScreenId::Error);
        assert!(keys(&app).contains("  ←→/hl "));
        press(&mut app, &[Esc]);
        let created = result_of(0, DeviceResult::Created);
        write(&mut app, 0, created, ServiceResult::Restarted);
        // ボタンが［閉じる］だけ。
        assert_eq!(app.screen(), ScreenId::Result);
        let one = keys(&app);
        assert!(one.contains("/jk") && !one.contains("/hl"), "{one}");
        done(&mut app);
        assert!(keys(&app).contains("  ←→/hl "));
    }
}

#[test]
fn every_load_error_fits() {
    let path = std::path::PathBuf::from("/x");
    for error in [
        LoadError::NotFound(path.clone()),
        LoadError::PermissionDenied(path.clone()),
        LoadError::Io(path.clone(), std::io::ErrorKind::TimedOut),
        LoadError::NotAWindowsDrive(path),
        LoadError::NotAHive,
        LoadError::NotARegFile,
        LoadError::Corrupt,
        LoadError::TooLarge,
        LoadError::NoControlSet,
        LoadError::AmbiguousControlSet,
        LoadError::NoBluetoothKeys,
    ] {
        for lang in LANGS {
            let mut app = app(lang, SMALL);
            press(&mut app, &[Enter, Enter]);
            app.update(Event::Loaded(Err(error.clone())));
            assert_eq!(app.screen(), ScreenId::Error);
            assert!(!check(&app).concat().contains("TimedOut"));
        }
    }
}

#[test]
fn commands_stay_on_one_line() {
    for size in [SMALL, (84, 24), (120, 40)] {
        for (i, method) in Method::ALL.into_iter().enumerate() {
            let mut app = app(Lang::Ja, size);
            press(&mut app, &vec![Down; i]);
            press(&mut app, &[Char('?')]);
            let body = check(&app);
            for item in guide(method) {
                if let GuideItem::Command(command) = item {
                    assert!(body.iter().any(|l| l == command), "{command}");
                }
            }
        }
    }
}

#[test]
fn the_status_is_shown_per_adapter() {
    let mut app = app(Lang::Ja, SMALL);
    press(&mut app, &[Enter, Enter]);
    app.update(Event::Loaded(Ok(loaded())));
    push(&mut app, Button::Continue);
    let has = |app: &App, id| {
        let detail = panes::detail(app, 29);
        let detail: String = detail.iter().map(ToString::to_string).collect();
        squeeze(&detail).contains(&squeeze(text(Lang::Ja, id)))
    };
    assert!(!has(&app, TextId::AdapterMissing), "まだ分からない");
    app.update(Event::Bluez(Some(BluezState::default())));
    assert!(has(&app, TextId::AdapterMissing));
    app.update(Event::Bluez(Some(bluez(&[]))));
    assert!(!has(&app, TextId::AdapterMissing));
    assert!(has(&app, TextId::StatusNotPaired));
}
