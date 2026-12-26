//! AC-17、AC-18: 結果と確認の画面で、80×24 の 1 画面目に出るもの（QA 所有）。
//! 期待値は設計書 §6 と、§8 の「1 画面目に出る条件」による。スクロールしない状態で確かめる。

mod acceptance_connect_support;
mod acceptance_support;

use std::path::PathBuf;

use acceptance_connect_support::*;
use acceptance_support::*;
use ratatui::style::Color;
use unicode_width::UnicodeWidthStr;

const TIMES: [&str; 2] = ["20261226T000000Z", "20261226T010000Z"];

// ---- 台数と名前を変えたデータ ----

/// 台数の表示と紛れないよう、名前には数字を使わない。
fn letters(index: usize) -> String {
    let letter = |n: usize| char::from(b'A' + u8::try_from(n).unwrap());
    format!("{}{}", letter(index / 26), letter(index % 26))
}

fn short_name(index: usize) -> String {
    format!("Unit{}", letters(index))
}

/// 40 桁を超える名前。見分けの付く部分は先頭に置く。
fn long_name(index: usize) -> String {
    format!(
        "機器{}とても長い名前のワイヤレスキーボードとマウスの組み合わせ",
        letters(index)
    )
}

fn same_name(_: usize) -> String {
    "Example".to_owned()
}

type Naming = fn(usize) -> String;
const NAMINGS: [Naming; 2] = [short_name, long_name];
const COUNTS: [usize; 3] = [1, 3, 50];

/// `count` 台のレジストリ。
fn registry(count: usize, naming: Naming) -> FakeRegistry {
    let mut registry = FakeRegistry::many();
    let mut rest = count;
    let mut names = Vec::new();
    for adapter in &mut registry.adapters {
        adapter.classic.truncate(rest);
        rest -= adapter.classic.len();
        adapter.le.truncate(rest);
        rest -= adapter.le.len();
        let classic = adapter.classic.iter().map(|(address, _)| *address);
        for address in classic.chain(adapter.le.iter().map(|le| le.address)) {
            names.push((address, naming(names.len())));
        }
    }
    assert_eq!(rest, 0);
    registry
        .adapters
        .retain(|a| !a.classic.is_empty() || !a.le.is_empty());
    registry.names = names;
    registry
}

/// デバイスと名前。一覧と同じ順。
fn devices(registry: &FakeRegistry) -> Vec<(Id, String)> {
    let mut devices = Vec::new();
    for adapter in &registry.adapters {
        let classic = adapter.classic.iter().map(|(address, _)| *address);
        for address in classic.chain(adapter.le.iter().map(|le| le.address)) {
            let (_, name) = registry
                .names
                .iter()
                .find(|(a, _)| *a == address)
                .expect("名前がある");
            let id = (colon(adapter.address), colon(address));
            devices.push((id, name.clone()));
        }
    }
    devices.sort();
    devices
}

/// 全アダプターがあり、先頭の `paired` 台だけが登録済みの状態。
fn bluez_of(devices: &[(Id, String)], paired: usize) -> BluezState {
    let mut adapters: Vec<&String> = devices.iter().map(|((adapter, _), _)| adapter).collect();
    adapters.dedup();
    let path = |adapter: &String| {
        let index = adapters.iter().position(|a| *a == adapter).unwrap();
        format!("/org/bluez/hci{index}")
    };
    BluezState {
        adapters: adapters
            .iter()
            .map(|adapter| BluezAdapter {
                address: addr(adapter),
                path: path(adapter),
                powered: true,
            })
            .collect(),
        devices: devices[..paired]
            .iter()
            .map(|((adapter, device), _)| BluezDevice {
                adapter: addr(adapter),
                address: addr(device),
                name: None,
                paired: true,
                connected: false,
                path: format!("{}/dev_{}", path(adapter), device.replace(':', "_")),
            })
            .collect(),
    }
}

// ---- 画面までの操作 ----

fn environment_with(elevator: Elevator, untrusted_helper: Option<PathBuf>) -> Environment {
    let mut env = environment(vec![elevator]);
    env.untrusted_helper = untrusted_helper;
    env
}

