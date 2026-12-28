//! 状態遷移の単体テスト。

use super::*;
use dualbooth_core::protocol::{PowerResult, PrepareCode};
use dualbooth_core::{BluezAdapter, BluezDevice, DeviceKeys, Reason, Secret16, Side, Unwritable};

const ADAPTER: BdAddr = BdAddr::new([0x0a, 0x1b, 0x2c, 0, 0, 1]);

fn addr(last: u8) -> BdAddr {
    BdAddr::new([0x0a, 0x1b, 0x2c, 0, 0, last])
}

fn app_with(elevators: Vec<Elevator>) -> App {
    App::new(
        Config {
            lang: Lang::Ja,
            color: ColorMode::None,
            sandbox: true,
        },
        Environment {
            drives: vec!["/mnt/c".into()],
            elevators,
            systemd: true,
            untrusted_helper: None,
        },
    )
}

fn loaded(devices: &[u8]) -> Loaded {
    let devices = devices.iter().map(|&last| Device {
        address: addr(last),
        name: Some(format!("Device {last}")),
        kind: DeviceKind::Classic,
        keys: DeviceKeys {
            // 9 番だけは書き込めない。
            link_key: (last != 9).then(|| Secret16::new([last; 16])),
            le: None,
        },
        problems: (last == 9)
            .then_some(Unwritable {
                side: Side::Classic,
                reason: Reason::BadKeyLength,
            })
            .into_iter()
            .collect(),
    });
    Loaded {
        adapters: vec![Adapter {
            address: ADAPTER,
            devices: devices.collect(),
        }],
        stale: vec![],
        applied_log_entries: 0,
    }
}

fn bluez(paired: &[u8]) -> Option<BluezState> {
    Some(BluezState {
        adapters: vec![BluezAdapter {
            address: ADAPTER,
            path: "/org/bluez/hci0".into(),
            powered: true,
        }],
        devices: paired
            .iter()
            .map(|&last| BluezDevice {
                adapter: ADAPTER,
                address: addr(last),
                name: None,
                paired: true,
                connected: false,
                path: String::new(),
            })
            .collect(),
    })
}

fn press(app: &mut App, codes: &[KeyCode]) -> Vec<Effect> {
    let mut effects = vec![];
    for &code in codes {
        effects = app.update(Event::Key(code.into()));
    }
    effects
}

use KeyCode::{Char, Down, Enter, Esc, Home, Right};

fn id(last: u8) -> DeviceId {
    (ADAPTER, addr(last))
}

/// 一覧まで進み、`paired` だけが登録済みと分かった状態。
fn at_devices(devices: &[u8], paired: &[u8]) -> App {
    let mut app = app_with(vec![Elevator::Pkexec, Elevator::Sudo]);
    let effects = press(&mut app, &[Enter, Enter]);
    assert_eq!(
        effects,
        [Effect::Load(Source::WindowsDrive("/mnt/c".into()))]
    );
    app.update(Event::Loaded(Ok(loaded(devices))));
    app.update(Event::Bluez(bluez(paired)));
    assert_eq!(app.modals(), []);
    app
}

fn exited(code: Option<i32>, ready_seen: bool, done_seen: bool) -> Event {
    Event::HelperExited {
        code,
        ready_seen,
        done_seen,
    }
}

fn helper(app: &mut App, events: Vec<HelperEvent>) {
    for event in events {
        app.update(Event::Helper(event));
    }
}

fn device_event(last: u8, result: DeviceResult) -> HelperEvent {
    HelperEvent::Device {
        adapter: ADAPTER,
        address: addr(last),
        result,
        backup: None,
        services: None,
    }
}

fn service(result: ServiceResult) -> HelperEvent {
    HelperEvent::Service {
        result,
        retry_scheduled: None,
    }
}

const READY: HelperEvent = HelperEvent::Ready {
    version: protocol::VERSION,
};
const DONE_EXIT: (Option<i32>, bool, bool) = (Some(0), true, true);
const REFUSED_EXIT: (Option<i32>, bool, bool) = (Some(1), true, false);

fn exits(app: &mut App, (code, ready_seen, done_seen): (Option<i32>, bool, bool)) {
    app.update(exited(code, ready_seen, done_seen));
}

fn focus(app: &mut App, last: u8) {
    press(app, &[Home]);
    while app.focused() != Some(id(last)) {
        let before = app.focused();
        press(app, &[Down]);
        assert_ne!(app.focused(), before, "{last} がない");
    }
}

/// メイン画面から、`last` の確認か結果を開く。
fn open(app: &mut App, last: u8) -> Vec<Effect> {
    while !app.modals().is_empty() {
        press(app, &[Esc]);
    }
    focus(app, last);
    press(app, &[Enter])
}

#[track_caller]
fn push(app: &mut App, button: Button) -> Vec<Effect> {
    let buttons = app.buttons();
    let index = buttons.iter().position(|&b| b == button);
    let index = index.unwrap_or_else(|| panic!("{button:?} がない: {buttons:?}"));
    press(app, &[KeyCode::Left; 5]);
    press(app, &vec![Right; index]);
    press(app, &[Enter])
}

/// `last` の確認を開いて承認する。
fn approve(app: &mut App, last: u8, button: Button) -> Vec<Effect> {
    open(app, last);
    if app.screen() == ScreenId::Result {
        let retry = [Button::WriteAgain, Button::Retry];
        let button = retry.into_iter().find(|b| app.buttons().contains(b));
        push(app, button.expect("書き直せない"));
    }
    assert_eq!(app.screen(), ScreenId::Confirm);
    let effects = push(app, button);
    assert_eq!(app.screen(), ScreenId::Writing);
    effects
}

/// 1 番（新規）を書き込み始めた状態。
fn writing() -> (App, Vec<Effect>) {
    let mut app = at_devices(&[1, 2, 3], &[2]);
    let effects = approve(&mut app, 1, Button::WriteAndRestart);
    (app, effects)
}

fn done(app: &mut App) -> Vec<Effect> {
    let effects = app.update(Event::Helper(HelperEvent::Done));
    exits(app, DONE_EXIT);
    effects
}

/// 新しく登録し、サービスの結果が `result` になったところ。`done` の直前まで。
fn write(app: &mut App, last: u8, button: Button, result: ServiceResult) -> Vec<Effect> {
    let effects = approve(app, last, button);
    let created = device_event(last, DeviceResult::Created);
    helper(app, vec![READY, created, service(result)]);
    effects
}

/// 書き込みだけを行い、メイン画面に戻る。
fn write_only(app: &mut App, last: u8) {
    write(app, last, Button::WriteOnly, ServiceResult::Skipped);
    assert_eq!(done(app), []);
    press(app, &[Esc]);
}

/// 1 番への接続を試しているところ。
fn connecting() -> App {
    let mut app = at_devices(&[1, 2, 3], &[]);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    assert_eq!(done(&mut app), [connect_to(1, 1)]);
    app
}

fn connect_to(session: u32, last: u8) -> Effect {
    Effect::Connect {
        session,
        device: id(last),
    }
}

fn report(app: &mut App, session: u32, last: u8, state: ConnectState) {
    let effects = app.update(Event::Connect {
        session,
        device: id(last),
        state,
    });
    assert_eq!(effects, []);
}

fn finished(app: &mut App, session: u32) -> Vec<Effect> {
    app.update(Event::ConnectFinished { session })
}

fn power(result: PowerResult) -> HelperEvent {
    HelperEvent::Power { result }
}

fn reconnect(last: u8, result: ReconnectResult) -> HelperEvent {
    let address = addr(last);
    HelperEvent::Reconnect { address, result }
}

/// `last` を `date` の日時のバックアップを作って置き換えた応答。
fn replaced(last: u8, date: &str, services: ServicesResult) -> HelperEvent {
    HelperEvent::Device {
        adapter: ADAPTER,
        address: addr(last),
        result: DeviceResult::Replaced,
        backup: Some(format!("/b/{date}/{ADAPTER}/{}/info", addr(last))),
        services: Some(services),
    }
}

#[track_caller]
fn record(app: &App, last: u8) -> &Record {
    app.records.get(id(last)).expect("記録がない")
}

fn row(app: &App, last: u8) -> RowState {
    app.records.row_state(id(last), &app.activity())
}

