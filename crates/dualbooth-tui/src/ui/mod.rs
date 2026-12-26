//! 描画。画面ごとに [`Page`] を組み立て、共通の枠に描く。

mod confirm;
mod devices;
mod error;
mod input;
mod page;
mod result;

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;

use crate::app::{App, ScreenId};
use crate::text::{TextId, text};
use crate::theme::Theme;

pub(crate) use page::{Page, Writer};

/// 本文の左右の余白を除いた幅。左に 1 桁空ける。
const MARGIN: u16 = 1;

pub fn draw(app: &App, frame: &mut Frame) {
    let area = frame.area();
    if app.screen() == ScreenId::TooSmall || area.width < 2 || area.height == 0 {
        let message = Line::raw(text(app.config.lang, TextId::TooSmall));
        frame.render_widget(message, Rect { height: 1, ..area });
        return;
    }
    let page = build(app, area.width);
    let view = page.layout(area.height);
    let mut y = area.y;
    let mut put = |line: &Line<'static>| {
        if y < area.bottom() {
            let row = Rect {
                x: area.x,
                y,
                width: area.width,
                height: 1,
            };
            frame.render_widget(line, row);
            y += 1;
        }
    };
    let theme = Theme {
        color: app.config.color,
    };
    let rows = page.rows(app.config.lang, theme, area.width, &view);
    rows.iter().for_each(&mut put);
    if let Some((x, y)) = page.cursor_position(&view)
        && x < area.width
        && y < area.height
    {
        frame.set_cursor_position(Position::new(area.x + x, area.y + y));
    }
}

/// 今の画面と大きさで、下へ動かせる行数。
pub(crate) fn max_scroll(app: &App) -> usize {
    if app.screen() == ScreenId::TooSmall {
        return usize::MAX;
    }
    build(app, app.size.0).layout(app.size.1).max_scroll
}