fn start(lang: Lang, color: ColorMode, env: Environment) -> App {
    let sandbox = matches!(env.elevators[0], Elevator::Sandbox);
    let config = Config {
        lang,
        color,
        sandbox,
    };
    App::new(config, env)
}

/// 全台を選んで確認画面へ進む。
#[track_caller]
fn confirm_all(app: &mut App, count: usize) {
    assert!(matches!(app.screen(), ScreenId::Devices));
    to_top(app);
    for _ in 0..200 {
        let before = app.selected().len();
        if before == count {
            break;
        }
        press(app, KeyCode::Char(' '));
        if app.selected().len() < before {
            press(app, KeyCode::Char(' '));
        }
        press(app, KeyCode::Down);
    }
    assert_eq!(app.selected().len(), count);
    press(app, KeyCode::Enter);
    assert!(matches!(app.screen(), ScreenId::Confirm));
}

/// 結果画面の「今すること」が変わる場面（設計書 §6 の表）。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scene {
    WriteOnly,
    /// systemd でない環境で、書き込みだけを行った後。
    WithoutSystemd,
    StartFailed,
    PowerOff,
    Soon,
    Connecting,
    Unavailable,
    Pending,
    /// 鍵の拒否だけ。
    KeyRejected,
    /// 「Linux から見えません」だけ。
    NotFound,
    /// 1 台目が鍵の拒否、残りが「見えません」。
    RejectedAndNotFound,
    Done,
    /// systemd でない環境で一度試し、つながらなかった後。
    PendingWithoutSystemd,
    /// systemd でない環境で一度試し、全台が済んだ後。
    DoneWithoutSystemd,
}

const SCENES: [Scene; 12] = [
    Scene::WriteOnly,
    Scene::WithoutSystemd,
    Scene::StartFailed,
    Scene::PowerOff,
    Scene::Soon,
    Scene::Connecting,
    Scene::Unavailable,
    Scene::Pending,
    Scene::KeyRejected,
    Scene::NotFound,
    Scene::RejectedAndNotFound,
    Scene::Done,
];

/// 戻すコマンドが 1 画面目に出る前提（設計書 §8）に当たらない場面。
const TRIED_WITHOUT_SYSTEMD: [Scene; 2] = [Scene::PendingWithoutSystemd, Scene::DoneWithoutSystemd];

fn all_scenes() -> impl Iterator<Item = Scene> {
    SCENES.into_iter().chain(TRIED_WITHOUT_SYSTEMD)
}

impl Scene {
    /// 全体が 1 画面目に出るべき文。
    fn actions(self) -> Vec<TextId> {
        match self {
            Self::WriteOnly | Self::StartFailed => {
                vec![TextId::FirstConnectAfterRestart, TextId::RestartToConnect]
            }
            Self::WithoutSystemd => vec![
                TextId::FirstConnectAfterRestart,
                TextId::RestartManuallyToConnect,
            ],
            Self::PowerOff => vec![TextId::FirstConnectPowerOff],
            Self::Soon => vec![TextId::FirstConnectSoon],
            Self::Connecting => vec![TextId::FirstConnect],
            Self::Unavailable => vec![TextId::FirstConnectManually],
            Self::Pending | Self::PendingWithoutSystemd => {
                vec![TextId::FirstConnectPending, TextId::FirstConnectHelp]
            }
            Self::KeyRejected => {
                vec![TextId::FirstConnectKeyRejected, TextId::KeyRejectedHelp]
            }
            Self::NotFound => vec![TextId::FirstConnectNotFound],
            Self::RejectedAndNotFound => vec![
                TextId::FirstConnectKeyRejected,
                TextId::KeyRejectedHelp,
                TextId::FirstConnectNotFound,
            ],
            Self::Done | Self::DoneWithoutSystemd => vec![TextId::FirstConnectDone],
        }
    }

    fn has_systemd(self) -> bool {
        self != Self::WithoutSystemd && !TRIED_WITHOUT_SYSTEMD.contains(&self)
    }

    fn environment(self, elevator: Elevator) -> Environment {
        let mut env = environment_with(elevator, None);
        env.systemd = self.has_systemd();
        env
    }

