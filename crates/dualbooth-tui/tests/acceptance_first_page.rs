//! 結果と確認のモーダルで、80×24 の、スクロールしない状態に出るもの（QA 所有）。
//! 期待値は設計書（20261227-lazy-modal-ui）の §6.4、§6.5 の、内容と行数の表による。

mod acceptance_connect_support;
mod acceptance_support;

use std::path::PathBuf;

use acceptance_connect_support::*;
use acceptance_support::*;
use ratatui::style::Color;
use unicode_width::UnicodeWidthStr;

const TIME: &str = "20261227T093000Z";
const HELPER_PATH: &str = "/home/example/bin/dualbooth-helper";

// ---- 名前を変えたデータ ----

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

type Naming = fn(usize) -> String;
const NAMINGS: [Naming; 2] = [short_name, long_name];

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

// ---- 結果の場面 ----

/// 結果の「今すること」が変わる場面。`Other` が付くものは、別の 1 台を試行中。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scene {
    ConnectingWithQueue,
    Soon,
    Queued,
    Pending,
    KeyRejected,
    NotFound,
    PowerOff,
    Unavailable,
    WriteOnly,
    WriteOnlyOther,
    SoonPowerOff,
    DiedOther,
    StartFailed,
    Died,
    PendingOther,
    /// `Services` を引き継いだ。置き換えのときだけある。
    NoFirstConnect,
    Done,
    /// systemd でない環境で、書き込みだけを行った後、一度試してつながらなかった後、つながった後。
    WithoutSystemd,
    PendingWithoutSystemd,
    DoneWithoutSystemd,
}

/// §6.5 の行数の表にあるもの（`Done` は、それより短い）。
const SCENES: [Scene; 17] = [
    Scene::ConnectingWithQueue,
    Scene::Soon,
    Scene::Queued,
    Scene::Pending,
    Scene::KeyRejected,
    Scene::NotFound,
    Scene::PowerOff,
    Scene::Unavailable,
    Scene::WriteOnly,
    Scene::WriteOnlyOther,
    Scene::SoonPowerOff,
    Scene::DiedOther,
    Scene::StartFailed,
    Scene::Died,
    Scene::PendingOther,
    Scene::NoFirstConnect,
    Scene::Done,
];

/// 行数の表にないので、「今すること」だけを確かめるもの。
const WITHOUT_SYSTEMD: [Scene; 3] = [
    Scene::WithoutSystemd,
    Scene::PendingWithoutSystemd,
    Scene::DoneWithoutSystemd,
];

fn all_scenes() -> impl Iterator<Item = Scene> {
    SCENES.into_iter().chain(WITHOUT_SYSTEMD)
}

impl Scene {
    /// 全体が見えるべき文。`{}` には、別の 1 台の名前が入る。
    fn actions(self) -> Vec<TextId> {
        let restart = || vec![TextId::FirstConnectAfterRestart, TextId::RestartToConnect];
        match self {
            Self::ConnectingWithQueue => vec![
                TextId::FirstConnect,
                TextId::ConnectingClose,
                TextId::StopStopsQueue,
            ],
            Self::Soon => vec![TextId::FirstConnectSoon, TextId::ConnectingClose],
            Self::Queued => vec![TextId::FirstConnectQueued],
            Self::Pending | Self::PendingWithoutSystemd => {
                vec![TextId::FirstConnectPending, TextId::FirstConnectHelp]
            }
            Self::PendingOther => vec![
                TextId::FirstConnectPending,
                TextId::FirstConnectHelp,
                TextId::OtherConnecting,
            ],
            Self::KeyRejected => vec![TextId::FirstConnectKeyRejected, TextId::KeyRejectedHelp],
            Self::NotFound => vec![TextId::FirstConnectNotFound],
            Self::PowerOff => vec![TextId::FirstConnectPowerOff, TextId::PowerNotRestored],
            Self::Unavailable => vec![TextId::FirstConnectManually, TextId::ConnectCommand],
            Self::WriteOnly | Self::StartFailed | Self::Died => restart(),
            Self::WriteOnlyOther | Self::DiedOther => {
                let mut ids = restart();
                ids.push(TextId::OtherConnecting);
                ids
            }
            Self::SoonPowerOff => vec![TextId::FirstConnectWait, TextId::PowerNotRestored],
            Self::NoFirstConnect => vec![TextId::NoFirstConnect],
            Self::Done | Self::DoneWithoutSystemd => vec![TextId::FirstConnectDone],
            Self::WithoutSystemd => vec![
                TextId::FirstConnectAfterRestart,
                TextId::RestartManuallyToConnect,
            ],
        }
    }