fn failure(app: &App) -> &Failure {
    match app.layer().map(|l| &l.modal) {
        Some(Modal::Error(error)) => &error.failure,
        _ => panic!("{:?}", app.modals()),
    }
}

fn layer_focus(app: &App) -> usize {
    app.layer().expect("モーダルがない").focus
}

// ---- メイン画面 ----

#[test]
fn the_source_is_asked_first_and_can_be_closed() {
    let mut app = app_with(vec![]);
    assert_eq!(app.modals(), [ScreenId::Source]);
    press(&mut app, &[Char('o')]);
    assert_eq!(app.modals(), [ScreenId::Source]);
    press(&mut app, &[Esc]);
    assert_eq!(app.screen(), ScreenId::Devices);
    assert_eq!(app.focused(), None);
    assert_eq!(press(&mut app, &[Down, Enter, Esc]), []);
    assert_eq!(app.modals(), []);
    press(&mut app, &[Char('o')]);
    assert_eq!(app.modals(), [ScreenId::Source]);
}

#[test]
fn enter_opens_one_device() {
    let mut app = at_devices(&[1, 2, 9], &[]);
    assert_eq!(app.focused(), Some(id(1)));
    press(&mut app, &[Char(' ')]);
    assert_eq!((app.modals(), app.notice), (vec![], None));
    let effects = open(&mut app, 2);
    assert_eq!(effects, [Effect::QueryBluez, Effect::ReadKeyboards]);
    assert_eq!(app.modals(), [ScreenId::Confirm]);
    assert_eq!((app.target(), layer_focus(&app)), (Some(id(2)), 0));
    // モーダルが開いている間、一覧には届かない。
    press(&mut app, &[Down, Char('o')]);
    assert_eq!(app.focused(), Some(id(2)));
    assert_eq!(app.modals(), [ScreenId::Confirm]);
    // 書き込めないデバイスでは、理由を知らせる。
    assert_eq!(open(&mut app, 9), []);
    assert_eq!(app.modals(), []);
    assert_eq!(app.notice, Some(Notice::CannotWrite));
}

#[test]
fn a_handled_device_opens_its_result() {
    let mut app = at_devices(&[1, 2], &[]);
    write_only(&mut app, 1);
    assert_eq!(open(&mut app, 1), [Effect::QueryBluez]);
    assert_eq!(app.modals(), [ScreenId::Result]);
    push(&mut app, Button::WriteAgain);
    assert_eq!(app.modals(), [ScreenId::Result, ScreenId::Confirm]);
    press(&mut app, &[Esc]);
    assert_eq!(app.modals(), [ScreenId::Result]);
    assert_eq!(press(&mut app, &[Esc]), [Effect::QueryBluez]);
    assert_eq!(app.modals(), []);
}

// ---- Vim 系の別名 ----

#[test]
fn vim_keys_stand_for_the_existing_keys() {
    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
    const CONTROL: KeyModifiers = KeyModifiers::CONTROL;
    let alias = |c, modifiers| vim_alias(KeyEvent::new(Char(c), modifiers));
    let plain = [
        ('j', Down),
        ('k', KeyCode::Up),
        ('h', KeyCode::Left),
        ('l', Right),
        ('g', Home),
        ('G', KeyCode::End),
    ];
    for (c, code) in plain {
        assert_eq!(alias(c, NONE), Some(code), "{c}");
        // Shift の印は、付ける端末と付けない端末がある。
        assert_eq!(alias(c, SHIFT), Some(code), "{c}");
    }
    let control = [('d', KeyCode::PageDown), ('u', KeyCode::PageUp)];
    for (c, code) in control {
        assert_eq!(alias(c, CONTROL), Some(code), "{c}");
    }
    // ほかの文字と修飾キーの組み合わせは、どれも別名ではない。
    for c in ' '..='~' {
        for modifiers in KeyModifiers::all().iter().chain([NONE]) {
            for modifiers in [
                modifiers,
                modifiers | CONTROL,
                modifiers | KeyModifiers::ALT,
            ] {
                let is_alias = match modifiers.difference(SHIFT) {
                    NONE => plain.iter().any(|&(p, _)| p == c),
                    CONTROL => control.iter().any(|&(p, _)| p == c),
                    _ => false,
                };
                let found = alias(c, modifiers).is_some();
                assert_eq!(found, is_alias, "{c} {modifiers:?}");
            }
        }
    }
    for code in [Down, Enter, Esc, KeyCode::PageDown] {
        assert_eq!(vim_alias(code.into()), None);
    }
}

#[test]
fn modified_keys_are_ignored_except_for_the_aliases() {
    let mut app = at_devices(&[1, 2, 3], &[]);
    let send = |app: &mut App, c, modifiers| {
        assert_eq!(
            app.update(Event::Key(KeyEvent::new(Char(c), modifiers))),
            []
        );
    };
    send(&mut app, 'G', KeyModifiers::SHIFT);
    assert_eq!(app.focused(), Some(id(3)));
    for (c, modifiers) in [
        ('k', KeyModifiers::CONTROL),
        ('k', KeyModifiers::ALT),
        ('K', KeyModifiers::SHIFT),
        ('u', KeyModifiers::NONE),
        ('u', KeyModifiers::CONTROL | KeyModifiers::ALT),
    ] {
        send(&mut app, c, modifiers);
        assert_eq!(app.focused(), Some(id(3)), "{c} {modifiers:?}");
    }
    send(&mut app, 'k', KeyModifiers::NONE);
    assert_eq!(app.focused(), Some(id(2)));
}

/// 入力欄では文字として入り、上に重ねた取得手順では別名として働く。
#[test]
fn vim_keys_are_typed_only_in_the_input() {
    let mut app = app_with(vec![]);
    press(&mut app, &[Enter, Char('j')]);
    assert!(!app.is_input_focused(), "文字では入力欄に移らない");
    assert_eq!(app.notice, Some(Notice::ArrowToInput));
    press(&mut app, &[Down]);
    assert_eq!(app.notice, None);
    press(&mut app, &['j', 'k', 'h', 'l', 'g', 'G'].map(Char));
    let half_page = |c| Event::Key(KeyEvent::new(Char(c), KeyModifiers::CONTROL));
    app.update(half_page('d'));
    app.update(half_page('u'));
    assert_eq!(app.location().input, "jkhlgG");

    // 候補のない方法では、はじめから入力欄。手順が最も長い方法で、スクロールも確かめる。
    press(&mut app, &[Esc, Down, Down, Enter, Char('j'), Char('?')]);
    let scroll = |app: &App| app.layer().unwrap().scroll;
    let max = ui::max_scroll(&app);
    assert!(max > 0);
    press(&mut app, &[Char('G')]);
    assert_eq!(scroll(&app), max);
    press(&mut app, &[Char('g')]);
    app.update(half_page('d'));
    assert_eq!(scroll(&app), max.min(12));
    press(&mut app, &[Char('?')]);
    assert_eq!(app.location().input, "j");
}

// ---- 確認と書き込み ----

#[test]
fn the_request_has_only_the_focused_device() {
    for (last, replace) in [(1, false), (2, true)] {
        let mut app = at_devices(&[1, 2, 3], &[2]);
        let effects = approve(&mut app, last, Button::WriteAndRestart);
        let [Effect::RunHelper { elevator, request }] = &effects[..] else {
            panic!("{effects:?}");
        };
        assert_eq!(*elevator, Elevator::Pkexec);
        let Request::Write {
            restart: true,
            devices,
            ..
        } = request
        else {
            panic!("{request:?}");
        };
        let [device] = &devices[..] else {
            panic!("{devices:?}");
        };
        assert_eq!((device.adapter, device.address), id(last));
        assert_eq!(device.replace, replace);
    }
}

#[test]
fn unknown_devices_are_sent_as_replacements() {
    let mut app = at_devices(&[1], &[]);
    app.update(Event::Bluez(None));
    let effects = approve(&mut app, 1, Button::WriteOnly);
    assert!(matches!(
        &effects[..],
        [Effect::RunHelper { request: Request::Write { restart: false, devices, .. }, .. }]
            if devices[0].replace
    ));
}