    /// 再起動をアプリに任せず、書き込みだけを行う。
    fn writes_only(self) -> bool {
        self == Self::WriteOnly || !self.has_systemd()
    }

    /// 接続の対象が `targets` 台のときに作れるか。
    fn is_possible_with(self, targets: usize) -> bool {
        self != Self::RejectedAndNotFound || targets >= 2
    }

    /// 接続を終えるとき、`index` 台目がなる状態。終えない場面では `None`。
    fn outcome(self, index: usize) -> Option<ConnectState> {
        match self {
            Self::Unavailable => Some(ConnectState::Unavailable),
            Self::Pending | Self::PendingWithoutSystemd => Some(ConnectState::Failed),
            Self::KeyRejected => Some(ConnectState::KeyRejected),
            Self::NotFound => Some(ConnectState::NotFound),
            Self::RejectedAndNotFound if index == 0 => Some(ConnectState::KeyRejected),
            Self::RejectedAndNotFound => Some(ConnectState::NotFound),
            Self::Done | Self::DoneWithoutSystemd => Some(ConnectState::Connected),
            Self::WriteOnly
            | Self::WithoutSystemd
            | Self::StartFailed
            | Self::PowerOff
            | Self::Soon
            | Self::Connecting => None,
        }
    }
}

/// 確認画面から書き込み、`scene` まで進める。`results` は書き込みの結果、`targets` は接続の対象。
fn play(app: &mut App, lang: Lang, scene: Scene, results: Vec<Value>, targets: &[&Id]) {
    let button = if scene.writes_only() {
        TextId::WriteOnly
    } else {
        TextId::WriteAndRestart
    };
    start_writing(app, lang, button);
    send(app, results);
    match scene {
        _ if scene.writes_only() => send(app, vec![service("skipped")]),
        Scene::StartFailed => send(app, vec![service("start_failed")]),
        Scene::PowerOff => send(app, vec![service("restarted"), power("timeout")]),
        _ => send(app, vec![service("restarted"), power("ok")]),
    };
    if scene == Scene::Soon {
        return;
    }
    let mut effects = complete(app);
    if TRIED_WITHOUT_SYSTEMD.contains(&scene) {
        // 手動で再起動したつもりで
        effects = push_button(app, lang, TextId::ConnectAgain);
    }
    if scene == Scene::Connecting {
        let (session, _) = connection(&effects).expect("接続が始まらない");
        report(app, session, targets[0], ConnectState::Connecting);
        return;
    }
    if scene.outcome(0).is_none() {
        return;
    }
    let (session, _) = connection(&effects).expect("接続が始まらない");
    for (index, target) in targets.iter().enumerate() {
        report(app, session, target, scene.outcome(index).unwrap());
    }
    finish_connecting(app, session);
}

/// `count` 台のうち末尾の `failures` 台の書き込みに失敗し、残りを新しく登録した結果画面。
fn result(
    lang: Lang,
    color: ColorMode,
    scene: Scene,
    count: usize,
    failures: usize,
    naming: Naming,
) -> (App, Vec<(Id, String)>) {
    let registry = registry(count, naming);
    let devices = devices(&registry);
    let mut app = start(lang, color, scene.environment(Elevator::Sandbox));
    to_devices(&mut app, &registry, Some(bluez_of(&devices, 0)));
    confirm_all(&mut app, count);
    let (written, unwritten) = devices.split_at(count - failures);
    let mut results: Vec<Value> = written.iter().map(|(id, _)| created(id)).collect();
    results.extend(unwritten.iter().map(|(id, _)| failed(id)));
    let targets: Vec<&Id> = written.iter().map(|(id, _)| id).collect();
    play(&mut app, lang, scene, results, &targets);
    assert!(matches!(app.screen(), ScreenId::Result));
    (app, devices)
}

#[track_caller]
fn assert_on_page(app: &mut App, lang: Lang, ids: Vec<TextId>, label: &str) {
    let lines = lines(app, 80, 24);
    let page = joined(&lines);
    for id in ids {
        let template = text(lang, id);
        assert!(
            contains_text(&page, template),
            "{label}: 1 画面目に「{template}」の全体がない\n{}",
            lines.join("\n")
        );
    }
}

// ---- 結果画面 ----