    /// 15 行に収まり、バックアップの場所まで見えるか（§6.5 の表）。
    fn fits(self) -> bool {
        !matches!(
            self,
            Self::WriteOnlyOther | Self::SoonPowerOff | Self::DiedOther
        )
    }

    /// 手動で再起動するコマンドも、元に戻すコマンドより前に出る場面か。
    fn needs_restart(self) -> bool {
        matches!(
            self,
            Self::WriteOnly
                | Self::WriteOnlyOther
                | Self::StartFailed
                | Self::Died
                | Self::DiedOther
        )
    }

    fn outcome(self) -> Option<ConnectState> {
        match self {
            Self::Pending | Self::PendingOther | Self::PendingWithoutSystemd => {
                Some(ConnectState::Failed)
            }
            Self::KeyRejected => Some(ConnectState::KeyRejected),
            Self::NotFound => Some(ConnectState::NotFound),
            Self::Unavailable => Some(ConnectState::Unavailable),
            Self::Done | Self::DoneWithoutSystemd => Some(ConnectState::Connected),
            _ => None,
        }
    }
}

/// 書き込みの結果。置き換えなら、バックアップと戻すスクリプトも届く。
fn written(id: &Id, is_replaced: bool, services: &str) -> Vec<Value> {
    if is_replaced {
        vec![replaced(id, services, TIME), restore(TIME)]
    } else {
        vec![created(id)]
    }
}

/// `device` を確認から書き込む。
#[track_caller]
fn write_id(app: &mut App, lang: Lang, device: &Id, button: TextId) {
    write(app, lang, &device.1, button);
}

/// 別の 1 台を、再起動して試し、つながらなかったところまで。
fn other_failed(app: &mut App, lang: Lang, other: &Id) {
    write_id(app, lang, other, TextId::WriteAndRestart);
    send(app, vec![created(other), service("restarted"), power("ok")]);
    let (session, _) = connection(&complete(app)).expect("接続が始まらない");
    report(app, session, other, ConnectState::Failed);
    finish_connecting(app, session);
}

/// 別の 1 台の接続を試しているところにする。
fn try_other(app: &mut App, lang: Lang, other: &Id) {
    to_result(app, &other.1);
    let effects = push_button(app, lang, TextId::ConnectAgain);
    let (session, _) = connection(&effects).expect("接続が始まらない");
    report(app, session, other, ConnectState::Connecting);
}