fn build(app: &App, width: u16) -> Page {
    let columns = usize::from(width.saturating_sub(MARGIN * 2));
    let theme = Theme {
        color: app.config.color,
    };
    let writer = || Writer::new(app.config.lang, theme, columns);
    match app.screen() {
        ScreenId::Source | ScreenId::TooSmall => input::source(app, writer()),
        ScreenId::Guide => input::guide(app, writer()),
        ScreenId::Location => input::location(app, writer()),
        ScreenId::Loading => input::loading(app, writer()),
        ScreenId::Stale => input::stale(app, writer()),
        ScreenId::Devices => devices::page(app, writer()),
        ScreenId::Confirm => confirm::page(app, writer()),
        ScreenId::Writing => result::writing(app, writer()),
        ScreenId::Result => result::page(app, writer()),
        ScreenId::Error => error::page(app, writer()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Config, Environment, Event, Method};
    use crate::format::width;
    use crate::text::{GuideItem, Lang, guide};
    use crate::theme::ColorMode;
    use dualbooth_core::elevate::Elevator;
    use dualbooth_core::protocol::{
        DeviceResult, HelperEvent, PowerResult, ReconnectResult, ServiceResult, ServicesResult,
        VERSION,
    };
    use dualbooth_core::{
        Adapter, BdAddr, BluezAdapter, BluezState, BtKeyboard, ConnectState, Device, DeviceKeys,
        DeviceKind, LoadError, Loaded, Reason, Secret16, Side, StaleReason, Unwritable,
    };
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode::{self, Char, Down, Enter, Esc, Right};

    const ADAPTER: BdAddr = BdAddr::new([0x0a, 0x1b, 0x2c, 0, 0, 1]);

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

    /// 画面の全行。どの行も幅に収まっていること（はみ出した分は黙って捨てられる）を確かめる。
    fn check(app: &App, size: (u16, u16)) -> String {
        let page = build(app, size.0);
        let view = page.layout(size.1);
        let theme = Theme {
            color: app.config.color,
        };
        let rows = page.rows(app.config.lang, theme, size.0, &view);
        assert_eq!(rows.len(), usize::from(size.1), "{:?}", app.screen());
        for line in rows.iter().chain(&page.body) {
            let line = line.to_string();
            let limit = usize::from(size.0);
            assert!(width(&line) <= limit, "{:?}: {line}", app.screen());
        }
        let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
        terminal.draw(|frame| draw(app, frame)).unwrap();
        let body: Vec<String> = page.body.iter().map(ToString::to_string).collect();
        let text = body.join("\n");
        assert!(!text.to_lowercase().contains("abab"), "鍵が出ている");
        text
    }

    fn press(app: &mut App, codes: &[KeyCode]) {
        for &code in codes {
            app.update(Event::Key(code.into()));
        }
    }

    #[test]
    fn every_screen_fits_in_both_languages_and_sizes() {
        for lang in [Lang::Ja, Lang::En] {
            for size in [(80, 24), (120, 40)] {
                walk(lang, size);
            }
        }
    }

    /// 主な画面をひと通り進みながら確かめる。
    fn walk(lang: Lang, size: (u16, u16)) {
        let mut app = app(lang, size);
        check(&app, size);
        press(&mut app, &[Char('?')]);
        check(&app, size);
        press(&mut app, &[Esc, Enter]);
        check(&app, size);
        press(&mut app, &[Down]);
        app.update(Event::Paste("/長い/パス".repeat(20)));
        check(&app, size);
        press(&mut app, &[Enter]);
        check(&app, size);
        app.update(Event::Loaded(Ok(loaded())));
        check(&app, size);
        press(&mut app, &[Right, Enter]);
        app.update(Event::Bluez(Some(BluezState::default())));
        app.update(Event::Keyboards(vec![BtKeyboard {
            name: "キーボード ".repeat(12),
            address: Some(BdAddr::new([0xc0, 0xff, 0xee, 0, 0, 2])),
        }]));
        press(&mut app, &[Enter]);
        check(&app, size);
        press(&mut app, &[Char(' '), Down, Char(' '), Down, Char(' ')]);
        check(&app, size);
        press(&mut app, &[Enter]);
        let shown = check(&app, size);
        for id in [TextId::WillReplaceIfExists, TextId::AdapterMissing] {
            assert!(shown.contains(text(lang, id)), "{id:?}");
        }
        press(&mut app, &[Right, Enter]);
        press(&mut app, &[Enter]);
        check(&app, size);
        app.update(Event::HelperExited {
            code: Some(126),
            ready_seen: false,
            done_seen: false,
        });
        check(&app, size);
        press(&mut app, &[Enter]);

        let ids: Vec<_> = app.selected();
        let results = [
            (DeviceResult::Replaced, Some(ServicesResult::DroppedKind)),
            (DeviceResult::AlreadyExists, None),
            (DeviceResult::Failed, None),
        ];
        let mut events = vec![HelperEvent::Ready { version: VERSION }];
        for (id, (result, services)) in ids.iter().zip(results) {
            events.push(HelperEvent::Device {
                adapter: id.0,
                address: id.1,
                result,
                backup: Some(format!(
                    "/var/lib/dualbooth/backups/20261224T093000Z/{}/{}/info",
                    id.0, id.1
                )),
                services,
            });
        }
        events.push(HelperEvent::Service {
            result: ServiceResult::StartFailed,
            retry_scheduled: Some(true),
        });
        events.push(HelperEvent::Restore {
            script: "/var/lib/dualbooth/backups/20261224T093000Z/restore.sh".into(),
        });
        events.push(HelperEvent::Power {
            result: PowerResult::Timeout,
        });
        for result in [ReconnectResult::Trying, ReconnectResult::Failed] {
            events.push(HelperEvent::Reconnect {
                address: ids[0].1,
                result,
            });
        }
        events.push(HelperEvent::Done);
        for event in events {
            app.update(Event::Helper(event));
            check(&app, size);
        }
        let shown = check(&app, size);
        let restore = "pkexec sh /var/lib/dualbooth/backups/20261224T093000Z/restore.sh".to_owned();
        assert!(shown.lines().any(|l| l == restore), "1 行で示す");
        assert!(
            shown
                .lines()
                .any(|l| l == "/var/lib/dualbooth/backups/20261224T093000Z")
        );
        press(&mut app, &[Esc]);
        // 前回の結果への案内が増えても、キー案内が収まる。
        check(&app, size);
    }

    fn replaced(address: BdAddr, date: &str) -> HelperEvent {
        HelperEvent::Device {
            adapter: ADAPTER,
            address,
            result: DeviceResult::Replaced,
            backup: Some(format!(
                "/var/lib/dualbooth/backups/{date}/{ADAPTER}/{address}/info"
            )),
            services: Some(ServicesResult::DroppedKind),
        }
    }

    #[test]
    fn repeated_replacements_show_how_to_return_to_the_first_settings() {
        for lang in [Lang::Ja, Lang::En] {
            let size = (80, 24);
            let mut app = app(lang, size);
            press(&mut app, &[Enter, Enter]);
            app.update(Event::Loaded(Ok(loaded())));
            press(&mut app, &[Right, Enter, Char(' ')]);
            let address = app.selected()[0].1;
            for date in ["20261224T090000Z", "20261224T100000Z"] {
                press(&mut app, &[Enter, Right, Enter]);
                let service = HelperEvent::Service {
                    result: ServiceResult::Restarted,
                    retry_scheduled: None,
                };
                let connected = HelperEvent::Reconnect {
                    address,
                    result: ReconnectResult::Connected,
                };
                let ready = HelperEvent::Ready { version: VERSION };
                for event in [ready, replaced(address, date), service] {
                    app.update(Event::Helper(event));
                }
                assert!(check(&app, size).contains(text(lang, TextId::HeadingFirstConnect)));
                app.update(Event::Helper(connected));
                app.update(Event::Helper(HelperEvent::Done));
                if date.contains("T09") {
                    let targets = text(lang, TextId::UndoTargets).to_owned() + ":";
                    assert!(!check(&app, size).contains(&targets), "1 回なら対象は自明");
                    press(&mut app, &[Esc]);
                }
            }
            let shown = check(&app, size);
            // つながったデバイスには、もう何も求めない。
            assert!(shown.contains(text(lang, TextId::FirstConnectDone)));
            assert!(!shown.contains(text(lang, TextId::FirstConnect)));
            let squeeze = |s: &str| s.split_whitespace().collect::<String>();
            let order = squeeze(text(lang, TextId::RestoreInOrder));
            assert!(squeeze(&shown).contains(&order));
            let lines: Vec<&str> = shown.lines().collect();
            let position = |line: &str| lines.iter().position(|l| *l == line);
            let root = "/var/lib/dualbooth/backups";
            let newer = position(&format!("pkexec sh {root}/20261224T100000Z/restore.sh"));
            let older = position(&format!("pkexec sh {root}/20261224T090000Z/restore.sh"));
            assert!(newer.is_some() && newer < older, "新しいものから戻す");
            assert!(position(&format!("{root}/20261224T090000Z")).is_some());
            assert_eq!(position(&format!("{root}/20261224T100000Z")), None);
        }
    }

    /// 固定の部分も含む、画面の全行。
    fn screen(app: &App) -> String {
        let page = build(app, 80);
        let theme = Theme {
            color: app.config.color,
        };
        let rows = page.rows(app.config.lang, theme, 80, &page.layout(200));
        rows.iter().map(|l| l.to_string() + "\n").collect()
    }

    /// 1 台を選んで書き込むだけの実行を 2 回行い、結果を順に `first`、`second` とする。
    fn written_twice(lang: Lang, first: HelperEvent, second: DeviceResult) -> App {
        let mut app = app(lang, (80, 24));
        press(&mut app, &[Enter, Enter]);
        app.update(Event::Loaded(Ok(loaded())));
        press(&mut app, &[Right, Enter, Char(' ')]);
        let second = HelperEvent::Device {
            adapter: ADAPTER,
            address: BdAddr::new([0xc0, 0xff, 0xee, 0, 0, 1]),
            result: second,
            backup: None,
            services: None,
        };
        for result in [first, second] {
            press(&mut app, &[Enter, Right, Right, Enter]);
            let skipped = HelperEvent::Service {
                result: ServiceResult::Skipped,
                retry_scheduled: None,
            };
            let ready = HelperEvent::Ready { version: VERSION };
            for event in [ready, result, skipped, HelperEvent::Done] {
                app.update(Event::Helper(event));
            }
            app.update(Event::HelperExited {
                code: Some(0),
                ready_seen: true,
                done_seen: true,
            });
            assert_eq!(app.screen(), ScreenId::Result);
            check(&app, (80, 24));
            press(&mut app, &[Esc]);
        }
        app
    }

    #[test]
    fn a_later_failure_does_not_hide_the_earlier_success() {
        let address = BdAddr::new([0xc0, 0xff, 0xee, 0, 0, 1]);
        let created = HelperEvent::Device {
            adapter: ADAPTER,
            address,
            result: DeviceResult::Created,
            backup: None,
            services: None,
        };
        let replaced = replaced(address, "20261224T090000Z");
        for lang in [Lang::Ja, Lang::En] {
            for first in [&created, &replaced] {
                for second in [DeviceResult::Failed, DeviceResult::AlreadyExists] {
                    let mut app = written_twice(lang, first.clone(), second);
                    let has = |shown: &str, id| shown.contains(text(lang, id));
                    assert!(has(&screen(&app), TextId::AlreadyWritten), "一覧の詳細");
                    press(&mut app, &[Char('r')]);
                    let shown = screen(&app);
                    assert!(has(&shown, TextId::FirstConnectAfterRestart));
                    assert!(!shown.contains("bluetoothctl"));
                    assert!(has(&shown, TextId::SummaryNotWritten));
                    assert!(has(&shown, TextId::Retry));
                    let was_dropped = *first == replaced;
                    assert_eq!(has(&shown, TextId::ServicesNotKept), was_dropped);
                    assert!(has(&shown, TextId::SummaryStillWritten));
                    assert!(has(&shown, TextId::ResultStillWritten));
                    if second == DeviceResult::Failed {
                        assert!(has(&shown, TextId::ResultFailed));
                    }
                }
            }
        }
        for (lang, original) in [(Lang::Ja, "元の設定"), (Lang::En, "old settings")] {
            assert!(!text(lang, TextId::ResultFailed).contains(original));
        }
    }

    /// `count` 台を読み込み、すべて選んで［書き込んで再起動］を選んだところ。
    fn write_all(lang: Lang, count: u8, name: &str) -> App {
        let device = |last: u8| Device {
            address: BdAddr::new([0x0a, 0x1b, 0x2c, 0, 1, last]),
            name: Some(format!("{last:02} {name}")),
            kind: DeviceKind::Classic,
            keys: DeviceKeys {
                link_key: Some(Secret16::new([0xab; 16])),
                le: None,
            },
            problems: vec![],
        };
        let mut app = app(lang, (80, 24));
        press(&mut app, &[Enter, Enter]);
        app.update(Event::Loaded(Ok(Loaded {
            adapters: vec![Adapter {
                address: ADAPTER,
                devices: (0..count).map(device).collect(),
            }],
            stale: vec![],
            applied_log_entries: 0,
        })));
        press(&mut app, &[Char(' '), Down].repeat(usize::from(count)));
        press(&mut app, &[Enter, Right, Enter]);
        app.update(Event::Helper(HelperEvent::Ready { version: VERSION }));
        app
    }

    /// 結果を受け取り、`done` の直前まで進める。先頭の `failed` 台は書けなかった。
    fn results(app: &mut App, failed: usize, undos: usize, service: ServiceResult) {
        for (i, id) in app.selected().into_iter().enumerate() {
            let is_replaced = (failed..failed + undos).contains(&i);
            // 日時を変え、何回かに分けて置き換えたことにする。
            let backup = is_replaced.then(|| {
                let date = format!("202612{:02}T093000Z", 10 + i);
                format!("/var/lib/dualbooth/backups/{date}/{}/{}/info", id.0, id.1)
            });
            app.update(Event::Helper(HelperEvent::Device {
                adapter: id.0,
                address: id.1,
                result: if i < failed {
                    DeviceResult::Failed
                } else if is_replaced {
                    DeviceResult::Replaced
                } else {
                    DeviceResult::Created
                },
                backup,
                services: is_replaced.then_some(ServicesResult::None),
            }));
        }
        app.update(Event::Helper(HelperEvent::Service {
            result: service,
            retry_scheduled: (service == ServiceResult::StartFailed).then_some(true),
        }));
    }

    fn squeeze(s: &str) -> String {
        s.split_whitespace().collect()
    }

    /// スクロールしないで見える本文。折り返しの影響を受けないよう、空白を除く。
    fn first_screen(app: &App) -> String {
        let page = build(app, 80);
        let height = page.layout(24).visible();
        assert_eq!(height, 17);
        let lines: Vec<String> = page.body.iter().map(ToString::to_string).collect();
        squeeze(&lines[..lines.len().min(height)].concat())
    }

    /// 今すること、書けなかった台数と名前、戻し方が、1 画面目に出る。
    #[test]
    fn what_to_do_now_fits_the_first_screen() {
        use TextId::*;
        let done = |app: &mut App| {
            app.update(Event::Helper(HelperEvent::Done));
        };
        let connect = |app: &mut App, state| {
            let devices: Vec<_> = app.connection_targets().collect();
            for device in devices {
                app.update(Event::Connect {
                    session: 1,
                    device,
                    state,
                });
            }
        };
        type Finish<'a> = &'a dyn Fn(&mut App);
        let finished = |state| {
            move |app: &mut App| {
                done(app);
                connect(app, state);
                app.update(Event::ConnectFinished { session: 1 });
            }
        };
        let failed = finished(ConnectState::Failed);
        let unavailable = finished(ConnectState::Unavailable);
        let power_off = finished(ConnectState::PowerOff);
        let connected = finished(ConnectState::Ready);
        let rejected = finished(ConnectState::KeyRejected);
        let not_found = finished(ConnectState::NotFound);
        let both = |app: &mut App| {
            done(app);
            connect(app, ConnectState::KeyRejected);
            let device = app.connection_targets().last().unwrap();
            app.update(Event::Connect {
                session: 1,
                device,
                state: ConnectState::NotFound,
            });
            app.update(Event::ConnectFinished { session: 1 });
        };
        let trying = |app: &mut App| {
            done(app);
            connect(app, ConnectState::Connecting);
        };
        let power_lost = |app: &mut App| {
            app.update(Event::Helper(HelperEvent::Power {
                result: PowerResult::Timeout,
            }));
            done(app);
        };
        let not_back = |app: &mut App| {
            for result in [ReconnectResult::Trying, ReconnectResult::Failed] {
                app.update(Event::Helper(HelperEvent::Reconnect {
                    address: BdAddr::new([0x0a, 0x1b, 0x2c, 0, 9, 9]),
                    result,
                }));
            }
        };
        let restarted = ServiceResult::Restarted;
        let cases: [(ServiceResult, Finish<'_>, &[TextId]); 12] = [
            (
                ServiceResult::Skipped,
                &done,
                &[FirstConnectAfterRestart, RestartToConnect],
            ),
            (
                ServiceResult::StartFailed,
                &done,
                &[FirstConnectAfterRestart, RestartToConnect],
            ),
            (restarted, &|_| (), &[FirstConnectSoon]),
            (restarted, &trying, &[FirstConnect]),
            (restarted, &failed, &[FirstConnectPending, FirstConnectHelp]),
            (restarted, &unavailable, &[FirstConnectManually]),
            (restarted, &power_off, &[FirstConnectPowerOff]),
            (
                restarted,
                &power_lost,
                &[FirstConnectPowerOff, PowerNotRestored],
            ),
            (restarted, &connected, &[FirstConnectDone]),
            (
                restarted,
                &rejected,
                &[FirstConnectKeyRejected, KeyRejectedHelp],
            ),
            (restarted, &not_found, &[FirstConnectNotFound]),
            (
                restarted,
                &both,
                &[
                    FirstConnectKeyRejected,
                    KeyRejectedHelp,
                    FirstConnectNotFound,
                ],
            ),
        ];
        let long = "とても長い名前 and long ".repeat(6);
        for lang in [Lang::Ja, Lang::En] {
            for (count, unwritten) in [(1, 0), (3, 0), (4, 1), (50, 0), (50, 3)] {
                for name in ["Mouse", &long] {
                    for undos in 0..=2.min(count - unwritten) {
                        for (service, finish, expected) in &cases {
                            for has_missing in [false, true] {
                                // 行数の多いほうだけを確かめれば足りる。
                                if count == 50 && !has_missing {
                                    continue;
                                }
                                // 1 台では、2 つの状態は混ざらない。
                                if count == 1 && expected.len() == 3 {
                                    continue;
                                }
                                let mut app = write_all(lang, count as u8, name);
                                results(&mut app, unwritten, undos, *service);
                                if has_missing {
                                    not_back(&mut app);
                                }
                                finish(&mut app);
                                check(&app, (80, 24));
                                let shown = first_screen(&app);
                                let context = || {
                                    format!(
                                        "{lang:?} {count} {unwritten} {undos} {expected:?} {has_missing}\n{}",
                                        screen(&app)
                                    )
                                };
                                let has = |s: &str| shown.contains(&squeeze(s));
                                for &id in *expected {
                                    assert!(has(text(lang, id)), "{id:?} {}", context());
                                }
                                if unwritten > 0 {
                                    let count = crate::format::device_count(lang, unwritten);
                                    let label = text(lang, SummaryNotWritten);
                                    assert!(has(&format!("{label}: {count}")), "{}", context());
                                    let name = format!("00 {name}");
                                    let name = crate::format::short_name(lang, Some(&name));
                                    assert!(has(&name), "{}", context());
                                }
                                let command = "/restore.sh";
                                match undos {
                                    0 => assert!(!has(command)),
                                    1 => assert!(has(command), "{}", context()),
                                    _ => {
                                        let below = crate::format::fill(
                                            lang,
                                            RestoreManyBelow,
                                            &[&undos.to_string()],
                                        );
                                        assert!(has(&below), "{}", context());
                                        // 説明なしに、一部だけが見えてはいけない。
                                        let order = has(text(lang, RestoreInOrder));
                                        assert!(!has(command) || order, "{}", context());
                                    }
                                }
                                // 手動のコマンドは、アプリから接続できないときだけ。
                                assert_eq!(
                                    screen(&app).contains("bluetoothctl connect"),
                                    expected.contains(&FirstConnectManually)
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_device_being_connected_is_named() {
        for lang in [Lang::Ja, Lang::En] {
            let mut app = write_all(lang, 3, "Mouse");
            results(&mut app, 0, 0, ServiceResult::Restarted);
            app.update(Event::Helper(HelperEvent::Done));
            let targets: Vec<_> = app.connection_targets().collect();
            for (device, state) in [
                (targets[0], ConnectState::Connected),
                (targets[1], ConnectState::Connecting),
            ] {
                app.update(Event::Connect {
                    session: 1,
                    device,
                    state,
                });
            }
            let left = crate::format::device_count(lang, 2);
            let now = crate::format::fill(lang, TextId::FirstConnectNow, &["01 Mouse", &left]);
            assert!(first_screen(&app).contains(&squeeze(&now)));
            // 接続中、済んでいないもの、済んだものの順。
            let body = check(&app, (80, 24));
            let rows: Vec<&str> = body.lines().filter(|l| l.starts_with("- 0")).collect();
            let states = [
                TextId::Connecting,
                TextId::ConnectWaiting,
                TextId::Reconnected,
            ];
            let names = ["01", "02", "00"];
            for ((row, id), name) in rows.iter().zip(states).zip(names) {
                assert_eq!(*row, format!("- {name} Mouse: {}", text(lang, id)));
            }
        }
    }

    /// 新規の全台に接続を試し終え、順に `states` になったところ。
    fn tried(lang: Lang, systemd: bool, states: &[ConnectState]) -> App {
        let mut app = write_all(lang, states.len() as u8, "Mouse");
        app.env.systemd = systemd;
        if systemd {
            results(&mut app, 0, 0, ServiceResult::Restarted);
            app.update(Event::Helper(HelperEvent::Done));
        } else {
            results(&mut app, 0, 0, ServiceResult::Skipped);
            app.update(Event::Helper(HelperEvent::Done));
            press(&mut app, &[Right, Enter]);
        }
        let targets: Vec<_> = app.connection_targets().collect();
        for (device, &state) in targets.into_iter().zip(states) {
            app.update(Event::Connect {
                session: 1,
                device,
                state,
            });
        }
        app.update(Event::ConnectFinished { session: 1 });
        app
    }

    #[test]
    fn what_cannot_be_solved_by_power_has_its_own_help() {
        use ConnectState::{Failed, KeyRejected, NotFound};
        use TextId::*;
        for lang in [Lang::Ja, Lang::En] {
            let cases: [(&[ConnectState], &[TextId], &[TextId]); 5] = [
                (
                    &[KeyRejected],
                    &[FirstConnectKeyRejected, KeyRejectedHelp],
                    &[FirstConnectPending, FirstConnectHelp, NotFoundHelp],
                ),
                (
                    &[NotFound],
                    &[FirstConnectNotFound],
                    &[FirstConnectPending, NotFoundHelp, KeyRejectedHelp],
                ),
                (
                    &[KeyRejected, NotFound],
                    &[
                        FirstConnectKeyRejected,
                        KeyRejectedHelp,
                        FirstConnectNotFound,
                    ],
                    &[FirstConnectPending, NotFoundHelp],
                ),
                (
                    &[KeyRejected, Failed],
                    &[FirstConnectPending, FirstConnectHelp, KeyRejectedHelp],
                    &[FirstConnectKeyRejected, NotFoundHelp],
                ),
                (
                    &[Failed, NotFound],
                    &[FirstConnectPending, NotFoundHelp],
                    &[FirstConnectNotFound, KeyRejectedHelp],
                ),
            ];
            for (states, shown_ids, hidden) in cases {
                let app = tried(lang, true, states);
                check(&app, (80, 24));
                let shown = squeeze(&screen(&app));
                let count = |id| shown.matches(&squeeze(text(lang, id))).count();
                for &id in shown_ids {
                    assert_eq!(count(id), 1, "{id:?} {}", screen(&app));
                }
                for &id in hidden {
                    assert_eq!(count(id), 0, "{id:?} {}", screen(&app));
                }
            }
        }
    }

    #[test]
    fn a_manual_restart_is_not_demanded_after_trying_to_connect() {
        use ConnectState::{Connected, Failed, NotFound};
        use TextId::*;
        let command = "rc-service bluetooth restart";
        for lang in [Lang::Ja, Lang::En] {
            let has = |app: &App, id| squeeze(&screen(app)).contains(&squeeze(text(lang, id)));
            let mut app = write_all(lang, 1, "Mouse");
            app.env.systemd = false;
            results(&mut app, 0, 0, ServiceResult::Skipped);
            app.update(Event::Helper(HelperEvent::Done));
            assert!(has(&app, ServiceSkipped) && has(&app, RestartManually));
            assert!(!has(&app, RestartIfNotDone));

            let app = tried(lang, false, &[Failed]);
            check(&app, (80, 24));
            assert!(has(&app, RestartIfNotDone) && has(&app, RestartManuallyOther));
            assert!(!has(&app, ServiceSkipped) && !has(&app, RestartManually));
            assert!(screen(&app).contains(command));

            let app = tried(lang, false, &[NotFound]);
            assert!(has(&app, FirstConnectNotFoundManual));
            assert!(!has(&app, FirstConnectNotFound));

            let app = tried(lang, false, &[Connected]);
            check(&app, (80, 24));
            assert!(has(&app, FirstConnectDone));
            assert!(!has(&app, RestartIfNotDone) && !has(&app, ServiceSkipped));
            assert!(!has(&app, ServiceNotNeeded) && !screen(&app).contains(command));
        }
    }

    #[test]
    fn a_device_that_did_not_return_comes_before_the_completion() {
        for lang in [Lang::Ja, Lang::En] {
            let mut app = write_all(lang, 1, "Mouse");
            results(&mut app, 0, 0, ServiceResult::Restarted);
            let target = app.connection_targets().next().unwrap();
            let other = BdAddr::new([0x0a, 0x1b, 0x2c, 0, 9, 9]);
            for (address, result) in [
                (target.1, ReconnectResult::Connected),
                (other, ReconnectResult::Trying),
            ] {
                app.update(Event::Helper(HelperEvent::Reconnect { address, result }));
            }
            let done = text(lang, TextId::FirstConnectDone);
            assert!(!screen(&app).contains(done));
            app.update(Event::Helper(HelperEvent::Reconnect {
                address: other,
                result: ReconnectResult::Failed,
            }));
            app.update(Event::Helper(HelperEvent::Done));
            let body = check(&app, (80, 24));
            let position = |s: &str| body.lines().position(|l| l == s);
            let wake = position(&format!("! {}", text(lang, TextId::WakeDeviceHelp)));
            assert!(wake.is_some() && wake < position(done), "{body}");
        }
    }

    #[test]
    fn waiting_in_line_is_shown_only_while_it_moves() {
        for lang in [Lang::Ja, Lang::En] {
            let row = |id| format!("- 00 Mouse: {}", text(lang, id));
            let has = |app: &App, id| check(app, (80, 24)).lines().any(|l| l == row(id));
            let mut app = write_all(lang, 1, "Mouse");
            results(&mut app, 0, 0, ServiceResult::Restarted);
            assert!(has(&app, TextId::ConnectWaiting), "補助コマンドの終了待ち");
            app.update(Event::Helper(HelperEvent::Done));
            assert!(has(&app, TextId::ConnectWaiting));
            press(&mut app, &[Right, Enter]);
            assert!(has(&app, TextId::ConnectNotYet), "やめた後");
        }
    }

    #[test]
    fn the_undo_heading_is_shown_only_for_several_commands() {
        for lang in [Lang::Ja, Lang::En] {
            for undos in [1, 2] {
                let mut app = write_all(lang, 3, "Mouse");
                results(&mut app, 0, undos, ServiceResult::Restarted);
                let body = check(&app, (80, 24));
                let lines: Vec<&str> = body.lines().collect();
                let heading = text(lang, TextId::HeadingUndo);
                assert_eq!(lines.contains(&heading), undos > 1, "{body}");
                let backup = lines
                    .iter()
                    .position(|l| *l == text(lang, TextId::BackupAt))
                    .unwrap();
                assert_eq!(lines[backup - 1].is_empty(), undos == 1, "{body}");
            }
        }
    }

    #[test]
    fn states_and_notices_fit_their_space() {
        use TextId::*;
        let long = "とても長い名前".repeat(20);
        let address = Some(BdAddr::new([0xff; 6]));
        for lang in [Lang::Ja, Lang::En] {
            for id in [
                ConnectWaiting,
                ConnectNotYet,
                Connecting,
                Reconnected,
                ConnectReady,
                ConnectFailed,
                ConnectKeyRejected,
                ConnectPowerOff,
                ConnectNotFound,
                ConnectUnavailable,
                Reconnecting,
                WakeDevice,
            ] {
                assert!(width(text(lang, id)) <= 34, "{id:?}");
                for address in [None, address] {
                    let row = crate::format::state_row(lang, Some(&long), address, id);
                    assert!(width(&row) <= 78, "{row}");
                }
            }
            // 知らせは 2 行まで。
            for id in [
                QuitPending,
                ConnectPending,
                SelectionReduced,
                UnwrittenNotListed,
            ] {
                let filled = crate::format::fill(lang, id, &["50 devices"]);
                assert!(crate::format::wrap(&filled, 76).len() <= 2, "{id:?}");
            }
        }
    }

    #[test]
    fn the_confirmation_starts_with_what_must_be_known() {
        use TextId::*;
        let long = "とても長い名前 and long ".repeat(6);
        let helper = "/home/user/dualbooth/target/debug/dualbooth-helper";
        for lang in [Lang::Ja, Lang::En] {
            // ラベルと合わせて、ちょうど 78 桁のパス。
            let label = width(text(lang, UntrustedHelper)) + 2;
            let path = format!("{}{helper}", "/x".repeat((78 - label - helper.len()) / 2));
            for count in [1, 3, 50] {
                for name in ["Mouse", &long] {
                    for paired in [Some(false), Some(true), None] {
                        let mut app = write_all(lang, count, name);
                        app.update(Event::HelperExited {
                            code: Some(1),
                            ready_seen: true,
                            done_seen: false,
                        });
                        app.env.untrusted_helper = Some(path.clone().into());
                        press(&mut app, &[Esc]);
                        assert_eq!(app.screen(), ScreenId::Confirm);
                        let ids = app.selected();
                        app.update(Event::Bluez(paired.map(|paired| {
                            BluezState {
                                adapters: vec![BluezAdapter {
                                    address: ADAPTER,
                                    path: "/org/bluez/hci0".into(),
                                    powered: true,
                                }],
                                devices: ids
                                    .iter()
                                    .filter(|_| paired)
                                    .map(|id| dualbooth_core::BluezDevice {
                                        adapter: id.0,
                                        address: id.1,
                                        name: None,
                                        paired: true,
                                        connected: false,
                                        path: String::new(),
                                    })
                                    .collect(),
                            }
                        })));
                        app.update(Event::Keyboards(vec![BtKeyboard {
                            name: long.clone(),
                            address: Some(ids[0].1),
                        }]));
                        check(&app, (80, 24));
                        let shown = first_screen(&app);
                        let context = || format!("{lang:?} {count} {paired:?}\n{}", screen(&app));
                        let has = |s: &str| shown.contains(&squeeze(s));
                        let mut expected =
                            vec![ChooseWorkingInWindows, UntrustedHelperNote, KeyboardInUse];
                        expected.push(KeyboardIsTarget);
                        let may_replace = paired != Some(false);
                        if may_replace {
                            expected.extend([RepairedInLinux, ReplaceLoses, KeepsServices]);
                        } else {
                            assert!(!has(text(lang, RepairedInLinux)), "{}", context());
                        }
                        for id in expected {
                            assert!(has(text(lang, id)), "{id:?} {}", context());
                        }
                        assert!(has(&path), "{}", context());
                        let name = crate::format::short_name(lang, Some(&format!("00 {name}")));
                        assert!(has(&name), "{}", context());
                        let keyboard = crate::format::short_name(lang, Some(&long));
                        assert!(has(&keyboard), "{}", context());
                    }
                }
            }
        }
    }

    #[test]
    fn a_sudden_end_shows_how_to_undo() {
        for lang in [Lang::Ja, Lang::En] {
            let size = (80, 24);
            let mut app = app(lang, size);
            press(&mut app, &[Enter, Enter]);
            app.update(Event::Loaded(Ok(loaded())));
            press(&mut app, &[Right, Enter, Char(' ')]);
            let address = app.selected()[0].1;
            press(&mut app, &[Enter, Right, Enter]);
            for event in [
                HelperEvent::Ready { version: VERSION },
                HelperEvent::Stage {
                    name: dualbooth_core::protocol::StageName::Writing,
                },
                replaced(address, "20261224T090000Z"),
            ] {
                app.update(Event::Helper(event));
            }
            app.update(Event::HelperExited {
                code: Some(137),
                ready_seen: true,
                done_seen: false,
            });
            let directory = "/var/lib/dualbooth/backups/20261224T090000Z";
            let command = format!("pkexec sh {directory}/restore.sh");
            let has_undo = |shown: &str| {
                shown.lines().any(|l| l == command) && shown.lines().any(|l| l == directory)
            };
            assert!(has_undo(&check(&app, size)));
            press(&mut app, &[Esc, Esc, Char('r')]);
            assert_eq!(app.screen(), ScreenId::Result);
            let shown = check(&app, size);
            assert!(has_undo(&shown));
            assert!(shown.contains("systemctl restart bluetooth"));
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
            for lang in [Lang::Ja, Lang::En] {
                let mut app = app(lang, (80, 24));
                press(&mut app, &[Enter, Enter]);
                app.update(Event::Loaded(Err(error.clone())));
                assert_eq!(app.screen(), ScreenId::Error);
                assert!(!check(&app, (80, 24)).contains("TimedOut"));
            }
        }
    }

    #[test]
    fn commands_stay_on_one_line() {
        for (i, method) in Method::ALL.into_iter().enumerate() {
            let mut app = app(Lang::Ja, (80, 24));
            press(&mut app, &[Down].repeat(i));
            press(&mut app, &[Char('?')]);
            let shown = check(&app, (80, 24));
            for item in guide(method) {
                if let GuideItem::Command(command) = item {
                    assert!(shown.lines().any(|l| l == *command), "{command}");
                }
            }
        }
    }

    #[test]
    fn the_status_is_shown_per_adapter() {
        let mut app = app(Lang::Ja, (80, 24));
        press(&mut app, &[Enter, Enter]);
        app.update(Event::Loaded(Ok(loaded())));
        press(&mut app, &[Right, Enter]);
        let missing = text(Lang::Ja, TextId::AdapterMissing);
        assert!(!check(&app, (80, 24)).contains(missing), "まだ分からない");
        app.update(Event::Bluez(Some(BluezState {
            adapters: vec![BluezAdapter {
                address: ADAPTER,
                path: "/org/bluez/hci0".into(),
                powered: true,
            }],
            devices: vec![],
        })));
        let shown = check(&app, (80, 24));
        assert!(!shown.contains(missing));
        assert!(shown.contains(text(Lang::Ja, TextId::StatusNotPaired)));
    }
}