// T-1741
#[test]
fn what_to_do_now_is_always_on_the_first_page() {
    for lang in LANGS {
        for scene in all_scenes() {
            for naming in NAMINGS {
                for (count, failures) in [(1, 0), (3, 0), (3, 2), (50, 0), (50, 1), (50, 49)] {
                    if !scene.is_possible_with(count - failures) {
                        continue;
                    }
                    let (mut app, devices) =
                        result(lang, ColorMode::Ansi16, scene, count, failures, naming);
                    let label = format!("{scene:?} {count} 台（失敗 {failures}）");
                    assert_on_page(&mut app, lang, scene.actions(), &label);
                    if scene == Scene::Connecting {
                        // 1 台目を試しているので、書き込めた全台が残っている
                        let page = first_page(&mut app);
                        assert_connecting_now(&page, lang, &devices[0].1, count - failures);
                    }
                }
            }
        }
    }
}

// T-1742
#[test]
fn unwritten_devices_are_counted_and_named_on_the_first_page() {
    for lang in LANGS {
        for scene in all_scenes() {
            for naming in NAMINGS {
                for (count, failures) in [(3, 1), (3, 2), (50, 1), (50, 49)] {
                    if !scene.is_possible_with(count - failures) {
                        continue;
                    }
                    let (mut app, devices) =
                        result(lang, ColorMode::Ansi16, scene, count, failures, naming);
                    let label = format!("{scene:?} {count} 台（失敗 {failures}）");
                    let lines = lines(&mut app, 80, 24);
                    let summary = joined(&[text(lang, TextId::SummaryNotWritten)]);
                    let row = lines
                        .iter()
                        .position(|line| joined(&[line]).contains(&summary))
                        .unwrap_or_else(|| panic!("{label}: 書けなかった台数がない"));
                    // 名前は、台数と同じ行か次の行に出る（設計書 §6 の順 1 は 2 行まで）
                    let after_summary = |rows: &[String]| {
                        let text = joined(rows);
                        text.split_once(&summary).unwrap().1.to_owned()
                    };
                    let count_line = after_summary(&lines[row..=row]);
                    assert!(
                        count_line.contains(&failures.to_string()),
                        "{label}: {count_line}"
                    );
                    let line = after_summary(&lines[row..row + 2]);
                    let unwritten = &devices[count - failures..];
                    let named = unwritten
                        .iter()
                        .filter(|(_, name)| shows_name(&line, name))
                        .count();
                    assert!(named >= 1, "{label}: 名前がない: {line}");
                    if named < failures {
                        let others = (failures - named).to_string();
                        assert!(line.contains(&others), "{label}: ほか {others} 台: {line}");
                    }
                }
            }
        }
    }
}

/// 全台を置き換えた結果画面。`services` が `kept` なら接続の対象にならない。
fn replaced_result(lang: Lang, scene: Scene, count: usize, naming: Naming, times: &[&str]) -> App {
    let registry = registry(count, naming);
    let devices = devices(&registry);
    // 実機と同じ「pkexec sh …」の形にする
    let mut app = start(lang, ColorMode::Ansi16, scene.environment(Elevator::Pkexec));
    to_devices(&mut app, &registry, Some(bluez_of(&devices, count)));
    let targets: Vec<&Id> = devices.iter().map(|(id, _)| id).collect();
    for (index, time) in times.iter().enumerate() {
        // 最後の 1 回より前は、接続まで終わらせる（systemd でない環境では書き込みだけ）
        let is_last = index + 1 == times.len();
        let scene = if is_last || scene == Scene::WithoutSystemd {
            scene
        } else {
            Scene::Done
        };
        if matches!(app.screen(), ScreenId::Result) {
            press(&mut app, KeyCode::Esc);
        }
        confirm_all(&mut app, count);
        let mut results: Vec<Value> = devices
            .iter()
            .map(|(id, _)| replaced(id, "none", time))
            .collect();
        results.push(restore(time));
        play(&mut app, lang, scene, results, &targets);
    }
    app
}

fn restore_command(time: &str) -> String {
    let command = format!("pkexec sh {BACKUPS}/{time}/restore.sh");
    assert_eq!(command.len(), 64, "設計書の前提（実機のパスは最長 64 桁）");
    command
}