/// 1 台目を処理して `scene` になった結果。実機と同じ「pkexec sh …」の形にする。
///
/// 名前の長さは、確かめる 1 台と、文に名前が出る別の 1 台の両方に効く。
fn result(
    lang: Lang,
    color: ColorMode,
    scene: Scene,
    is_replaced: bool,
    naming: Naming,
) -> (App, Vec<(Id, String)>) {
    let registry = registry(3, naming);
    let devices = devices(&registry);
    let (device, other) = (&devices[0].0, &devices[1].0);
    let mut env = environment(vec![Elevator::Pkexec]);
    env.systemd = !WITHOUT_SYSTEMD.contains(&scene);
    let config = Config {
        lang,
        color,
        sandbox: false,
    };
    let mut app = App::new(config, env);
    let paired = usize::from(is_replaced);
    to_devices(&mut app, &registry, Some(bluez_of(&devices, paired)));
    let app_ref = &mut app;
    let results = written(device, is_replaced, "none");
    let restarted = |power_result: &str| vec![service("restarted"), power(power_result)];
    let write_only = |app: &mut App| {
        write_id(app, lang, device, TextId::WriteOnly);
        send(app, results.clone());
        send(app, vec![service("skipped")]);
        complete(app);
    };
    let write_and = |app: &mut App, events: Vec<Value>| {
        write_id(app, lang, device, TextId::WriteAndRestart);
        send(app, results.clone());
        send(app, events);
    };
    match scene {
        Scene::ConnectingWithQueue => {
            write_id(app_ref, lang, other, TextId::WriteOnly);
            send(app_ref, vec![created(other), service("skipped")]);
            complete(app_ref);
            write_and(app_ref, restarted("ok"));
            let (session, _) = connection(&complete(app_ref)).expect("接続が始まらない");
            report(app_ref, session, device, ConnectState::Connecting);
        }
        Scene::Soon => write_and(app_ref, restarted("ok")),
        Scene::SoonPowerOff => write_and(app_ref, restarted("timeout")),
        Scene::Queued => {
            write_only(app_ref);
            write_id(app_ref, lang, other, TextId::WriteAndRestart);
            send(app_ref, vec![created(other)]);
            send(app_ref, restarted("ok"));
            let (session, _) = connection(&complete(app_ref)).expect("接続が始まらない");
            report(app_ref, session, other, ConnectState::Connecting);
        }
        Scene::Pending
        | Scene::PendingOther
        | Scene::KeyRejected
        | Scene::NotFound
        | Scene::Unavailable
        | Scene::Done => {
            write_and(app_ref, restarted("ok"));
            let (session, _) = connection(&complete(app_ref)).expect("接続が始まらない");
            report(app_ref, session, device, scene.outcome().unwrap());
            finish_connecting(app_ref, session);
            if scene == Scene::PendingOther {
                other_failed(app_ref, lang, other);
                try_other(app_ref, lang, other);
            }
        }
        Scene::PowerOff => {
            write_and(app_ref, restarted("timeout"));
            assert!(connection(&complete(app_ref)).is_none());
        }
        Scene::WriteOnly | Scene::WithoutSystemd => write_only(app_ref),
        Scene::WriteOnlyOther => {
            other_failed(app_ref, lang, other);
            write_only(app_ref);
            try_other(app_ref, lang, other);
        }
        Scene::StartFailed => {
            write_and(app_ref, vec![service("start_failed")]);
            complete(app_ref);
        }
        Scene::Died => {
            write_and(app_ref, vec![json!({"event": "stage", "name": "starting"})]);
            helper_exits(app_ref, 1, true, false);
        }
        Scene::DiedOther => {
            other_failed(app_ref, lang, other);
            // 再起動を伴わない書き込みなので、別の 1 台はもう一度試せる
            write_id(app_ref, lang, device, TextId::WriteOnly);
            send(app_ref, vec![json!({"event": "stage", "name": "writing"})]);
            send(app_ref, results.clone());
            helper_exits(app_ref, 1, true, false);
            try_other(app_ref, lang, other);
        }
        Scene::NoFirstConnect => {
            assert!(is_replaced);
            write_id(app_ref, lang, device, TextId::WriteAndRestart);
            send(app_ref, written(device, true, "kept"));
            send(app_ref, restarted("ok"));
            assert!(connection(&complete(app_ref)).is_none());
        }
        Scene::PendingWithoutSystemd | Scene::DoneWithoutSystemd => {
            write_only(app_ref);
            // 手動で再起動したつもりで
            let effects = push_button(app_ref, lang, TextId::ConnectAgain);
            let (session, _) = connection(&effects).expect("接続が始まらない");
            report(app_ref, session, device, scene.outcome().unwrap());
            finish_connecting(app_ref, session);
        }
    }
    to_result(&mut app, &device.1);
    (app, devices)
}