#[test]
fn a_changed_plan_resets_the_focus() {
    let mut app = at_devices(&[1], &[]);
    open(&mut app, 1);
    press(&mut app, &[Right]);
    app.update(Event::Bluez(bluez(&[])));
    assert_eq!(layer_focus(&app), 1);
    app.update(Event::Bluez(bluez(&[1])));
    assert_eq!(layer_focus(&app), 0);
    press(&mut app, &[Right]);
    let keyboard = BtKeyboard {
        name: "K".into(),
        address: Some(addr(1)),
    };
    // 取得手順の下でも同じ。
    press(&mut app, &[Char('?')]);
    app.update(Event::Keyboards(vec![keyboard]));
    press(&mut app, &[Char('?')]);
    assert_eq!(layer_focus(&app), 0);
    assert_eq!(press(&mut app, &[Enter]), []);
    assert_eq!(app.modals(), []);

    // 中止する接続がなくなっただけなら戻さない。
    let mut app = connecting();
    open(&mut app, 2);
    press(&mut app, &[Right]);
    finished(&mut app, 1);
    assert_eq!(layer_focus(&app), 1);
}

#[test]
fn an_attempt_that_starts_later_resets_the_focus() {
    let mut app = at_devices(&[1, 2, 3], &[]);
    write_only(&mut app, 2);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    done(&mut app);
    // 書き直す確認を開いている間に、そのデバイス自身の順番が来た。
    open(&mut app, 2);
    push(&mut app, Button::WriteAgain);
    press(&mut app, &[Right]);
    assert_eq!(finished(&mut app, 1), [connect_to(2, 2)]);
    assert_eq!(app.screen(), ScreenId::Confirm);
    assert_eq!(layer_focus(&app), 0);
}

#[test]
fn keys_are_ignored_while_writing() {
    let (mut app, _) = writing();
    let ctrl_c = KeyEvent::new(Char('c'), KeyModifiers::CONTROL);
    assert_eq!(app.update(Event::Key(ctrl_c)), []);
    assert_eq!(press(&mut app, &[Char('q'), Char('?'), Esc, Enter]), []);
    assert_eq!(app.screen(), ScreenId::Writing);
    assert_eq!(app.notice, Some(Notice::NoInput));
    helper(&mut app, vec![READY, service(ServiceResult::Restarted)]);
    assert_eq!(app.modals(), [ScreenId::Result], "確認には戻らない");
    assert_eq!(app.notice, None);
    assert_eq!(app.update(Event::Key(ctrl_c)), [Effect::Quit]);
    press(&mut app, &[Esc]);
    assert_eq!(app.modals(), []);
}

#[test]
fn a_cancelled_authentication_can_be_retried_or_left() {
    let (mut app, first) = writing();
    app.update(exited(Some(126), false, false));
    assert_eq!(app.modals(), [ScreenId::Confirm, ScreenId::Error]);
    assert_eq!(*failure(&app), Failure::AuthCancelled);
    assert_eq!(press(&mut app, &[Enter]), first);
    assert_eq!(app.modals(), [ScreenId::Confirm, ScreenId::Writing]);
    app.update(exited(Some(127), false, false));
    assert_eq!(*failure(&app), Failure::AuthFailed);
    // 別の手段に変えてから、やり直す。
    push(&mut app, Button::ChooseElevator);
    let effects = press(&mut app, &[Enter]);
    assert!(matches!(
        effects[..],
        [Effect::RunHelper {
            elevator: Elevator::Sudo,
            ..
        }]
    ));
    app.update(exited(Some(126), false, false));
    assert_eq!(
        *failure(&app),
        Failure::AuthFailed,
        "126 を取り消しとするのは pkexec だけ"
    );
    press(&mut app, &[Esc]);
    assert_eq!(app.modals(), [ScreenId::Confirm]);
    assert_eq!((app.target(), layer_focus(&app)), (Some(id(1)), 0));
    assert_eq!(row(&app, 1), RowState::Untouched);
}

#[test]
fn refusals_return_to_the_confirmation() {
    for (event, expected) in [
        (HelperEvent::Busy, Failure::Busy),
        (
            HelperEvent::Rejected {
                code: RejectCode::UnsafePath,
            },
            Failure::UnsafePath,
        ),
        (
            HelperEvent::Rejected {
                code: RejectCode::BadValue,
            },
            Failure::Rejected,
        ),
        (
            HelperEvent::PrepareFailed {
                code: PrepareCode::NoSpace,
            },
            Failure::Prepare(PrepareCode::NoSpace),
        ),
        (HelperEvent::Ready { version: 99 }, Failure::HelperVersion),
    ] {
        let (mut app, _) = writing();
        helper(&mut app, vec![READY, event]);
        app.update(exited(Some(1), true, false));
        assert_eq!(*failure(&app), expected);
        press(&mut app, &[Esc]);
        assert_eq!(app.modals(), [ScreenId::Confirm]);
        assert_eq!(app.target(), Some(id(1)));
    }
}

#[test]
fn a_missing_helper_and_a_missing_elevator_write_nothing() {
    let (mut app, _) = writing();
    app.update(exited(None, false, false));
    assert_eq!(*failure(&app), Failure::HelperMissing);

    let mut app = at_devices(&[1], &[]);
    app.env.elevators.clear();
    open(&mut app, 1);
    assert_eq!(push(&mut app, Button::WriteAndRestart), []);
    assert_eq!(app.modals(), [ScreenId::Confirm, ScreenId::Error]);
    assert_eq!(*failure(&app), Failure::NoElevator);
    press(&mut app, &[Esc]);
    assert_eq!(layer_focus(&app), 0);
}

#[test]
fn a_sudden_end_is_a_result_with_how_to_undo() {
    let stage = HelperEvent::Stage {
        name: StageName::Writing,
    };
    // 書けたと分かった後。
    let mut app = at_devices(&[1, 2], &[2]);
    approve(&mut app, 2, Button::WriteAndRestart);
    let written = replaced(2, "d1", ServicesResult::Kept);
    helper(&mut app, vec![READY, stage.clone(), written]);
    app.update(exited(Some(137), true, false));
    assert_eq!(app.modals(), [ScreenId::Result]);
    assert!(record(&app, 2).has_died && record(&app, 2).is_written());
    assert_eq!(record(&app, 2).undos[0].script, "/b/d1/restore.sh");
    assert_eq!(app.records.service_down, Some(ServiceDown::Unknown));
    let expected = [Button::Back, Button::RestartNow, Button::WriteAgain];
    assert_eq!(app.buttons(), expected);

    // 書けたかどうか分からない。
    let (mut app, _) = writing();
    helper(&mut app, vec![READY, stage.clone()]);
    app.update(exited(Some(137), true, false));
    assert_eq!(record(&app, 1).result, None);
    assert_eq!(row(&app, 1), RowState::NeedsRestart);
    let expected = [Button::Back, Button::RestartNow, Button::Retry];
    assert_eq!(app.buttons(), expected);

    // 書き込みだけなら、サービスは動いている。
    let mut app = at_devices(&[1], &[]);
    approve(&mut app, 1, Button::WriteOnly);
    helper(&mut app, vec![READY, stage]);
    app.update(exited(Some(137), true, false));
    assert_eq!(app.records.service_down, None);
    assert_eq!(app.restart_need(id(1)), RestartNeed::Needed);

    // 1 つも進んでいない。
    let (mut app, _) = writing();
    helper(&mut app, vec![READY]);
    app.update(exited(Some(137), true, false));
    assert_eq!(app.modals(), [ScreenId::Result]);
    assert_eq!(app.buttons(), [Button::Back, Button::Retry]);
    assert_eq!(row(&app, 1), RowState::ResultUnknown);
    push(&mut app, Button::Retry);
    assert_eq!(app.modals(), [ScreenId::Result, ScreenId::Confirm]);

    // 結果を見せた後なら、そのまま続ける。
    let (mut app, _) = writing();
    let created = device_event(1, DeviceResult::Created);
    let restarted = service(ServiceResult::Restarted);
    helper(&mut app, vec![READY, created, restarted]);
    let effects = app.update(exited(Some(137), true, false));
    assert_eq!(effects, [connect_to(1, 1)]);
    assert!(record(&app, 1).has_died && record(&app, 1).is_written());
}