// T-1743
#[test]
fn a_single_restore_command_is_on_the_first_page() {
    let command = restore_command(TIMES[0]);
    for lang in LANGS {
        for scene in SCENES {
            for naming in NAMINGS {
                for count in COUNTS {
                    if !scene.is_possible_with(count) {
                        continue;
                    }
                    let mut app = replaced_result(lang, scene, count, naming, &TIMES[..1]);
                    let label = format!("{scene:?} {count} 台");
                    let mut ids = scene.actions();
                    if scene == Scene::PowerOff {
                        // 電源をどこで入れるかは、この行にしかない
                        ids.push(TextId::PowerNotRestored);
                    }
                    assert_on_page(&mut app, lang, ids, &label);
                    let lines = lines(&mut app, 80, 24);
                    assert!(
                        lines.iter().any(|line| line.contains(&command)),
                        "{label}: 戻すコマンドの全体がない\n{}",
                        lines.join("\n")
                    );
                }
            }
        }
    }
}

// T-1744
#[test]
fn several_restore_commands_are_explained_before_they_are_shown() {
    for lang in LANGS {
        for scene in SCENES {
            for count in COUNTS {
                if !scene.is_possible_with(count) {
                    continue;
                }
                let mut app = replaced_result(lang, scene, count, short_name, &TIMES);
                let label = format!("{scene:?} {count} 台");
                let mut ids = scene.actions();
                ids.push(TextId::RestoreManyBelow);
                assert_on_page(&mut app, lang, ids, &label);
                let page = first_page(&mut app);
                if page.contains("restore.sh") {
                    let order = text(lang, TextId::RestoreInOrder);
                    assert!(
                        contains_text(&page, order),
                        "{label}: 説明なしにコマンドだけが見えている"
                    );
                }
                // 下には、説明に続いて新しい順にすべてある
                let whole = whole(&mut app);
                let at = |needle: &str| {
                    whole
                        .find(&joined(&[needle]))
                        .unwrap_or_else(|| panic!("{label}: {needle} がない"))
                };
                let newest = at(&restore_command(TIMES[1]));
                let oldest = at(&restore_command(TIMES[0]));
                assert!(newest < oldest, "{label}: 新しい順でない");
                assert!(contains_text(
                    &whole[..newest],
                    text(lang, TextId::RestoreInOrder)
                ));
            }
        }
    }
}

// T-1745: 使用中だったデバイスが戻らないとき、案内を足しても戻し方が残る
#[test]
fn help_for_a_device_that_did_not_return_fits_on_the_first_page() {
    let registry = registry(3, long_name);
    let devices = devices(&registry);
    for (lang, has_power) in LANGS.into_iter().flat_map(|l| [(l, true), (l, false)]) {
        let mut app = start(
            lang,
            ColorMode::Ansi16,
            environment_with(Elevator::Pkexec, None),
        );
        to_devices(&mut app, &registry, Some(bluez_of(&devices, 3)));
        confirm_all(&mut app, 3);
        start_writing(&mut app, lang, TextId::WriteAndRestart);
        let mut events: Vec<Value> = devices
            .iter()
            .zip(["kept", "none", "none"])
            .map(|((id, _), services)| replaced(id, services, TIMES[0]))
            .collect();
        events.extend([
            restore(TIMES[0]),
            service("restarted"),
            power(if has_power { "ok" } else { "timeout" }),
            reconnect(&devices[0].0.1, "failed"),
        ]);
        send(&mut app, events);
        let effects = complete(&mut app);
        let mut ids = vec![TextId::WakeDeviceHelp];
        if has_power {
            let (session, _) = connection(&effects).expect("接続が始まらない");
            report(&mut app, session, &devices[1].0, ConnectState::Connecting);
            ids.push(TextId::FirstConnect);
        } else {
            ids.extend([TextId::FirstConnectPowerOff, TextId::PowerNotRestored]);
        }
        let label = format!("戻らないデバイスあり（電源: {has_power}）");
        assert_on_page(&mut app, lang, ids, &label);
        assert!(
            lines(&mut app, 80, 24)
                .iter()
                .any(|line| line.contains(&restore_command(TIMES[0])))
        );
    }
}