/// `ids` の文の全体が、80×24 でスクロールせずに見えること。
#[track_caller]
fn assert_on_page(app: &mut App, lang: Lang, ids: &[TextId], label: &str) {
    let lines = lines(app, 80, 24);
    let page = joined(&lines);
    for &id in ids {
        let template = text(lang, id);
        assert!(
            contains_text(&page, template),
            "{label}: 1 画面目に「{template}」の全体がない\n{}",
            lines.join("\n")
        );
    }
}

/// `line` が、折り返しも省略もされずに、80×24 の 1 行に見えること。
#[track_caller]
fn assert_line_on_page(app: &mut App, line: &str, label: &str) {
    let lines = lines(app, 80, 24);
    assert!(
        lines.iter().any(|l| l.trim_matches(['┃', ' ']) == line),
        "{label}: 「{line}」が 1 行に見えない\n{}",
        lines.join("\n")
    );
}

fn restore_command(time: &str) -> String {
    let command = format!("pkexec sh {BACKUPS}/{time}/restore.sh");
    assert_eq!(command.len(), 64, "設計書の前提（実機のパスは最長 64 桁）");
    command
}

// ---- 結果 ----

// T-1741
#[test]
fn what_to_do_now_is_always_on_the_first_page() {
    for lang in LANGS {
        for scene in all_scenes().filter(|&s| s != Scene::NoFirstConnect) {
            for naming in NAMINGS {
                let (mut app, devices) = result(lang, ColorMode::Ansi16, scene, false, naming);
                let label = format!("{scene:?}");
                assert_on_page(&mut app, lang, &scene.actions(), &label);
                let page = first_page(&mut app);
                assert!(shows_name(&page, &devices[0].1), "{label}: 名前がない");
                assert!(page.contains(&devices[0].0.1), "{label}: アドレスがない");
                if scene.actions().contains(&TextId::OtherConnecting) || scene == Scene::Queued {
                    assert!(
                        shows_name(&page, &devices[1].1),
                        "{label}: 試行中のデバイスの名前がない"
                    );
                }
            }
        }
    }
}

// T-1743
#[test]
fn the_undo_command_and_the_backup_are_on_the_first_page() {
    let command = restore_command(TIME);
    for lang in LANGS {
        for scene in SCENES {
            for naming in NAMINGS {
                let (mut app, _) = result(lang, ColorMode::Ansi16, scene, true, naming);
                let label = format!("{scene:?}");
                assert_on_page(&mut app, lang, &scene.actions(), &label);
                assert_line_on_page(&mut app, &command, &label);
                if scene.needs_restart() {
                    assert_line_on_page(&mut app, "pkexec systemctl restart bluetooth", &label);
                }
                if scene.fits() {
                    assert_line_on_page(&mut app, &format!("{BACKUPS}/{TIME}"), &label);
                } else {
                    // 見えていなければ、続きがあることが分かり、下にはある
                    let page = first_page(&mut app);
                    let hint = joined(&[text(lang, TextId::MoreBelow)]);
                    let backup = format!("{BACKUPS}/{TIME}");
                    assert!(
                        page.contains(&hint) || page.matches(&backup).count() == 2,
                        "{label}: {page}"
                    );
                    let whole = whole(&mut app);
                    assert!(contains_text(&whole, text(lang, TextId::BackupAt)));
                }
            }
        }
    }
}