#[test]
fn existing_devices_are_confirmed_as_replacements() {
    let (mut app, _) = writing();
    let exists = device_event(1, DeviceResult::AlreadyExists);
    helper(
        &mut app,
        vec![READY, exists, service(ServiceResult::Skipped)],
    );
    assert_eq!(done(&mut app), []);
    assert_eq!(row(&app, 1), RowState::NotWritten);
    push(&mut app, Button::Retry);
    assert_eq!(app.screen(), ScreenId::Confirm);
    // 問い合わせで登録が見えなくても、置き換えとして送る。
    app.update(Event::Bluez(bluez(&[])));
    let effects = push(&mut app, Button::WriteAndRestart);
    assert!(matches!(
        &effects[..],
        [Effect::RunHelper { request: Request::Write { devices, .. }, .. }]
            if devices[0].replace
    ));
}

#[test]
fn a_device_without_a_result_counts_as_failed() {
    let (mut app, _) = writing();
    helper(&mut app, vec![READY, service(ServiceResult::StopFailed)]);
    assert_eq!(app.buttons(), [Button::Back], "done までは選べない");
    done(&mut app);
    assert_eq!(record(&app, 1).result, Some(DeviceResult::Failed));
    assert_eq!(app.buttons(), [Button::Back, Button::Retry]);

    // サービスの結果もないまま終わった。
    let (mut app, _) = writing();
    helper(&mut app, vec![READY]);
    done(&mut app);
    assert_eq!(app.modals(), [ScreenId::Result]);
    assert_eq!(record(&app, 1).result, Some(DeviceResult::Failed));
}

#[test]
fn restarting_later_keeps_the_written_results() {
    let mut app = at_devices(&[1], &[]);
    write_only(&mut app, 1);
    open(&mut app, 1);
    let effects = push(&mut app, Button::RestartNow);
    assert!(matches!(
        effects[..],
        [Effect::RunHelper {
            request: Request::Restart { .. },
            ..
        }]
    ));
    app.update(exited(Some(1), false, false));
    assert_eq!(app.modals(), [ScreenId::Result, ScreenId::Error]);
    press(&mut app, &[Esc]);
    assert_eq!(app.modals(), [ScreenId::Result]);
    push(&mut app, Button::RestartNow);
    helper(&mut app, vec![READY, service(ServiceResult::Restarted)]);
    assert_eq!(done(&mut app), [connect_to(1, 1)]);
    assert!(record(&app, 1).is_written());
    assert_eq!(app.buttons(), [Button::Back, Button::StopConnecting]);
}

#[test]
fn a_late_exit_after_done_does_not_end_the_next_run() {
    // 遅れた通知は、次の補助コマンドの ready の前にも後にも届きうる。
    for is_after_ready in [false, true] {
        let mut app = at_devices(&[1], &[]);
        write(&mut app, 1, Button::WriteOnly, ServiceResult::Skipped);
        helper(&mut app, vec![HelperEvent::Done]);
        push(&mut app, Button::RestartNow);
        assert_eq!(app.screen(), ScreenId::Writing);
        if is_after_ready {
            helper(&mut app, vec![READY]);
        }
        exits(&mut app, DONE_EXIT);
        assert_eq!(app.screen(), ScreenId::Writing);
        if !is_after_ready {
            helper(&mut app, vec![READY]);
        }
        helper(&mut app, vec![service(ServiceResult::Restarted)]);
        done(&mut app);
        let result = record(&app, 1).service_result();
        assert_eq!(result, Some(ServiceResult::Restarted));
        assert!(!record(&app, 1).has_died);
        assert_eq!(app.buttons(), [Button::Back, Button::StopConnecting]);
    }
}

#[test]
fn a_late_exit_after_busy_does_not_end_the_next_run() {
    for is_after_ready in [false, true] {
        let (mut app, _) = writing();
        helper(&mut app, vec![READY, HelperEvent::Busy]);
        assert_eq!(press(&mut app, &[Enter]).len(), 1, "やり直す");
        if is_after_ready {
            helper(&mut app, vec![READY]);
        }
        exits(&mut app, REFUSED_EXIT);
        assert_eq!(app.screen(), ScreenId::Writing);
        let created = device_event(1, DeviceResult::Created);
        let restarted = service(ServiceResult::Restarted);
        helper(&mut app, vec![READY, created, restarted]);
        done(&mut app);
        assert_eq!(app.modals(), [ScreenId::Result]);
        assert!(record(&app, 1).is_written() && !record(&app, 1).has_died);
    }
}

#[test]
fn a_failed_authentication_is_noticed_before_the_late_exit() {
    let (mut app, _) = writing();
    helper(&mut app, vec![READY, HelperEvent::Busy]);
    press(&mut app, &[Enter]);
    app.update(exited(Some(126), false, false));
    assert_eq!(*failure(&app), Failure::AuthCancelled);
    exits(&mut app, REFUSED_EXIT);
    assert_eq!(*failure(&app), Failure::AuthCancelled);
    press(&mut app, &[Enter]);
    helper(&mut app, vec![READY]);
    app.update(exited(Some(137), true, false));
    assert_eq!(app.modals(), [ScreenId::Result]);
    assert!(record(&app, 1).has_died);
}

#[test]
fn the_next_write_waits_for_the_previous_helper() {
    let mut app = at_devices(&[1, 2], &[]);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    assert_eq!(row(&app, 1), RowState::Waiting);
    open(&mut app, 2);
    assert_eq!(app.buttons(), [Button::Back]);
    press(&mut app, &[Right]);
    done(&mut app);
    assert_eq!(app.buttons()[1], Button::WriteAndRestart);
    assert_eq!(layer_focus(&app), 0);
}

// ---- 記録 ----

#[test]
fn results_survive_reading_another_source() {
    let mut app = at_devices(&[1, 2], &[2]);
    approve(&mut app, 2, Button::WriteOnly);
    let written = replaced(2, "d1", ServicesResult::Kept);
    helper(
        &mut app,
        vec![READY, written, service(ServiceResult::Skipped)],
    );
    done(&mut app);
    press(&mut app, &[Esc, Char('o'), Enter, Down]);
    app.update(Event::Paste("/other".into()));
    press(&mut app, &[Enter]);
    app.update(Event::Loaded(Ok(loaded(&[5]))));
    assert_eq!(app.modals(), []);
    assert_eq!(app.focused(), Some(id(5)), "別の場所なら先頭");
    assert_eq!(app.rows(), [id(5), id(2)]);
    open(&mut app, 2);
    assert_eq!(app.name(id(2)), Some("Device 2"));
    let drive = Source::WindowsDrive("/mnt/c".into());
    assert_eq!(record(&app, 2).source, Some(drive));
    assert_eq!(record(&app, 2).undos[0].script, "/b/d1/restore.sh");
    // 鍵がないので、書き直せない。
    assert_eq!(app.buttons(), [Button::Back, Button::RestartNow]);
}

#[test]
fn every_replacement_can_be_undone() {
    let mut app = at_devices(&[1, 2], &[2]);
    for date in ["d1", "d2", "d3"] {
        approve(&mut app, 2, Button::WriteOnly);
        let written = replaced(2, date, ServicesResult::Kept);
        let script = format!("/b/{date}/restore.sh");
        let restore = HelperEvent::Restore { script };
        let skipped = service(ServiceResult::Skipped);
        helper(&mut app, vec![READY, written, skipped, restore]);
        done(&mut app);
    }
    let directories = |app: &App, last| -> Vec<String> {
        let undos = &record(app, last).undos;
        undos.iter().map(|u| u.directory.clone()).collect()
    };
    assert_eq!(directories(&app, 2), ["/b/d1", "/b/d2", "/b/d3"]);
    assert!(!record(&app, 2).was_created_here);

    write_only(&mut app, 1);
    approve(&mut app, 1, Button::WriteOnly);
    let written = replaced(1, "d4", ServicesResult::Kept);
    helper(&mut app, vec![READY, written]);
    assert_eq!(directories(&app, 1), ["/b/d4"]);
    assert!(record(&app, 1).was_created_here, "このアプリが書いた内容");
}