// T-1746
#[test]
fn every_device_is_listed_in_full_below() {
    for lang in LANGS {
        for scene in [Scene::Connecting, Scene::Pending, Scene::Done] {
            let (mut app, devices) = result(lang, ColorMode::Ansi16, scene, 50, 1, long_name);
            let whole = whole(&mut app);
            for ((_, address), name) in &devices {
                assert!(whole.contains(address), "{scene:?}: {address} がない");
                assert!(
                    whole.contains(&joined(&[name])),
                    "{scene:?}: {name} の全体がない"
                );
            }
        }
    }
}

// T-1747: 名前で見分けられないときは、アドレスを添える
#[test]
fn devices_with_the_same_name_are_told_apart_by_address() {
    for lang in LANGS {
        for scene in [Scene::Connecting, Scene::Pending, Scene::Done] {
            let (mut app, devices) = result(lang, ColorMode::Ansi16, scene, 3, 0, same_name);
            let page = first_page(&mut app);
            for ((_, address), _) in devices {
                assert!(page.contains(&address), "{scene:?}: {address} がない");
            }
        }
    }
}

// T-1748
#[test]
fn device_states_are_short_enough_for_one_line() {
    for lang in LANGS {
        for id in [
            TextId::ConnectWaiting,
            TextId::ConnectNotYet,
            TextId::Connecting,
            TextId::Reconnecting,
            TextId::Reconnected,
            TextId::ConnectReady,
            TextId::ConnectFailed,
            TextId::ConnectKeyRejected,
            TextId::ConnectPowerOff,
            TextId::ConnectNotFound,
            TextId::ConnectUnavailable,
            TextId::WakeDevice,
        ] {
            let state = text(lang, id);
            assert!(
                state.width() <= 34,
                "「{state}」が 34 桁を超える（{} 桁）",
                state.width()
            );
        }
    }
}