// N-1002（T-1744 の代わり）: 最初の設定に戻すコマンドは、最も古い 1 つ
#[test]
fn the_command_to_return_to_the_original_settings_comes_first() {
    let times = ["20261227T010000Z", "20261227T020000Z", "20261227T030000Z"];
    for lang in LANGS {
        for is_created_here in [false, true] {
            let registry = registry(1, short_name);
            let devices = devices(&registry);
            let device = &devices[0].0;
            let mut app = app_with(lang, ColorMode::Ansi16, vec![Elevator::Pkexec]);
            let paired = usize::from(!is_created_here);
            to_devices(&mut app, &registry, Some(bluez_of(&devices, paired)));
            let mut results = Vec::new();
            if is_created_here {
                results.push(vec![created(device)]);
            }
            results.extend(times.map(|t| vec![replaced(device, "kept", t), restore(t)]));
            for result in results {
                write_id(&mut app, lang, device, TextId::WriteAndRestart);
                send(&mut app, result);
                send(&mut app, vec![service("restarted"), power("ok")]);
                if let Some((session, _)) = connection(&complete(&mut app)) {
                    report(&mut app, session, device, ConnectState::Connected);
                    finish_connecting(&mut app, session);
                }
            }
            assert_line_on_page(&mut app, &restore_command(times[0]), "最も古いもの");
            let whole = whole(&mut app);
            let at = |needle: &str| {
                let needle = joined(&[needle]);
                assert_eq!(whole.matches(&needle).count(), 1, "{needle}: {whole}");
                whole.find(&needle).unwrap()
            };
            // 途中の設定に戻すものは、別の見出しの下に、新しい順
            let order = [
                at(text(lang, TextId::RestoreWith)),
                at(&restore_command(times[0])),
                at(text(lang, TextId::RestoreLater)),
                at(&restore_command(times[2])),
                at(&restore_command(times[1])),
            ];
            assert!(order.is_sorted(), "{order:?}: {whole}");
            // 最初に登録したのがこのアプリなら、利用者の元の設定とは呼ばない
            let (shown, hidden) = if is_created_here {
                (TextId::BackupOfWritten, TextId::BackupAt)
            } else {
                (TextId::BackupAt, TextId::BackupOfWritten)
            };
            at(text(lang, shown));
            assert!(!contains_text(&whole, text(lang, hidden)));
        }
    }
}