#[test]
fn written_devices_count_as_paired_and_the_restart_stays_needed() {
    let mut app = at_devices(&[1], &[]);
    write_only(&mut app, 1);
    // 再起動するまで、BlueZ には現れない。
    app.update(Event::Bluez(bluez(&[])));
    assert_eq!(app.status(id(1)), LinuxStatus::Paired);
    let effects = approve(&mut app, 1, Button::WriteOnly);
    assert!(matches!(
        &effects[..],
        [Effect::RunHelper { request: Request::Write { devices, .. }, .. }]
            if devices[0].replace
    ));
    // 2 回目に何も書けなくても、1 回目の分の再起動は要る。
    let failed = device_event(1, DeviceResult::Failed);
    helper(
        &mut app,
        vec![READY, failed, service(ServiceResult::Skipped)],
    );
    done(&mut app);
    let expected = [Button::Back, Button::RestartNow, Button::Retry];
    assert_eq!(app.buttons(), expected);
    push(&mut app, Button::RestartNow);
    helper(&mut app, vec![READY, service(ServiceResult::Restarted)]);
    assert_eq!(app.restart_need(id(1)), RestartNeed::NotNeeded);
    assert_eq!(done(&mut app), [connect_to(1, 1)]);
}

#[test]
fn one_name_is_used_everywhere() {
    let mut app = at_devices(&[1], &[]);
    let mut data = loaded(&[1]);
    data.adapters[0].devices[0].name = None;
    press(&mut app, &[Char('o'), Enter, Enter]);
    app.update(Event::Loaded(Ok(data)));
    assert_eq!(app.name(id(1)), None);
    let mut state = bluez(&[1]).unwrap();
    state.devices[0].name = Some("In Linux".into());
    app.update(Event::Bluez(Some(state)));
    assert_eq!(app.name(id(1)), Some("In Linux"));
    write_only(&mut app, 1);
    // 置き換えた後は、BlueZ から名前が消える。
    app.update(Event::Bluez(bluez(&[1])));
    assert_eq!(app.name(id(1)), Some("In Linux"));
    assert_eq!(app.reconnected_name(addr(1)), Some("In Linux"));
    assert_eq!(app.reconnected_name(addr(8)), None);
}