// T-1749（T-1303、T-1403〜T-1405 に足した状態。鍵がないことは render が毎回確かめる）
#[test]
fn new_result_states_are_drawn_in_every_combination() {
    for lang in LANGS {
        for scene in all_scenes() {
            for is_colored in [true, false] {
                let color = if is_colored {
                    ColorMode::Ansi16
                } else {
                    ColorMode::None
                };
                let (mut app, _) = result(lang, color, scene, 3, 1, long_name);
                for (width, height) in SIZES {
                    let buffer = render(&mut app, width, height);
                    let screen = joined(&buffer_lines(&buffer));
                    assert!(screen.contains("[SANDBOX]"), "{scene:?}");
                    assert!(screen.contains("Enter") && screen.contains("Esc"));
                    for cell in &buffer.content {
                        for color in [cell.fg, cell.bg] {
                            assert!(
                                if is_colored {
                                    !matches!(color, Color::Rgb(..) | Color::Indexed(16..))
                                } else {
                                    color == Color::Reset
                                },
                                "{scene:?}: 使えない色 {color:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

// ---- 確認画面 ----

const HELPER_PATH: &str = "/home/example/bin/dualbooth-helper";

/// 先頭の `paired` 台が登録済みの状態で、全台を選んだ確認画面。`None` は状態が不明。
fn confirmation(
    lang: Lang,
    count: usize,
    paired: Option<usize>,
    naming: Naming,
    env: Environment,
    keyboard: Option<&str>,
) -> (App, Vec<(Id, String)>) {
    let registry = registry(count, naming);
    let devices = devices(&registry);
    let mut app = start(lang, ColorMode::Ansi16, env);
    start_loading(&mut app);
    app.update(Event::Loaded(Ok(loaded(&registry))));
    app.update(Event::Bluez(paired.map(|n| bluez_of(&devices, n))));
    let keyboards = keyboard.map(|name| BtKeyboard {
        name: name.to_owned(),
        address: Some(addr(&devices[0].0.1)),
    });
    app.update(Event::Keyboards(keyboards.into_iter().collect()));
    confirm_all(&mut app, count);
    (app, devices)
}

// T-1801
#[test]
fn the_premise_is_shown_according_to_what_will_be_replaced() {
    for lang in LANGS {
        for (paired, warns_about_repairing) in [(Some(0), false), (Some(1), true), (None, true)] {
            let env = environment_with(Elevator::Sandbox, None);
            let (mut app, _) = confirmation(lang, 3, paired, short_name, env, None);
            assert_shows(&mut app, lang, TextId::ChooseWorkingInWindows);
            if warns_about_repairing {
                assert_shows(&mut app, lang, TextId::RepairedInLinux);
            } else {
                assert_hides(&mut app, lang, TextId::RepairedInLinux);
            }
        }
    }
}

// T-1802
#[test]
fn count_names_and_premise_are_always_on_the_first_page() {
    // 前提を外れる長いパスと、2 台目のキーボードがあっても同じ
    let long_path = format!(
        "/home/example/{}/dualbooth-helper",
        "long-directory/".repeat(12)
    );
    for lang in LANGS {
        for naming in NAMINGS {
            for count in COUNTS {
                for paired in [Some(0), Some(count / 2), Some(count), None] {
                    let env = environment_with(Elevator::Pkexec, Some(PathBuf::from(&long_path)));
                    let (mut app, devices) =
                        confirmation(lang, count, paired, naming, env, Some(&long_name(0)));
                    app.update(Event::Keyboards(vec![
                        BtKeyboard {
                            name: long_name(0),
                            address: Some(addr(&devices[0].0.1)),
                        },
                        BtKeyboard {
                            name: long_name(1),
                            address: None,
                        },
                    ]));
                    let label = format!("{count} 台（登録済み {paired:?}）");
                    let mut ids = vec![TextId::ChooseWorkingInWindows];
                    if paired != Some(0) {
                        ids.push(TextId::RepairedInLinux);
                    }
                    assert_on_page(&mut app, lang, ids, &label);
                    let page = first_page(&mut app);
                    assert!(page.contains(&count.to_string()), "{label}: 台数がない");
                    // 置き換えと新規のそれぞれで、少なくとも 1 台の名前
                    let split = paired.unwrap_or(0);
                    for group in [&devices[..split], &devices[split..]] {
                        assert!(
                            group.is_empty() || group.iter().any(|(_, n)| shows_name(&page, n)),
                            "{label}: 名前がない"
                        );
                    }
                }
            }
        }
    }
}

// T-1803
#[test]
fn everything_to_know_first_fits_on_the_first_page() {
    for lang in LANGS {
        for naming in NAMINGS {
            for count in COUNTS {
                for paired in [Some(count), None] {
                    let env = environment_with(Elevator::Pkexec, Some(PathBuf::from(HELPER_PATH)));
                    let keyboard = naming(0);
                    let (mut app, _) =
                        confirmation(lang, count, paired, naming, env, Some(&keyboard));
                    let label = format!("{count} 台（登録済み {paired:?}）");
                    let ids = vec![
                        TextId::ChooseWorkingInWindows,
                        TextId::RepairedInLinux,
                        TextId::UntrustedHelper,
                        TextId::UntrustedHelperNote,
                        TextId::KeyboardInUse,
                        TextId::KeyboardIsTarget,
                        TextId::ReplaceLoses,
                        TextId::KeepsServices,
                    ];
                    assert_on_page(&mut app, lang, ids, &label);
                    let page = first_page(&mut app);
                    assert!(page.contains(HELPER_PATH), "{label}: パスがない");
                    assert!(shows_name(&page, &keyboard), "{label}: キーボードの名前");
                }
            }
        }
    }
}

// T-1804
#[test]
fn the_whole_selection_is_listed_in_full_below() {
    for lang in LANGS {
        let env = environment_with(Elevator::Sandbox, None);
        let (mut app, devices) = confirmation(lang, 50, Some(25), long_name, env, None);
        let whole = whole(&mut app);
        for ((adapter, address), name) in &devices {
            assert!(whole.contains(adapter) && whole.contains(address));
            assert!(whole.contains(&joined(&[name])), "{name} の全体がない");
        }
        for id in [
            TextId::WillTrust,
            TextId::WillDisconnectAll,
            TextId::WillCreate,
            TextId::WillReplace,
        ] {
            assert!(contains_text(&whole, text(lang, id)));
        }
    }
}