// T-1745: 使用中だったデバイスが戻らないとき、案内を足しても戻し方が残る
#[test]
fn help_for_a_device_that_did_not_return_fits_on_the_first_page() {
    let registry = registry(3, long_name);
    let devices = devices(&registry);
    let device = &devices[1].0;
    for lang in LANGS {
        for has_power in [true, false] {
            let mut app = app_with(lang, ColorMode::Ansi16, vec![Elevator::Pkexec]);
            to_devices(&mut app, &registry, Some(bluez_of(&devices, 3)));
            write_id(&mut app, lang, device, TextId::WriteAndRestart);
            send(
                &mut app,
                vec![
                    replaced(device, "none", TIME),
                    restore(TIME),
                    service("restarted"),
                    power(if has_power { "ok" } else { "timeout" }),
                    reconnect(&devices[0].0.1, "failed"),
                ],
            );
            let effects = complete(&mut app);
            let mut ids = vec![TextId::WakeDeviceHelp];
            if has_power {
                let (session, _) = connection(&effects).expect("接続が始まらない");
                report(&mut app, session, device, ConnectState::Connecting);
                ids.push(TextId::FirstConnect);
            } else {
                ids.extend([TextId::FirstConnectPowerOff, TextId::PowerNotRestored]);
            }
            let label = format!("戻らないデバイスあり（電源: {has_power}）");
            assert_on_page(&mut app, lang, &ids, &label);
            assert_line_on_page(&mut app, &restore_command(TIME), &label);
            // どのデバイスかは、下にある
            let whole = whole(&mut app);
            assert!(contains_text(&whole, text(lang, TextId::WakeDevice)));
            assert!(shows_name(&whole, &devices[0].1) || whole.contains(&devices[0].0.1));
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

// T-1749（鍵がないことは render が毎回確かめる。枠は acceptance_screens.rs）
#[test]
fn result_scenes_are_drawn_in_every_combination() {
    for lang in LANGS {
        for scene in SCENES {
            for color in [ColorMode::Ansi16, ColorMode::None] {
                let (mut app, _) = result(lang, color, scene, true, long_name);
                for (width, height) in SIZES {
                    let buffer = render(&mut app, width, height);
                    let screen = joined(&footer(&mut app, width, height));
                    assert!(screen.contains("Enter") && screen.contains("Esc"));
                    for cell in &buffer.content {
                        for used in [cell.fg, cell.bg] {
                            assert!(
                                if color == ColorMode::Ansi16 {
                                    !matches!(used, Color::Rgb(..) | Color::Indexed(16..))
                                } else {
                                    used == Color::Reset
                                },
                                "{scene:?}: 使えない色 {used:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

// ---- 確認 ----

/// 確認を開いたときの、裏の状態。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Behind {
    Nothing,
    /// 別の 1 台の接続を試している。
    Connecting,
    /// 加えて、もう 1 台が順番待ち。
    ConnectingWithQueue,
    /// 別の 1 台の後処理が続いている。
    Finishing,
}

/// 使用中の Bluetooth キーボード。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keyboard {
    None,
    Other,
    Target,
}

/// 1 台目の確認。`paired` の `None` は、登録があるかどうか分からない。
fn confirmation(
    lang: Lang,
    paired: Option<bool>,
    naming: Naming,
    helper_path: Option<&str>,
    behind: Behind,
    keyboard: Keyboard,
) -> (App, Vec<(Id, String)>) {
    let registry = registry(3, naming);
    let devices = devices(&registry);
    let mut env = environment(vec![Elevator::Pkexec]);
    env.untrusted_helper = helper_path.map(PathBuf::from);
    let config = Config {
        lang,
        color: ColorMode::Ansi16,
        sandbox: false,
    };
    let mut app = App::new(config, env);
    let state = || paired.map(|is_paired| bluez_of(&devices, usize::from(is_paired)));
    to_devices(&mut app, &registry, state());
    let [_, (other, _), (waiting, _)] = &devices[..] else {
        panic!("3 台のはず");
    };
    if behind == Behind::ConnectingWithQueue {
        write_id(&mut app, lang, waiting, TextId::WriteOnly);
        send(&mut app, vec![created(waiting), service("skipped")]);
        complete(&mut app);
    }
    if behind != Behind::Nothing {
        write_id(&mut app, lang, other, TextId::WriteAndRestart);
        send(
            &mut app,
            vec![created(other), service("restarted"), power("ok")],
        );
    }
    if matches!(behind, Behind::Connecting | Behind::ConnectingWithQueue) {
        let (session, _) = connection(&complete(&mut app)).expect("接続が始まらない");
        report(&mut app, session, other, ConnectState::Connecting);
    }
    to_main(&mut app);
    to_confirm(&mut app, &devices[0].0.1);
    app.update(Event::Bluez(state()));
    let index = match keyboard {
        Keyboard::None => None,
        Keyboard::Other => Some(2),
        Keyboard::Target => Some(0),
    };
    let keyboards = index.map(|index: usize| BtKeyboard {
        name: devices[index].1.clone(),
        address: Some(addr(&devices[index].0.1)),
    });
    app.update(Event::Keyboards(keyboards.into_iter().collect()));
    (app, devices)
}

/// AC-6 の項目（§6.4 の 1〜6）のうち、この組み合わせで出るもの。
fn must_be_known(paired: Option<bool>, behind: Behind, keyboard: Keyboard) -> Vec<TextId> {
    let mut ids = vec![
        TextId::ChooseWorkingInWindows,
        TextId::WillDisconnectAll,
        TextId::NeedsAuth,
        TextId::WillTrust,
    ];
    ids.extend(match paired {
        Some(false) => vec![TextId::ConfirmCreate],
        Some(true) => vec![TextId::ConfirmReplace, TextId::RepairedInLinux],
        None => vec![TextId::ConfirmReplaceIfExists, TextId::RepairedInLinux],
    });
    ids.extend(match behind {
        Behind::Nothing => vec![],
        Behind::Connecting => vec![TextId::ConfirmAborts],
        Behind::ConnectingWithQueue => vec![TextId::ConfirmAborts, TextId::ConfirmAbortsQueue],
        Behind::Finishing => vec![TextId::ConfirmWaits],
    });
    ids.extend(match keyboard {
        Keyboard::None => None,
        Keyboard::Other => Some(TextId::KeyboardInUse),
        Keyboard::Target => Some(TextId::KeyboardIsTarget),
    });
    ids
}

const PAIRED: [Option<bool>; 3] = [Some(false), Some(true), None];

// T-1801
#[test]
fn the_premise_is_shown_according_to_what_will_be_replaced() {
    for lang in LANGS {
        for paired in PAIRED {
            let (mut app, _) = confirmation(
                lang,
                paired,
                short_name,
                None,
                Behind::Nothing,
                Keyboard::None,
            );
            assert_shows(&mut app, lang, TextId::ChooseWorkingInWindows);
            if paired == Some(false) {
                assert_hides(&mut app, lang, TextId::RepairedInLinux);
            } else {
                assert_shows(&mut app, lang, TextId::RepairedInLinux);
            }
        }
    }
}

// T-1803、N-601: AC-6 の項目は、どの組み合わせでもスクロールせずに見える
#[test]
fn everything_to_know_first_fits_on_the_first_page() {
    // 7 の行がどれだけ長くても、先に知らないと困ることを押し出さない
    let long_path = format!(
        "/home/example/{}dualbooth-helper",
        "long-directory/".repeat(12)
    );
    for lang in LANGS {
        for naming in NAMINGS {
            for paired in PAIRED {
                for behind in [
                    Behind::Nothing,
                    Behind::Connecting,
                    Behind::ConnectingWithQueue,
                    Behind::Finishing,
                ] {
                    for keyboard in [Keyboard::None, Keyboard::Other, Keyboard::Target] {
                        for path in [None, Some(HELPER_PATH), Some(long_path.as_str())] {
                            let (mut app, devices) =
                                confirmation(lang, paired, naming, path, behind, keyboard);
                            let label = format!("{paired:?} {behind:?} {keyboard:?} {path:?}");
                            let ids = must_be_known(paired, behind, keyboard);
                            assert_on_page(&mut app, lang, &ids, &label);
                            let page = first_page(&mut app);
                            assert!(shows_name(&page, &devices[0].1), "{label}: 名前");
                            assert!(page.contains(&devices[0].0.1), "{label}: アドレス");
                            assert_eq!(focused_button(&mut app), text(lang, TextId::Back));
                            // 接続の中止を伴わなければ、root で実行するファイルの警告まで見える
                            if path == Some(HELPER_PATH) && behind == Behind::Nothing {
                                let note = [TextId::UntrustedHelperNote];
                                assert_on_page(&mut app, lang, &note, &label);
                                assert!(first_page(&mut app).contains(HELPER_PATH), "{label}");
                            }
                            if let Some(path) = path {
                                let whole = whole(&mut app);
                                assert!(whole.contains(path), "{label}: パスの全体がない");
                                let note = text(lang, TextId::UntrustedHelperNote);
                                assert!(contains_text(&whole, note), "{label}");
                            }
                        }
                    }
                }
            }
        }
    }
}

// N-602: 切った名前の全体は、下にある
#[test]
fn a_long_name_is_shown_in_full_below() {
    for lang in LANGS {
        let (mut app, devices) = confirmation(
            lang,
            Some(true),
            long_name,
            None,
            Behind::Nothing,
            Keyboard::None,
        );
        assert!(whole(&mut app).contains(&joined(&[&devices[0].1])));
    }
}