#[test]
fn devices_that_did_not_return_stay_in_the_result_of_their_run() {
    use ReconnectResult::{Connected, Failed, NotFound, Trying};
    let mut app = at_devices(&[1, 2], &[]);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    for (last, result) in [(6, Connected), (7, NotFound), (8, Failed), (5, Trying)] {
        helper(&mut app, vec![reconnect(last, result)]);
    }
    done(&mut app);
    let results = |app: &App, last| -> Vec<_> {
        let reconnect = record(app, last).reconnect.iter();
        reconnect.map(|&(_, result)| result).collect()
    };
    assert_eq!(results(&app, 1), [Connected, NotFound, Failed, Failed]);
    report(&mut app, 1, 1, ConnectState::Connected);
    finished(&mut app, 1);

    // 別のデバイスを処理しても残る。戻ったと分かれば、案内をやめる。
    write(
        &mut app,
        2,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    helper(&mut app, vec![reconnect(7, Connected)]);
    assert_eq!(results(&app, 1), [Connected, Connected, Failed, Failed]);
    let connected = |devices: &[u8]| {
        let mut state = bluez(devices).unwrap();
        state.devices.iter_mut().for_each(|d| d.connected = true);
        Event::Bluez(Some(state))
    };
    app.update(connected(&[8]));
    assert_eq!(results(&app, 1)[2], Failed, "補助コマンドの動作中");
    done(&mut app);
    app.update(connected(&[8]));
    assert_eq!(results(&app, 1)[2], Failed, "接続を試している");
    finished(&mut app, 2);
    app.update(connected(&[8]));
    assert_eq!(results(&app, 1), [Connected, Connected, Connected, Failed]);

    // 同じデバイスをもう一度処理すると、戻っていないものだけを残す。
    approve(&mut app, 1, Button::WriteAndRestart);
    helper(&mut app, vec![READY, device_event(1, DeviceResult::Failed)]);
    assert_eq!(record(&app, 1).reconnect, [(addr(5), Failed)]);
}

// ---- 最初の接続 ----

#[test]
fn connecting_starts_after_done_for_devices_without_services() {
    for (services, is_target) in [
        (ServicesResult::Kept, false),
        (ServicesResult::None, true),
        (ServicesResult::DroppedInvalid, true),
        (ServicesResult::DroppedKind, true),
    ] {
        let mut app = at_devices(&[2], &[2]);
        approve(&mut app, 2, Button::WriteAndRestart);
        let written = replaced(2, "d1", services);
        let restarted = service(ServiceResult::Restarted);
        helper(&mut app, vec![READY, written, restarted]);
        assert_eq!(app.attempted(), None, "done の前には始めない");
        if is_target {
            assert_eq!(app.next_step(id(2)), Some(NextStep::WaitForHelper));
            assert_eq!(done(&mut app), [connect_to(1, 2)]);
            assert_eq!(app.buttons(), [Button::Back, Button::StopConnecting]);
            assert_eq!(app.next_step(id(2)), Some(NextStep::TurnDeviceOn));
        } else {
            assert_eq!(done(&mut app), []);
            assert_eq!(app.next_step(id(2)), Some(NextStep::NoFirstConnect));
            assert_eq!(row(&app, 2), RowState::Done);
        }
    }
}

#[test]
fn connecting_waits_for_a_restart_and_the_power() {
    for result in [
        ServiceResult::Skipped,
        ServiceResult::StopFailed,
        ServiceResult::StartFailed,
    ] {
        let mut app = at_devices(&[1], &[]);
        write(&mut app, 1, Button::WriteAndRestart, result);
        assert_eq!(done(&mut app), [], "{result:?}");
        // 停止に失敗しても、その後の再起動には成功している。
        let can_connect = app.buttons().contains(&Button::ConnectAgain);
        assert_eq!(can_connect, result == ServiceResult::StopFailed);
    }
    let mut app = at_devices(&[1, 2, 3], &[]);
    write_only(&mut app, 2);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    helper(&mut app, vec![power(PowerResult::Timeout)]);
    assert_eq!(app.next_step(id(1)), Some(NextStep::WaitForOwnRun));
    assert_eq!(app.next_step(id(2)), Some(NextStep::WaitForOtherRun(id(1))));
    assert_eq!(done(&mut app), []);
    for last in [1, 2] {
        assert_eq!(app.next_step(id(last)), Some(NextStep::TurnPowerOn));
        assert_eq!(row(&app, last), RowState::Unconnected);
    }
    // どれかを試すと、残りの順番待ちが続く。認証は要らない。
    open(&mut app, 2);
    assert_eq!(push(&mut app, Button::ConnectAgain), [connect_to(1, 2)]);
    assert_eq!(layer_focus(&app), 0, "消えたボタンから［閉じる］に移る");
    assert_eq!(row(&app, 1), RowState::Waiting);
    assert_eq!(finished(&mut app, 1), [connect_to(2, 1)]);
}

/// 「書き込みだけ」にしたデバイスも、再起動が済めば、書いた順に 1 台ずつ接続する。
#[test]
fn devices_written_before_are_connected_one_by_one() {
    let mut app = at_devices(&[1, 2, 3, 4], &[]);
    for last in [3, 1, 4] {
        write_only(&mut app, last);
        assert_eq!(row(&app, last), RowState::NeedsRestart);
    }
    write(
        &mut app,
        2,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    assert_eq!(row(&app, 3), RowState::Waiting);
    assert!(record(&app, 3).was_restarted_later);
    assert!(!record(&app, 2).was_restarted_later);
    // 補助コマンドがつないだものは、もう試さない。
    helper(&mut app, vec![reconnect(4, ReconnectResult::Connected)]);
    assert_eq!(row(&app, 4), RowState::Done);
    assert_eq!(done(&mut app), [connect_to(1, 2)]);
    assert_eq!(app.next_step(id(3)), Some(NextStep::WaitInLine(id(2))));
    // モーダルを閉じても、別の場所を読み込んでも続く。
    press(&mut app, &[Esc, Char('o'), Enter, Enter]);
    app.update(Event::Loaded(Ok(loaded(&[5]))));
    report(&mut app, 1, 2, ConnectState::Failed);
    assert_eq!(finished(&mut app, 1), [connect_to(2, 3)], "失敗しても次へ");
    report(&mut app, 2, 3, ConnectState::Connected);
    assert_eq!(finished(&mut app, 2), [connect_to(3, 1)]);
    assert_eq!(app.modals(), []);
    assert_eq!(finished(&mut app, 3), []);
}

#[test]
fn stopping_also_cancels_the_line() {
    let mut app = at_devices(&[1, 2, 3], &[]);
    write_only(&mut app, 2);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    done(&mut app);
    let effects = push(&mut app, Button::StopConnecting);
    assert_eq!(effects, [Effect::StopConnecting]);
    assert_eq!(finished(&mut app, 1), []);
    for last in [1, 2] {
        assert_eq!(row(&app, last), RowState::Unconnected);
        assert_eq!(app.next_step(id(last)), Some(NextStep::ConnectAgain));
    }
    // 次に再起動が成功したとき、まだ試していないものだけが入り直す。
    write(
        &mut app,
        3,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    assert_eq!(app.queue, [id(3), id(2)]);
}

#[test]
fn connecting_again_goes_before_the_line() {
    let mut app = at_devices(&[1, 2, 3], &[]);
    write_only(&mut app, 2);
    write_only(&mut app, 3);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    done(&mut app);
    report(&mut app, 1, 1, ConnectState::Connecting);
    open(&mut app, 3);
    let expected = [Button::Back, Button::ConnectAgain, Button::WriteAgain];
    assert_eq!(app.buttons(), expected);
    assert_eq!(push(&mut app, Button::ConnectAgain), [connect_to(2, 3)]);
    assert_eq!(row(&app, 1), RowState::Unconnected);
    assert_eq!(row(&app, 2), RowState::Waiting);
    // 中止の直後に、先のデバイスがつながっていたと分かった。
    report(&mut app, 1, 1, ConnectState::Connecting);
    assert_eq!(row(&app, 1), RowState::Unconnected);
    report(&mut app, 1, 1, ConnectState::Connected);
    assert_eq!(row(&app, 1), RowState::Done);
    assert_eq!(finished(&mut app, 1), [], "中止した試行の終わり");
    assert_eq!(finished(&mut app, 2), [connect_to(3, 2)]);
}

#[test]
fn connecting_again_after_stopping_does_not_continue_the_line() {
    let mut app = at_devices(&[1, 2], &[]);
    write_only(&mut app, 2);
    write(
        &mut app,
        1,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    assert_eq!(done(&mut app), [connect_to(1, 1)]);
    push(&mut app, Button::StopConnecting);
    assert_eq!(push(&mut app, Button::ConnectAgain), [connect_to(2, 1)]);
    assert_eq!(row(&app, 2), RowState::Unconnected);
    assert_eq!(finished(&mut app, 2), []);
}

#[test]
fn connecting_another_device_interrupts_the_attempt() {
    let mut app = at_devices(&[1, 2], &[]);
    write_only(&mut app, 2);
    let (button, restarted) = (Button::WriteAndRestart, ServiceResult::Restarted);
    write(&mut app, 1, button, restarted);
    assert_eq!(done(&mut app), [connect_to(1, 1)]);
    report(&mut app, 1, 1, ConnectState::Connecting);
    open(&mut app, 2);
    assert_eq!(push(&mut app, Button::ConnectAgain), [connect_to(2, 2)]);
    assert_eq!(record(&app, 1).connect, ConnectState::Waiting);
    assert!(record(&app, 1).is_interrupted);
    assert_eq!(app.next_step(id(1)), Some(NextStep::ConnectAgain));
}

/// 電源の時間切れは、次の再起動の結果が届くまでのもの。
#[test]
fn a_later_restart_forgets_the_lost_power() {
    let mut app = at_devices(&[1, 2], &[]);
    let (button, restarted) = (Button::WriteAndRestart, ServiceResult::Restarted);
    write(&mut app, 1, button, restarted);
    helper(&mut app, vec![power(PowerResult::Timeout)]);
    assert_eq!(done(&mut app), []);
    write(&mut app, 2, button, restarted);
    assert!(!app.records.is_power_lost());
    helper(&mut app, vec![power(PowerResult::Ok)]);
    assert_eq!(done(&mut app), [connect_to(1, 2)]);
    assert_eq!(finished(&mut app, 1), [connect_to(2, 1)]);
}

#[test]
fn a_connection_is_not_trusted_while_the_service_is_down() {
    let mut app = connecting();
    report(&mut app, 1, 1, ConnectState::Failed);
    finished(&mut app, 1);
    let button = Button::WriteAndRestart;
    write(&mut app, 2, button, ServiceResult::StartFailed);
    done(&mut app);
    // 止める前に頼んだ問い合わせの答えが、遅れて届いた。
    let mut state = bluez(&[1]).unwrap();
    state.devices[0].connected = true;
    app.update(Event::Bluez(Some(state)));
    assert_eq!(record(&app, 1).connect, ConnectState::Failed);
}

/// 新しい設定で書けたかもしれないので、前の設定での「接続済み」は当てはまらない。
#[test]
fn a_sudden_end_forgets_the_earlier_connection() {
    let mut app = at_devices(&[1], &[]);
    app.env.systemd = false;
    write_only(&mut app, 1);
    open(&mut app, 1);
    push(&mut app, Button::ConnectAgain);
    report(&mut app, 1, 1, ConnectState::Connected);
    finished(&mut app, 1);
    assert_eq!(app.restart_need(id(1)), RestartNeed::NotNeeded);
    approve(&mut app, 1, Button::WriteOnly);
    let name = StageName::Writing;
    helper(&mut app, vec![READY, HelperEvent::Stage { name }]);
    app.update(exited(Some(137), true, false));
    assert_eq!(app.restart_need(id(1)), RestartNeed::Needed);
    assert_eq!(app.next_step(id(1)), Some(NextStep::Restart));
    assert_eq!(press(&mut app, &[Char('q')]), []);
    assert_eq!(app.notice, Some(Notice::QuitPending));
}

#[test]
fn progress_from_an_older_session_is_ignored() {
    let mut app = connecting();
    report(&mut app, 1, 1, ConnectState::Connecting);
    push(&mut app, Button::StopConnecting);
    assert_eq!(record(&app, 1).connect, ConnectState::Waiting);
    assert_eq!(push(&mut app, Button::ConnectAgain), [connect_to(2, 1)]);
    report(&mut app, 1, 1, ConnectState::Connected);
    finished(&mut app, 1);
    assert_eq!(record(&app, 1).connect, ConnectState::Waiting);
    assert_eq!(app.attempted(), Some(id(1)));
    report(&mut app, 2, 1, ConnectState::Unavailable);
    finished(&mut app, 2);
    assert_eq!(app.next_step(id(1)), Some(NextStep::ConnectManually));

    // 書き直した後に、前の設定での結果が届いた。
    let mut app = connecting();
    push(&mut app, Button::StopConnecting);
    write(&mut app, 1, Button::WriteOnly, ServiceResult::Skipped);
    report(&mut app, 1, 1, ConnectState::Connected);
    assert_eq!(record(&app, 1).connect, ConnectState::Waiting);
}

#[test]
fn writing_stops_connecting_first() {
    let mut app = connecting();
    press(&mut app, &[Esc]);
    assert_eq!(app.attempted(), Some(id(1)), "閉じても続ける");
    open(&mut app, 1);
    assert_eq!(app.modals(), [ScreenId::Result]);
    let effects = approve(&mut app, 2, Button::WriteAndRestart);
    assert!(matches!(
        effects[..],
        [Effect::StopConnecting, Effect::RunHelper { .. }]
    ));
    assert_eq!(row(&app, 1), RowState::Unconnected);
    // 認証を取り消しても、自動では再開しない。
    app.update(exited(Some(126), false, false));
    assert_eq!(app.attempted(), None);
    open(&mut app, 1);
    let expected = [Button::Back, Button::ConnectAgain, Button::WriteAgain];
    assert_eq!(app.buttons(), expected);
    // 中止されたデバイスは、次の再起動の後も、自動では始めない。
    write(
        &mut app,
        2,
        Button::WriteAndRestart,
        ServiceResult::Restarted,
    );
    assert_eq!(app.queue, [id(2)]);

    // 再起動だけでも同じ。
    let mut app = connecting();
    write_only(&mut app, 2);
    open(&mut app, 1);
    assert_eq!(push(&mut app, Button::ConnectAgain), [connect_to(2, 1)]);
    open(&mut app, 2);
    let effects = push(&mut app, Button::RestartNow);
    assert_eq!(effects[0], Effect::StopConnecting);
}

#[test]
fn a_connection_made_elsewhere_counts_when_it_can_be_trusted() {
    let connected = || {
        let mut state = bluez(&[1]).unwrap();
        state.devices[0].connected = true;
        Event::Bluez(Some(state))
    };
    let state = |app: &App| record(app, 1).connect;
    let mut app = at_devices(&[1], &[]);
    write_only(&mut app, 1);
    app.update(connected());
    assert_eq!(state(&app), ConnectState::Waiting, "再起動がまだ必要");

    let mut app = connecting();
    app.update(connected());
    assert_eq!(state(&app), ConnectState::Waiting, "接続を試している");
    push(&mut app, Button::StopConnecting);
    app.update(connected());
    assert_eq!(state(&app), ConnectState::Waiting, "途中でやめた");
    push(&mut app, Button::ConnectAgain);
    for (session, before, after) in [
        (2, ConnectState::KeyRejected, ConnectState::KeyRejected),
        (3, ConnectState::Failed, ConnectState::Connected),
    ] {
        report(&mut app, session, 1, before);
        finished(&mut app, session);
        app.update(connected());
        assert_eq!(state(&app), after);
        if !after.is_done() {
            push(&mut app, Button::ConnectAgain);
        }
    }
}

#[test]
fn without_systemd_connecting_is_offered_after_a_manual_restart() {
    let mut app = at_devices(&[1, 2, 3], &[]);
    app.env.systemd = false;
    for last in [1, 2, 3] {
        write_only(&mut app, last);
    }
    open(&mut app, 2);
    assert_eq!(app.next_step(id(2)), Some(NextStep::Restart));
    let expected = [Button::Back, Button::ConnectAgain, Button::WriteAgain];
    assert_eq!(app.buttons(), expected);
    assert_eq!(push(&mut app, Button::ConnectAgain), [connect_to(1, 2)]);
    assert_eq!(app.restart_need(id(2)), RestartNeed::Unknown);
    // つながったのだから、それまでに書いた設定は読まれている。後に書いたものは分からない。
    report(&mut app, 1, 2, ConnectState::Connected);
    assert_eq!(app.restart_need(id(1)), RestartNeed::NotNeeded);
    assert_eq!(app.restart_need(id(3)), RestartNeed::Needed);
    assert_eq!(finished(&mut app, 1), [connect_to(2, 1)]);
}

#[test]
fn stopping_keeps_the_results_that_are_settled() {
    use ConnectState::*;
    for (state, expected) in [
        (Waiting, Waiting),
        (Connecting, Waiting),
        (Failed, Waiting),
        (KeyRejected, KeyRejected),
        (NotFound, NotFound),
        (PowerOff, PowerOff),
        (Unavailable, Unavailable),
    ] {
        let mut app = connecting();
        report(&mut app, 1, 1, state);
        push(&mut app, Button::StopConnecting);
        assert_eq!(record(&app, 1).connect, expected);
        push(&mut app, Button::ConnectAgain);
        assert_eq!(record(&app, 1).connect, Waiting);
    }
}

#[test]
fn there_is_one_primary_button_and_the_focus_follows_its_button() {
    let mut app = connecting();
    finished(&mut app, 1);
    let primary = |app: &App| -> Vec<Button> {
        let buttons = app.buttons().into_iter();
        buttons
            .filter(|&b| app.button_role(b) == Role::Primary)
            .collect()
    };
    assert_eq!(primary(&app), [Button::ConnectAgain]);
    press(&mut app, &[Right, Right]);
    // 取得手順を開いている間に、左のボタンが消えた。
    press(&mut app, &[Char('?')]);
    let mut state = bluez(&[1]).unwrap();
    state.devices[0].connected = true;
    app.update(Event::Bluez(Some(state)));
    press(&mut app, &[Char('?')]);
    assert_eq!(app.buttons(), [Button::Back, Button::WriteAgain]);
    assert_eq!(layer_focus(&app), 1);
    assert_eq!(primary(&app), []);

    // 下に重なっている結果でも同じ。
    let mut app = at_devices(&[1, 2], &[]);
    write_only(&mut app, 1);
    let failed = device_event(1, DeviceResult::Failed);
    approve(&mut app, 1, Button::WriteOnly);
    helper(
        &mut app,
        vec![READY, failed, service(ServiceResult::Skipped)],
    );
    done(&mut app);
    assert_eq!(primary(&app), [Button::RestartNow]);
}

#[test]
fn quitting_needs_a_second_press_while_something_is_left() {
    let q = Char('q');
    let unfinished = || {
        let mut app = at_devices(&[1, 2], &[]);
        write_only(&mut app, 1);
        app
    };
    for path in [
        &[][..],
        &[Home, Enter],
        &[Down, Enter],
        &[Char('?')],
        &[Char('o')],
        &[Char('o'), Enter],
        &[Char('o'), Enter, Enter],
    ] {
        let mut app = unfinished();
        press(&mut app, path);
        let modals = app.modals();
        assert_eq!(press(&mut app, &[q]), [], "{modals:?}");
        assert_eq!(app.notice, Some(Notice::QuitPending));
        assert_eq!(app.modals(), modals);
        // ほかのキーで取り消す。
        press(&mut app, &[KeyCode::PageUp]);
        assert_eq!(app.notice, None);
        assert_eq!(press(&mut app, &[q]), []);
        assert_eq!(press(&mut app, &[q]), [Effect::Quit], "{modals:?}");
    }
    let ctrl_c = KeyEvent::new(Char('c'), KeyModifiers::CONTROL);
    assert_eq!(unfinished().update(Event::Key(ctrl_c)), [Effect::Quit]);

    // すべて済めば、1 回で終了する。
    let mut app = connecting();
    assert_eq!(press(&mut app, &[q]), []);
    report(&mut app, 1, 1, ConnectState::Connected);
    finished(&mut app, 1);
    press(&mut app, &[Esc]);
    assert_eq!(press(&mut app, &[q]), [Effect::Quit]);
}

// ---- 読み込み ----

#[test]
fn reading_again_keeps_the_focus() {
    let mut app = at_devices(&[1, 2, 3], &[]);
    for (devices, expected) in [(&[1, 2, 4][..], 2), (&[4, 5], 4)] {
        focus(&mut app, 2);
        press(&mut app, &[Char('o'), Enter, Enter]);
        let effects = app.update(Event::Loaded(Ok(loaded(devices))));
        assert_eq!(effects, [Effect::QueryBluez]);
        assert_eq!(app.focused(), Some(id(expected)));
    }
}

#[test]
fn a_failed_load_keeps_the_list() {
    let mut app = at_devices(&[1, 2], &[]);
    focus(&mut app, 2);
    press(&mut app, &[Char('o'), Enter, Enter, Char('?')]);
    app.update(Event::Loaded(Err(LoadError::Corrupt)));
    let expected = [ScreenId::Source, ScreenId::Location, ScreenId::Error];
    assert_eq!(app.modals()[..3], expected);
    assert_eq!(app.screen(), ScreenId::Guide, "取得手順は開いたまま");
    press(&mut app, &[Esc]);
    assert_eq!(press(&mut app, &[Enter]).len(), 1, "やり直す");
    assert_eq!(app.screen(), ScreenId::Loading);
    app.update(Event::Loaded(Err(LoadError::Corrupt)));
    press(&mut app, &[Esc, Esc, Esc]);
    assert_eq!(app.modals(), []);
    assert_eq!(app.focused(), Some(id(2)));
}

#[test]
fn an_abandoned_load_is_ignored() {
    let mut app = app_with(vec![]);
    press(&mut app, &[Enter, Enter, Esc]);
    assert_eq!(app.screen(), ScreenId::Location);
    press(&mut app, &[Enter]);
    app.update(Event::Loaded(Err(LoadError::Corrupt)));
    assert_eq!(app.screen(), ScreenId::Loading);
    app.update(Event::Loaded(Ok(loaded(&[1]))));
    assert_eq!(app.screen(), ScreenId::Devices);
}

#[test]
fn a_stale_source_changes_the_list_only_when_accepted() {
    let mut app = at_devices(&[1], &[]);
    let mut stale = loaded(&[2]);
    stale.stale = vec![StaleReason::Hibernated];
    press(&mut app, &[Char('o'), Enter, Enter]);
    assert_eq!(app.update(Event::Loaded(Ok(stale.clone()))), []);
    let expected = [ScreenId::Source, ScreenId::Location, ScreenId::Stale];
    assert_eq!(app.modals(), expected);
    assert_eq!(app.rows(), [id(1)]);
    press(&mut app, &[Enter]);
    assert_eq!(app.screen(), ScreenId::Location, "初期選択は、続けない側");
    assert_eq!(app.rows(), [id(1)]);
    press(&mut app, &[Enter]);
    app.update(Event::Loaded(Ok(stale)));
    let effects = push(&mut app, Button::Continue);
    assert_eq!(effects, [Effect::QueryBluez]);
    assert_eq!(app.modals(), []);
    assert_eq!(app.rows(), [id(2)]);
}

#[test]
fn the_guide_and_a_small_terminal_keep_everything() {
    let mut app = app_with(vec![]);
    press(&mut app, &[Enter, Down]);
    press(&mut app, &[Char('a'), Char('q'), Char(' ')]);
    assert_eq!(app.location().input, "aq ");
    press(&mut app, &[Char('?')]);
    assert_eq!(app.screen(), ScreenId::Guide);
    app.update(Event::Resize(79, 24));
    assert_eq!(app.screen(), ScreenId::TooSmall);
    press(&mut app, &[Enter, Esc]);
    app.update(Event::Resize(120, 40));
    assert_eq!(app.screen(), ScreenId::Guide);
    press(&mut app, &[Esc]);
    assert_eq!(app.screen(), ScreenId::Location);
    assert_eq!(app.location().input, "aq ");
    assert!(app.is_input_focused());
}

#[test]
fn the_input_is_edited_by_character() {
    let mut app = app_with(vec![]);
    press(&mut app, &[Enter, Down]);
    app.update(Event::Paste("/あい\r\n".into()));
    press(&mut app, &[KeyCode::Left, KeyCode::Backspace]);
    assert_eq!(app.location().input, "/い");
    press(&mut app, &[KeyCode::Char('う'), KeyCode::Delete]);
    assert_eq!(app.location().input, "/う");
    press(&mut app, &[KeyCode::Home, KeyCode::Delete, KeyCode::Delete]);
    assert!(press(&mut app, &[Enter]).is_empty());
    assert!(app.location().is_empty_error);
}

fn drives(app: &mut App, paths: &[&str]) {
    let effects = app.update(Event::Drives(paths.iter().map(PathBuf::from).collect()));
    assert_eq!(effects, []);
}

/// 候補が変わっても、選んでいたものを保つ。
#[test]
fn the_focus_follows_its_drive() {
    for (before, downs, after, expected) in [
        // 同じパスに保つ。
        (&["/a", "/b"][..], 1, &["/b", "/c"][..], Some("/b")),
        (&["/b"], 0, &["/a", "/b"], Some("/b")),
        // なくなれば入力欄。直後の Enter で、選んだものと違う候補を読み込ませない。
        (&["/a", "/b"], 1, &["/a", "/c"], None),
        (&["/a", "/b"], 1, &["/c"], None),
        (&["/a"], 0, &[], None),
        // 入力欄のまま。
        (&["/a"], 1, &["/a", "/b"], None),
        (&["/a", "/b"], 2, &["/b"], None),
        (&["/a"], 1, &[], None),
        // 候補が 0 件で入力欄が空なら、選ぶ余地がなかった。
        (&[], 0, &["/a", "/b"], Some("/a")),
        (&[], 0, &[], None),
    ] {
        // 起動したときと同じく、候補のない状態から始める。
        let mut app = app_with(vec![]);
        app.env.drives.clear();
        drives(&mut app, before);
        press(&mut app, &[Enter]);
        press(&mut app, &[Down].repeat(downs));
        drives(&mut app, after);
        let focused = app.drives().get(app.location().focus);
        assert_eq!(
            focused.map(PathBuf::as_path),
            expected.map(std::path::Path::new),
            "{before:?} {downs} {after:?}"
        );
        assert_eq!(app.is_input_focused(), expected.is_none());
        assert!(app.location().focus <= after.len());
    }
}

#[test]
fn a_search_lasts_from_the_request_to_the_next_result() {
    let mut app = app_with(vec![]);
    assert!(!app.is_finding_drives);
    for paths in [&[][..], &["/a"]] {
        assert_eq!(press(&mut app, &[Enter]), [Effect::FindDrives]);
        assert!(app.is_finding_drives);
        press(&mut app, &[Down]);
        assert!(app.is_finding_drives);
        // ほかの画面に移っても、結果を待っている。
        press(&mut app, &[Esc]);
        assert!(app.is_finding_drives);
        drives(&mut app, paths);
        assert!(!app.is_finding_drives, "{paths:?}");
    }
    // 候補のない方法では調べない。
    press(&mut app, &[Down, Enter]);
    assert!(!app.is_finding_drives);
}

#[test]
fn the_input_stays_while_the_drives_change() {
    let mut app = app_with(vec![]);
    drives(&mut app, &[]);
    press(&mut app, &[Enter]);
    app.update(Event::Paste("/あい".into()));
    press(&mut app, &[KeyCode::Left]);
    for paths in [&["/a", "/b"][..], &["/b"], &[]] {
        drives(&mut app, paths);
        assert!(app.is_input_focused(), "{paths:?}");
        assert_eq!(app.location().input, "/あい");
        assert_eq!(app.location().cursor, 2);
    }
    press(&mut app, &[KeyCode::Char('x')]);
    assert_eq!(app.location().input, "/あxい");

    // ほかの方法を選んでいる間に届いても、その方法の入力には触れない。
    press(&mut app, &[Esc, Down, Enter]);
    app.update(Event::Paste("/hive".into()));
    drives(&mut app, &["/a"]);
    assert!(app.is_input_focused());
    assert_eq!(app.location().input, "/hive");
}

#[test]
fn a_found_drive_replaces_the_request_to_enter_a_location() {
    let mut app = app_with(vec![]);
    drives(&mut app, &[]);
    press(&mut app, &[Enter]);
    assert!(press(&mut app, &[Enter]).is_empty());
    assert!(app.location().is_empty_error);
    drives(&mut app, &[]);
    assert!(app.location().is_empty_error, "候補がないまま");
    drives(&mut app, &["/a"]);
    assert!(!app.location().is_empty_error);
    assert_eq!(
        press(&mut app, &[Enter]),
        [Effect::Load(Source::WindowsDrive("/a".into()))]
    );
}

#[test]
fn drives_are_looked_for_whenever_the_location_appears() {
    const GUIDE: KeyCode = KeyCode::Char('?');
    let find = [Effect::FindDrives];
    let mut app = app_with(vec![]);
    assert_eq!(press(&mut app, &[Enter]), find, "入手方法から");
    for event in [
        Event::Tick,
        Event::Key(Down.into()),
        Event::Paste("/".into()),
    ] {
        assert_eq!(app.update(event), []);
    }
    assert_eq!(press(&mut app, &[GUIDE]), []);
    assert_eq!(press(&mut app, &[GUIDE]), find, "取得手順から");
    press(&mut app, &[Enter]);
    assert_eq!(press(&mut app, &[Esc]), find, "読み込みの取り消し");
    press(&mut app, &[Enter]);
    app.update(Event::Loaded(Err(LoadError::Corrupt)));
    app.update(Event::Loaded(Err(LoadError::Corrupt)));
    assert_eq!(app.screen(), ScreenId::Error);
    assert_eq!(press(&mut app, &[Esc]), find, "エラーから");
    assert_eq!(press(&mut app, &[Esc]), []);
    // ほかの方法に候補はない。
    assert_eq!(press(&mut app, &[Down, Enter]), []);
    let mut app = at_devices(&[1], &[]);
    assert_eq!(press(&mut app, &[Char('o'), Enter]), find, "メイン画面から");
}
