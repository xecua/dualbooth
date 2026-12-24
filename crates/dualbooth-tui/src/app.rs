//! 画面の状態遷移。入出力はせず、必要な処理は [`Effect`] として返す。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use dualbooth_core::elevate::Elevator;
use dualbooth_core::protocol::{
    self, DeviceRequest, DeviceResult, HelperEvent, PowerResult, PrepareCode, ReconnectResult,
    RejectCode, Request, ServiceResult, ServicesResult, StageName,
};
use dualbooth_core::{
    Adapter, BdAddr, BluezState, BtKeyboard, Device, LinuxStatus, LoadError, Loaded, Source,
    StaleReason,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::text::{Lang, TextId};
use crate::theme::{ColorMode, Role};
use crate::ui;

pub const MIN_WIDTH: u16 = 80;
pub const MIN_HEIGHT: u16 = 24;

/// （アダプター, デバイス）
pub type DeviceId = (BdAddr, BdAddr);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub lang: Lang,
    pub color: ColorMode,
    pub sandbox: bool,
}

/// 起動時に調べた、この PC の環境。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// マウント済みの Windows のドライブ。
    pub drives: Vec<PathBuf>,
    pub elevators: Vec<Elevator>,
    pub systemd: bool,
    /// root 以外が書き換えられる場所にある補助コマンド。
    pub untrusted_helper: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenId {
    Source,
    Guide,
    Location,
    Loading,
    Stale,
    Devices,
    Confirm,
    Writing,
    Result,
    Error,
    TooSmall,
}

#[derive(Debug, Clone)]
pub enum Event {
    Key(KeyEvent),
    Paste(String),
    Resize(u16, u16),
    Tick,
    Loaded(Result<Loaded, LoadError>),
    /// `None` は不明。
    Bluez(Option<BluezState>),
    Keyboards(Vec<BtKeyboard>),
    Helper(HelperEvent),
    /// 補助コマンドが終わった。起動できなかったときは、どれも偽で `code` が `None`。
    HelperExited {
        code: Option<i32>,
        ready_seen: bool,
        done_seen: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Load(Source),
    QueryBluez,
    ReadKeyboards,
    RunHelper {
        elevator: Elevator,
        request: Request,
    },
    Quit,
}

/// 接続情報の入手方法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    Drive,
    Hive,
    Reg,
}

impl Method {
    pub const ALL: [Self; 3] = [Self::Drive, Self::Hive, Self::Reg];

    fn source(self, path: PathBuf) -> Source {
        match self {
            Self::Drive => Source::WindowsDrive(path),
            Self::Hive => Source::SystemHive(path),
            Self::Reg => Source::RegFile(path),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    Back,
    Continue,
    WriteAndRestart,
    WriteOnly,
    RestartNow,
    Retry,
    ChooseElevator,
}

impl Button {
    pub fn label(self) -> TextId {
        match self {
            Self::Back => TextId::Back,
            Self::Continue => TextId::Continue,
            Self::WriteAndRestart => TextId::WriteAndRestart,
            Self::WriteOnly => TextId::WriteOnly,
            Self::RestartNow => TextId::RestartNow,
            Self::Retry => TextId::Retry,
            Self::ChooseElevator => TextId::ChooseElevator,
        }
    }
}

/// 場所の入力。方法ごとに残す。
#[derive(Debug, Clone, Default)]
pub(crate) struct Location {
    pub input: String,
    /// 入力欄の中での位置（文字数）。
    pub cursor: usize,
    /// 候補の番号。候補の数と同じなら入力欄。
    pub focus: usize,
    pub is_empty_error: bool,
    /// 選択を取り消してよいか確かめている、新しい読み込み元。
    pub pending: Option<Source>,
}

impl Location {
    fn insert(&mut self, s: &str) {
        for c in s.chars().filter(|c| !c.is_control()) {
            let at = self.byte_index(self.cursor);
            self.input.insert(at, c);
            self.cursor += 1;
        }
        self.is_empty_error = false;
    }

    fn remove(&mut self, index: usize) {
        if index < self.input.chars().count() {
            self.input.remove(self.byte_index(index));
        }
    }

    fn byte_index(&self, index: usize) -> usize {
        self.input
            .char_indices()
            .nth(index)
            .map_or(self.input.len(), |(i, _)| i)
    }

    fn on_input_key(&mut self, code: KeyCode) {
        let len = self.input.chars().count();
        match code {
            KeyCode::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.remove(self.cursor);
            }
            KeyCode::Delete => self.remove(self.cursor),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            _ => {}
        }
    }
}

pub(crate) struct Data {
    pub source: Source,
    pub adapters: Vec<Adapter>,
    pub stale: Vec<StaleReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    NothingSelected,
    /// 選んだ行は書き込めない。
    CannotWrite,
    /// 読み直しで選択から外れた台数。
    SelectionReduced(usize),
    /// 書き込み中は操作できない。
    NoInput,
}

/// 動作中の補助コマンド。
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub request: Request,
    /// 起動する前にいた画面。
    pub back: ScreenId,
    pub is_authenticated: bool,
    pub stage: Option<StageName>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written {
    pub result: DeviceResult,
    pub backup: Option<String>,
    pub services: Option<ServicesResult>,
}

/// 書き込みと再起動の結果。続けて書き込んでも、前の結果に足していく。
#[derive(Debug, Clone, Default)]
pub(crate) struct Outcome {
    pub devices: BTreeMap<DeviceId, Written>,
    pub scripts: Vec<String>,
    pub service: Option<(ServiceResult, bool)>,
    /// 直前の処理が、再起動だけだった。
    pub is_restart_only: bool,
    pub power: Option<PowerResult>,
    pub reconnect: Vec<(BdAddr, ReconnectResult)>,
    /// 補助コマンドの処理がすべて終わった。
    pub is_finished: bool,
    /// サービスの結果を返した後、最後まで進まずに終わった。
    pub has_died: bool,
}

impl Outcome {
    pub fn unwritten(&self) -> Vec<(DeviceId, DeviceResult)> {
        self.devices
            .iter()
            .filter(|(_, w)| !w.is_written())
            .map(|(&id, w)| (id, w.result))
            .collect()
    }

    pub fn written_count(&self) -> usize {
        self.devices.values().filter(|w| w.is_written()).count()
    }
}

impl Written {
    pub fn is_written(&self) -> bool {
        matches!(self.result, DeviceResult::Created | DeviceResult::Replaced)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    Load(LoadError),
    AuthCancelled,
    AuthFailed,
    NoElevator,
    HelperMissing,
    HelperVersion,
    HelperDied,
    Busy,
    Rejected,
    UnsafePath,
    Prepare(PrepareCode),
}

#[derive(Debug, Clone)]
pub(crate) struct ErrorState {
    pub failure: Failure,
    pub back: ScreenId,
    retry: RetryAction,
}

impl ErrorState {
    /// 読み込めなかった場所。
    pub fn load_path(&self) -> Option<&std::path::Path> {
        match &self.retry {
            RetryAction::Load(source) => Some(source.path()),
            RetryAction::Run(_) => None,
        }
    }

    /// 失敗した要求。
    pub fn request(&self) -> Option<&Request> {
        match &self.retry {
            RetryAction::Load(_) => None,
            RetryAction::Run(request) => Some(request),
        }
    }
}

#[derive(Debug, Clone)]
enum RetryAction {
    Load(Source),
    Run(Request),
}

pub struct App {
    pub(crate) config: Config,
    pub(crate) env: Environment,
    pub(crate) size: (u16, u16),
    pub(crate) ticks: usize,
    current: ScreenId,
    /// 取得手順を重ねて開いているときの、スクロール位置。
    pub(crate) guide: Option<usize>,
    /// ボタンのフォーカス。
    pub(crate) focus: usize,
    pub(crate) scroll: usize,
    pub(crate) notice: Option<Notice>,
    pub(crate) method: usize,
    locations: [Location; 3],
    pub(crate) loading: Option<Source>,
    /// 利用者が待つのをやめた読み込みの数。その結果は、届いても使わない。
    abandoned_loads: usize,
    pub(crate) data: Option<Data>,
    selected: BTreeSet<DeviceId>,
    /// 一覧でのフォーカス。アダプターをまたいで数えた番号。
    pub(crate) cursor: usize,
    pub(crate) bluez: Option<BluezState>,
    /// 書き込もうとして、登録があると分かったデバイス。
    known_paired: BTreeSet<DeviceId>,
    pub(crate) keyboards: Vec<BtKeyboard>,
    elevator: usize,
    pub(crate) run: Option<Run>,
    pub(crate) outcome: Outcome,
    pub(crate) error: Option<ErrorState>,
}

impl App {
    pub fn new(config: Config, env: Environment) -> Self {
        Self {
            config,
            env,
            size: (MIN_WIDTH, MIN_HEIGHT),
            ticks: 0,
            current: ScreenId::Source,
            guide: None,
            focus: 0,
            scroll: 0,
            notice: None,
            method: 0,
            locations: Default::default(),
            loading: None,
            abandoned_loads: 0,
            data: None,
            selected: BTreeSet::new(),
            cursor: 0,
            bluez: None,
            known_paired: BTreeSet::new(),
            keyboards: Vec::new(),
            elevator: 0,
            run: None,
            outcome: Outcome::default(),
            error: None,
        }
    }

    pub fn screen(&self) -> ScreenId {
        if self.size.0 < MIN_WIDTH || self.size.1 < MIN_HEIGHT {
            ScreenId::TooSmall
        } else if self.guide.is_some() {
            ScreenId::Guide
        } else {
            self.current
        }
    }

    /// 選んだ（アダプター, デバイス）。アドレス順。
    pub fn selected(&self) -> Vec<DeviceId> {
        self.selected.iter().copied().collect()
    }

    pub fn update(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Key(key) => self.on_key(key),
            Event::Paste(text) => {
                self.on_paste(&text);
                vec![]
            }
            Event::Resize(width, height) => {
                self.size = (width, height);
                self.scroll = self.scroll.min(ui::max_scroll(self));
                vec![]
            }
            Event::Tick => {
                self.ticks = self.ticks.wrapping_add(1);
                vec![]
            }
            Event::Loaded(result) => self.on_loaded(result),
            Event::Bluez(state) => {
                self.on_bluez(state);
                vec![]
            }
            Event::Keyboards(keyboards) => {
                self.keyboards = keyboards;
                vec![]
            }
            Event::Helper(event) => {
                self.on_helper(event);
                vec![]
            }
            Event::HelperExited {
                code,
                ready_seen,
                done_seen,
            } => {
                self.on_helper_exited(code, ready_seen, done_seen);
                vec![]
            }
        }
    }

    // ---- 描画が使う問い合わせ ----

    pub(crate) fn method(&self) -> Method {
        Method::ALL[self.method]
    }

    pub(crate) fn location(&self) -> &Location {
        &self.locations[self.method]
    }

    /// 場所の候補。C ドライブを読む方法のときだけある。
    pub(crate) fn drives(&self) -> &[PathBuf] {
        match self.method() {
            Method::Drive => &self.env.drives,
            _ => &[],
        }
    }

    pub(crate) fn is_input_focused(&self) -> bool {
        self.location().focus >= self.drives().len()
    }

    pub(crate) fn is_selected(&self, id: DeviceId) -> bool {
        self.selected.contains(&id)
    }

    pub(crate) fn devices(&self) -> impl Iterator<Item = (BdAddr, &Device)> {
        self.data
            .iter()
            .flat_map(|d| &d.adapters)
            .flat_map(|a| a.devices.iter().map(|d| (a.address, d)))
    }

    pub(crate) fn device(&self, (adapter, address): DeviceId) -> Option<&Device> {
        self.devices()
            .find(|(a, d)| *a == adapter && d.address == address)
            .map(|(_, d)| d)
    }

    pub(crate) fn status(&self, id: DeviceId) -> LinuxStatus {
        if self.known_paired.contains(&id) {
            return LinuxStatus::Paired;
        }
        self.bluez
            .as_ref()
            .map_or(LinuxStatus::Unknown, |b| b.status(id.0, id.1))
    }

    /// この PC の Linux で見つからないと分かっているアダプターか。
    pub(crate) fn is_adapter_missing(&self, adapter: BdAddr) -> bool {
        self.bluez
            .as_ref()
            .is_some_and(|b| b.adapter(adapter).is_none())
    }

    /// 選んだデバイスの中に、登録があるかもしれないものがあるか。
    pub(crate) fn may_replace(&self) -> bool {
        self.selected
            .iter()
            .any(|&id| self.status(id) != LinuxStatus::NotPaired)
    }

    pub(crate) fn is_keyboard_selected(&self) -> bool {
        self.keyboards
            .iter()
            .filter_map(|k| k.address)
            .any(|k| self.selected.iter().any(|&(_, device)| device == k))
    }

    pub(crate) fn elevator(&self) -> Option<Elevator> {
        self.env.elevators.get(self.elevator).copied()
    }

    /// 今の画面のボタン。
    pub(crate) fn buttons(&self) -> Vec<Button> {
        match self.current {
            ScreenId::Location if self.location().pending.is_some() => {
                vec![Button::Back, Button::Continue]
            }
            ScreenId::Stale => vec![Button::Back, Button::Continue],
            ScreenId::Confirm if self.env.systemd => {
                vec![Button::Back, Button::WriteAndRestart, Button::WriteOnly]
            }
            ScreenId::Confirm => vec![Button::Back, Button::WriteOnly],
            ScreenId::Result => {
                let mut buttons = vec![Button::Back];
                if self.outcome.is_finished && !self.outcome.unwritten().is_empty() {
                    buttons.push(Button::Retry);
                }
                if self.can_restart_now() {
                    buttons.push(Button::RestartNow);
                }
                buttons
            }
            ScreenId::Error => {
                let mut buttons = vec![Button::Retry];
                let failure = self.error.as_ref().map(|e| &e.failure);
                if matches!(failure, Some(Failure::AuthCancelled | Failure::AuthFailed))
                    && self.env.elevators.len() > 1
                {
                    buttons.push(Button::ChooseElevator);
                }
                buttons.push(Button::Back);
                buttons
            }
            _ => vec![],
        }
    }

    pub(crate) fn button_role(&self, button: Button) -> Role {
        match button {
            Button::WriteAndRestart if self.may_replace() => Role::Danger,
            Button::WriteAndRestart | Button::Continue => Role::Primary,
            // 主操作は 1 画面に 1 つなので、ほかに主操作があるときは副にする。
            Button::WriteOnly if self.env.systemd => Role::Secondary,
            Button::WriteOnly if self.may_replace() => Role::Danger,
            Button::WriteOnly | Button::Retry => Role::Primary,
            Button::RestartNow if self.outcome.unwritten().is_empty() => Role::Primary,
            Button::RestartNow | Button::Back | Button::ChooseElevator => Role::Secondary,
        }
    }

    fn can_restart_now(&self) -> bool {
        let is_restarted = matches!(
            self.outcome.service,
            Some((ServiceResult::Restarted, _)) | None
        );
        // 何も書いていなければ、サービスには触れていない。
        let is_needed = self.outcome.written_count() > 0
            || !matches!(self.outcome.service, Some((ServiceResult::Skipped, _)));
        self.env.systemd && self.outcome.is_finished && !is_restarted && is_needed
    }

    // ---- 画面の移動 ----

    fn enter(&mut self, screen: ScreenId) {
        self.current = screen;
        self.focus = 0;
        self.scroll = 0;
        self.notice = None;
    }

    fn fail(&mut self, failure: Failure, back: ScreenId, retry: RetryAction) {
        self.error = Some(ErrorState {
            failure,
            back,
            retry,
        });
        self.enter(ScreenId::Error);
    }

    // ---- キー ----

    fn on_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.kind == KeyEventKind::Release {
            return vec![];
        }
        let is_control = key.modifiers.contains(KeyModifiers::CONTROL);
        let is_quit = is_control && matches!(key.code, KeyCode::Char('c' | 'C'));
        if self.current == ScreenId::Writing {
            self.notice = Some(Notice::NoInput);
            return vec![];
        }
        if is_quit {
            return vec![Effect::Quit];
        }
        if self.screen() == ScreenId::TooSmall
            || is_control
            || key.modifiers.contains(KeyModifiers::ALT)
        {
            return vec![];
        }
        if let Some(scroll) = self.guide {
            return self.on_guide_key(key.code, scroll);
        }
        self.notice = None;

        let is_typing = self.current == ScreenId::Location
            && self.location().pending.is_none()
            && self.is_input_focused();
        match key.code {
            // Windows のファイル名に ? は使えないので、入力欄でも取得手順を開く。
            KeyCode::Char('?') => {
                self.guide = Some(0);
                return vec![];
            }
            KeyCode::Char('q') if !is_typing => return vec![Effect::Quit],
            _ => {}
        }

        match self.current {
            ScreenId::Source => self.on_source_key(key.code),
            ScreenId::Location if self.location().pending.is_none() => {
                return self.on_location_key(key.code);
            }
            ScreenId::Loading => {
                if key.code == KeyCode::Esc && self.loading.take().is_some() {
                    self.abandoned_loads += 1;
                    self.enter(ScreenId::Location);
                }
            }
            ScreenId::Devices => return self.on_devices_key(key.code),
            _ => return self.on_page_key(key.code),
        }
        vec![]
    }

    fn on_guide_key(&mut self, code: KeyCode, scroll: usize) -> Vec<Effect> {
        match code {
            KeyCode::Char('q') => return vec![Effect::Quit],
            KeyCode::Char('?') | KeyCode::Esc => self.guide = None,
            code => self.guide = Some(self.scrolled(code, scroll).unwrap_or(scroll)),
        }
        vec![]
    }

    /// スクロールのキーなら、新しい位置。
    fn scrolled(&self, code: KeyCode, scroll: usize) -> Option<usize> {
        let max = ui::max_scroll(self);
        let page = usize::from(self.size.1 / 2);
        Some(match code {
            KeyCode::Up => scroll.saturating_sub(1),
            KeyCode::Down => (scroll + 1).min(max),
            KeyCode::PageUp => scroll.saturating_sub(page),
            KeyCode::PageDown => (scroll + page).min(max),
            KeyCode::Home => 0,
            KeyCode::End => max,
            _ => return None,
        })
    }

    fn on_source_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up => self.method = self.method.saturating_sub(1),
            KeyCode::Down => self.method = (self.method + 1).min(Method::ALL.len() - 1),
            KeyCode::Enter => self.enter(ScreenId::Location),
            _ => {}
        }
    }

    fn on_location_key(&mut self, code: KeyCode) -> Vec<Effect> {
        let method = self.method();
        let drives = self.drives().to_vec();
        let location = &mut self.locations[self.method];
        location.is_empty_error = false;
        match code {
            KeyCode::Esc => self.enter(ScreenId::Source),
            KeyCode::Up => location.focus = location.focus.saturating_sub(1),
            KeyCode::Down => location.focus = (location.focus + 1).min(drives.len()),
            KeyCode::Enter => {
                let path = match drives.get(location.focus) {
                    Some(drive) => drive.clone(),
                    None if location.input.trim().is_empty() => {
                        location.is_empty_error = true;
                        return vec![];
                    }
                    None => PathBuf::from(&location.input),
                };
                let source = method.source(path);
                let is_other = self.data.as_ref().is_some_and(|d| d.source != source);
                if is_other && !self.selected.is_empty() {
                    self.locations[self.method].pending = Some(source);
                    self.focus = 0;
                    return vec![];
                }
                return self.load(source);
            }
            code if location.focus >= drives.len() => location.on_input_key(code),
            _ => {}
        }
        vec![]
    }

    fn on_paste(&mut self, text: &str) {
        let is_open = self.screen() == ScreenId::Location && self.location().pending.is_none();
        if is_open {
            let input = self.drives().len();
            let location = &mut self.locations[self.method];
            location.focus = input;
            location.insert(text);
        }
    }

    fn on_devices_key(&mut self, code: KeyCode) -> Vec<Effect> {
        let count = self.devices().count();
        let last = count.saturating_sub(1);
        let page = usize::from(self.size.1 / 2);
        match code {
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(last),
            KeyCode::PageUp => self.cursor = self.cursor.saturating_sub(page),
            KeyCode::PageDown => self.cursor = (self.cursor + page).min(last),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = last,
            KeyCode::Char(' ') => {
                let focused = self
                    .devices()
                    .nth(self.cursor)
                    .map(|(a, d)| ((a, d.address), d.is_writable()));
                match focused {
                    Some((id, true)) => {
                        if !self.selected.remove(&id) {
                            self.selected.insert(id);
                        }
                    }
                    Some((_, false)) => self.notice = Some(Notice::CannotWrite),
                    None => {}
                }
            }
            KeyCode::Char('r') if self.has_result() => self.enter(ScreenId::Result),
            KeyCode::Enter if self.selected.is_empty() => {
                self.notice = Some(Notice::NothingSelected);
            }
            KeyCode::Enter => return self.confirm(),
            KeyCode::Esc => self.enter(ScreenId::Location),
            _ => {}
        }
        vec![]
    }

    pub(crate) fn has_result(&self) -> bool {
        self.outcome.service.is_some()
    }

    fn confirm(&mut self) -> Vec<Effect> {
        self.enter(ScreenId::Confirm);
        vec![Effect::QueryBluez, Effect::ReadKeyboards]
    }

    /// 本文のスクロールとボタンだけがある画面。
    fn on_page_key(&mut self, code: KeyCode) -> Vec<Effect> {
        let buttons = self.buttons();
        match code {
            KeyCode::Left => self.focus = self.focus.saturating_sub(1),
            KeyCode::Right => {
                self.focus = (self.focus + 1).min(buttons.len().saturating_sub(1));
            }
            KeyCode::Enter => {
                if let Some(&button) = buttons.get(self.focus) {
                    return self.press(button);
                }
            }
            KeyCode::Esc => return self.press(Button::Back),
            code => self.scroll = self.scrolled(code, self.scroll).unwrap_or(self.scroll),
        }
        vec![]
    }

    fn press(&mut self, button: Button) -> Vec<Effect> {
        match button {
            Button::Back => match self.current {
                ScreenId::Location => {
                    self.locations[self.method].pending = None;
                    self.focus = 0;
                }
                ScreenId::Stale => self.enter(ScreenId::Location),
                ScreenId::Confirm => self.enter(ScreenId::Devices),
                ScreenId::Result => {
                    self.enter(ScreenId::Devices);
                    return vec![Effect::QueryBluez];
                }
                ScreenId::Error => {
                    let back = self.error.take().map_or(ScreenId::Source, |e| e.back);
                    self.enter(back);
                }
                _ => {}
            },
            Button::Continue => {
                if self.current == ScreenId::Stale {
                    self.enter(ScreenId::Devices);
                } else if let Some(source) = self.locations[self.method].pending.take() {
                    return self.load(source);
                }
            }
            Button::WriteAndRestart | Button::WriteOnly => {
                let request = self.write_request(button == Button::WriteAndRestart);
                return self.run_helper(request, ScreenId::Confirm);
            }
            Button::RestartNow => {
                let request = Request::Restart {
                    version: protocol::VERSION,
                };
                return self.run_helper(request, ScreenId::Result);
            }
            Button::ChooseElevator => {
                self.elevator = (self.elevator + 1) % self.env.elevators.len().max(1);
                self.focus = 0;
            }
            Button::Retry if self.current == ScreenId::Result => return self.retry_unwritten(),
            Button::Retry => {
                if let Some(error) = self.error.take() {
                    return match error.retry {
                        RetryAction::Load(source) => self.load(source),
                        RetryAction::Run(request) => self.run_helper(request, error.back),
                    };
                }
            }
        }
        vec![]
    }

    // ---- 読み込み ----

    fn load(&mut self, source: Source) -> Vec<Effect> {
        self.loading = Some(source.clone());
        self.enter(ScreenId::Loading);
        vec![Effect::Load(source)]
    }

    fn on_loaded(&mut self, result: Result<Loaded, LoadError>) -> Vec<Effect> {
        if self.abandoned_loads > 0 {
            self.abandoned_loads -= 1;
            return vec![];
        }
        let Some(source) = self.loading.take() else {
            return vec![];
        };
        let loaded = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                // 前に読み込んだ内容と選択は残す。
                let retry = RetryAction::Load(source);
                self.fail(Failure::Load(error), ScreenId::Location, retry);
                return vec![];
            }
        };
        let is_same = self.data.as_ref().is_some_and(|d| d.source == source);
        self.data = Some(Data {
            source,
            adapters: loaded.adapters,
            stale: loaded.stale,
        });
        let writable: BTreeSet<DeviceId> = self
            .devices()
            .filter(|(_, d)| d.is_writable())
            .map(|(a, d)| (a, d.address))
            .collect();
        let before = self.selected.len();
        self.selected.retain(|id| is_same && writable.contains(id));
        if !is_same {
            self.cursor = 0;
            if self.run.is_none() {
                self.outcome = Outcome::default();
            }
        }
        let count = self.devices().count();
        self.cursor = self.cursor.min(count.saturating_sub(1));

        let is_stale = self.data.as_ref().is_some_and(|d| !d.stale.is_empty());
        self.enter(if is_stale {
            ScreenId::Stale
        } else {
            ScreenId::Devices
        });
        let removed = before - self.selected.len();
        if is_same && removed > 0 {
            self.notice = Some(Notice::SelectionReduced(removed));
        }
        vec![Effect::QueryBluez]
    }

    fn on_bluez(&mut self, state: Option<BluezState>) {
        let statuses = |app: &Self| -> Vec<LinuxStatus> {
            app.selected.iter().map(|&id| app.status(id)).collect()
        };
        let before = statuses(self);
        self.bluez = state;
        // 確認している内容が変わったら、読み直さずに実行されないよう初期選択に戻す。
        if self.current == ScreenId::Confirm && statuses(self) != before {
            self.focus = 0;
        }
    }

    // ---- 書き込み ----

    fn write_request(&self, restart: bool) -> Request {
        let devices = self
            .selected
            .iter()
            .filter_map(|&id| {
                let device = self.device(id)?;
                // 登録があるか分からないときも、確認画面で置き換えを承認してもらっている。
                let replace = self.status(id) != LinuxStatus::NotPaired;
                Some(DeviceRequest::new(
                    id.0,
                    id.1,
                    device.name.clone(),
                    replace,
                    &device.keys,
                ))
            })
            .collect();
        Request::Write {
            version: protocol::VERSION,
            restart,
            devices,
        }
    }

    fn run_helper(&mut self, request: Request, back: ScreenId) -> Vec<Effect> {
        let retry = RetryAction::Run(request.clone());
        if self.run.is_some() {
            self.fail(Failure::Busy, back, retry);
            return vec![];
        }
        let Some(elevator) = self.elevator() else {
            self.fail(Failure::NoElevator, back, retry);
            return vec![];
        };
        self.run = Some(Run {
            request: request.clone(),
            back,
            is_authenticated: false,
            stage: None,
        });
        self.enter(ScreenId::Writing);
        vec![Effect::RunHelper { elevator, request }]
    }

    fn fail_run(&mut self, failure: Failure) {
        if let Some(run) = self.run.take() {
            self.fail(failure, run.back, RetryAction::Run(run.request));
        }
    }

    fn on_helper(&mut self, event: HelperEvent) {
        let Some(run) = &mut self.run else { return };
        match event {
            HelperEvent::Ready { version } if version == protocol::VERSION => {
                run.is_authenticated = true;
            }
            HelperEvent::Ready { .. } => self.fail_run(Failure::HelperVersion),
            HelperEvent::Busy => self.fail_run(Failure::Busy),
            HelperEvent::Rejected {
                code: RejectCode::UnsafePath,
            } => self.fail_run(Failure::UnsafePath),
            HelperEvent::Rejected { .. } => self.fail_run(Failure::Rejected),
            HelperEvent::PrepareFailed { code } => self.fail_run(Failure::Prepare(code)),
            HelperEvent::Stage { name } => {
                let is_first = run.stage.replace(name).is_none();
                if is_first && let Request::Write { devices, .. } = &run.request {
                    // ここからは、書き直すデバイスの前の結果は当てはまらない。
                    for device in devices {
                        let id = (device.adapter, device.address);
                        self.outcome.devices.remove(&id);
                    }
                }
            }
            HelperEvent::Device {
                adapter,
                address,
                result,
                backup,
                services,
            } => {
                let written = Written {
                    result,
                    backup,
                    services,
                };
                self.outcome.devices.insert((adapter, address), written);
            }
            HelperEvent::Service {
                result,
                retry_scheduled,
            } => {
                self.outcome.is_restart_only = matches!(run.request, Request::Restart { .. });
                self.outcome.service = Some((result, retry_scheduled.unwrap_or(false)));
                self.outcome.power = None;
                self.outcome.reconnect.clear();
                self.outcome.is_finished = false;
                self.outcome.has_died = false;
                if self.current == ScreenId::Writing {
                    self.enter(ScreenId::Result);
                }
            }
            HelperEvent::Restore { script } => {
                if !self.outcome.scripts.contains(&script) {
                    self.outcome.scripts.push(script);
                }
            }
            HelperEvent::Power { result } => self.outcome.power = Some(result),
            HelperEvent::Reconnect { address, result } => {
                let reconnect = &mut self.outcome.reconnect;
                match reconnect.iter_mut().find(|(a, _)| *a == address) {
                    Some(entry) => entry.1 = result,
                    None => reconnect.push((address, result)),
                }
            }
            HelperEvent::Done => self.finish_run(),
        }
    }

    fn finish_run(&mut self) {
        let Some(run) = self.run.take() else { return };
        self.outcome.is_finished = true;
        if let Request::Write { devices, .. } = &run.request {
            // 結果が届かなかったデバイスは、書けなかったものとして扱う。
            for device in devices {
                self.outcome
                    .devices
                    .entry((device.adapter, device.address))
                    .or_insert(Written {
                        result: DeviceResult::Failed,
                        backup: None,
                        services: None,
                    });
            }
        }
        if self.current == ScreenId::Writing {
            self.enter(ScreenId::Result);
        }
    }

    fn on_helper_exited(&mut self, code: Option<i32>, ready_seen: bool, done_seen: bool) {
        if self.run.is_none() {
            return;
        }
        if done_seen {
            self.finish_run();
        } else if !ready_seen {
            // 鍵は ready の後に渡すので、何も書かれていない。
            let can_cancel = matches!(self.elevator(), Some(Elevator::Pkexec | Elevator::Sandbox));
            self.fail_run(match code {
                None => Failure::HelperMissing,
                Some(126) if can_cancel => Failure::AuthCancelled,
                Some(_) => Failure::AuthFailed,
            });
        } else if self.current == ScreenId::Writing {
            self.fail_run(Failure::HelperDied);
        } else {
            // 結果は既に見せているので、消さずに知らせる。
            self.outcome.has_died = true;
            self.finish_run();
        }
    }

    /// 書けなかったデバイスだけを選び直す。
    fn retry_unwritten(&mut self) -> Vec<Effect> {
        let unwritten = self.outcome.unwritten();
        let is_exists = |r: &DeviceResult| *r == DeviceResult::AlreadyExists;
        let exists = unwritten.iter().filter(|(_, r)| is_exists(r));
        self.known_paired.extend(exists.map(|(id, _)| *id));
        self.selected = unwritten
            .iter()
            .map(|(id, _)| *id)
            .filter(|&id| self.device(id).is_some())
            .collect();
        if unwritten.iter().all(|(_, r)| is_exists(r)) {
            return self.confirm();
        }
        self.enter(ScreenId::Devices);
        vec![Effect::QueryBluez]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dualbooth_core::{BluezAdapter, BluezDevice, DeviceKeys, DeviceKind, Secret16, Unwritable};
    use dualbooth_core::{Reason, Side};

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

    use KeyCode::{Down, Enter, Esc, Right};
    const SPACE: KeyCode = KeyCode::Char(' ');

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
        assert_eq!(app.screen(), ScreenId::Devices);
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

    /// 1 番と 2 番を選び、書き込みを始めた状態。
    fn writing() -> (App, Vec<Effect>) {
        let mut app = at_devices(&[1, 2], &[2]);
        let effects = press(&mut app, &[SPACE, Down, SPACE, Enter]);
        assert_eq!(effects, [Effect::QueryBluez, Effect::ReadKeyboards]);
        let effects = press(&mut app, &[Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Writing);
        (app, effects)
    }

    #[test]
    fn nothing_is_selected_at_first_and_nothing_can_be_written() {
        let mut app = at_devices(&[1, 9], &[]);
        assert!(app.selected().is_empty());
        assert!(press(&mut app, &[Enter]).is_empty());
        assert_eq!(app.screen(), ScreenId::Devices);
        assert_eq!(app.notice, Some(Notice::NothingSelected));
        press(&mut app, &[Down, SPACE]);
        assert!(app.selected().is_empty(), "書き込めないデバイスは選べない");
        press(&mut app, &[KeyCode::Up, SPACE]);
        assert_eq!(app.selected(), [(ADAPTER, addr(1))]);
        press(&mut app, &[SPACE]);
        assert!(app.selected().is_empty());
    }

    #[test]
    fn the_request_marks_only_paired_devices_as_replacements() {
        let (_, effects) = writing();
        let [Effect::RunHelper { elevator, request }] = &effects[..] else {
            panic!("{effects:?}");
        };
        assert_eq!(*elevator, Elevator::Pkexec);
        let Request::Write {
            restart, devices, ..
        } = request
        else {
            panic!("{request:?}");
        };
        assert!(restart);
        let replace: Vec<bool> = devices.iter().map(|d| d.replace).collect();
        assert_eq!(replace, [false, true]);
    }

    #[test]
    fn unknown_devices_are_sent_as_replacements() {
        let mut app = at_devices(&[1], &[]);
        app.update(Event::Bluez(None));
        press(&mut app, &[SPACE, Enter]);
        let effects = press(&mut app, &[Right, Right, Enter]);
        assert!(matches!(
            &effects[..],
            [Effect::RunHelper { request: Request::Write { restart: false, devices, .. }, .. }]
                if devices[0].replace
        ));
    }

    #[test]
    fn a_changed_plan_resets_the_focus() {
        let mut app = at_devices(&[1], &[]);
        press(&mut app, &[SPACE, Enter, Right]);
        app.update(Event::Bluez(bluez(&[])));
        assert_eq!(app.focus, 1);
        app.update(Event::Bluez(bluez(&[1])));
        assert_eq!(app.focus, 0);
        assert!(press(&mut app, &[Enter]).is_empty());
        assert_eq!(app.screen(), ScreenId::Devices);
    }

    #[test]
    fn keys_are_ignored_while_writing() {
        let (mut app, _) = writing();
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.update(Event::Key(ctrl_c)).is_empty());
        assert!(press(&mut app, &[KeyCode::Char('q'), Esc, Enter]).is_empty());
        assert_eq!(app.screen(), ScreenId::Writing);
        assert_eq!(app.notice, Some(Notice::NoInput));
        helper(&mut app, vec![READY, service(ServiceResult::Restarted)]);
        assert_eq!(app.screen(), ScreenId::Result);
        assert_eq!(app.update(Event::Key(ctrl_c)), [Effect::Quit]);
    }

    #[test]
    fn a_cancelled_authentication_can_be_retried_or_left() {
        let (mut app, first) = writing();
        app.update(exited(Some(126), false, false));
        assert_eq!(app.screen(), ScreenId::Error);
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::AuthCancelled);
        assert_eq!(press(&mut app, &[Enter]), first);
        app.update(exited(Some(127), false, false));
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::AuthFailed);
        // 別の手段に変えてから、やり直す。
        press(&mut app, &[Right, Enter]);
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
            app.error.as_ref().unwrap().failure,
            Failure::AuthFailed,
            "126 を取り消しとするのは pkexec だけ"
        );
        press(&mut app, &[Esc]);
        assert_eq!(app.screen(), ScreenId::Confirm);
        assert_eq!(app.selected().len(), 2);
    }

    #[test]
    fn refusals_return_to_the_confirmation() {
        for (event, failure) in [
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
            assert_eq!(app.error.as_ref().unwrap().failure, failure);
            press(&mut app, &[Esc]);
            assert_eq!(app.screen(), ScreenId::Confirm);
            assert_eq!(app.selected().len(), 2);
        }
    }

    #[test]
    fn a_missing_helper_and_a_sudden_end_are_told_apart() {
        let (mut app, _) = writing();
        app.update(exited(None, false, false));
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::HelperMissing);

        let (mut app, _) = writing();
        helper(&mut app, vec![READY]);
        app.update(exited(Some(137), true, false));
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::HelperDied);

        // 結果を見せた後なら、結果の画面のまま知らせる。
        let (mut app, _) = writing();
        helper(
            &mut app,
            vec![
                READY,
                device_event(1, DeviceResult::Created),
                service(ServiceResult::Restarted),
            ],
        );
        app.update(exited(Some(137), true, false));
        assert_eq!(app.screen(), ScreenId::Result);
        assert!(app.outcome.has_died && app.outcome.is_finished);
        assert_eq!(app.outcome.written_count(), 1);
    }

    #[test]
    fn failed_devices_are_selected_again() {
        let (mut app, _) = writing();
        helper(
            &mut app,
            vec![
                READY,
                device_event(1, DeviceResult::Created),
                device_event(2, DeviceResult::Failed),
                service(ServiceResult::Restarted),
            ],
        );
        assert_eq!(app.buttons(), [Button::Back], "done までは選べない");
        helper(&mut app, vec![HelperEvent::Done]);
        assert_eq!(app.buttons(), [Button::Back, Button::Retry]);
        press(&mut app, &[Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Devices);
        assert_eq!(app.selected(), [(ADAPTER, addr(2))]);
        assert_eq!(app.outcome.written_count(), 1, "成功した結果は残る");
        press(&mut app, &[KeyCode::Char('r')]);
        assert_eq!(app.screen(), ScreenId::Result);
    }

    #[test]
    fn existing_devices_are_confirmed_as_replacements() {
        let (mut app, _) = writing();
        helper(
            &mut app,
            vec![
                READY,
                device_event(1, DeviceResult::AlreadyExists),
                device_event(2, DeviceResult::Replaced),
                service(ServiceResult::Restarted),
                HelperEvent::Done,
            ],
        );
        press(&mut app, &[Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Confirm);
        assert_eq!(app.selected(), [(ADAPTER, addr(1))]);
        // 問い合わせで登録が見えなくても、置き換えとして送る。
        app.update(Event::Bluez(bluez(&[])));
        let effects = press(&mut app, &[Right, Enter]);
        assert!(matches!(
            &effects[..],
            [Effect::RunHelper { request: Request::Write { devices, .. }, .. }]
                if devices.len() == 1 && devices[0].replace
        ));
    }

    #[test]
    fn devices_without_a_result_count_as_failed() {
        let (mut app, _) = writing();
        helper(
            &mut app,
            vec![READY, service(ServiceResult::StopFailed), HelperEvent::Done],
        );
        assert_eq!(app.outcome.unwritten().len(), 2);
        assert_eq!(
            app.buttons(),
            [Button::Back, Button::Retry, Button::RestartNow]
        );
    }

    #[test]
    fn restarting_later_keeps_the_written_results() {
        let (mut app, _) = writing();
        helper(
            &mut app,
            vec![
                READY,
                device_event(1, DeviceResult::Created),
                device_event(2, DeviceResult::Replaced),
                service(ServiceResult::Skipped),
                HelperEvent::Done,
            ],
        );
        let effects = press(&mut app, &[Right, Enter]);
        assert!(matches!(
            effects[..],
            [Effect::RunHelper {
                request: Request::Restart { .. },
                ..
            }]
        ));
        app.update(exited(Some(1), false, false));
        press(&mut app, &[Esc]);
        assert_eq!(app.screen(), ScreenId::Result);
        press(&mut app, &[Right, Enter]);
        helper(
            &mut app,
            vec![READY, service(ServiceResult::Restarted), HelperEvent::Done],
        );
        assert_eq!(app.outcome.written_count(), 2);
        assert_eq!(app.buttons(), [Button::Back]);
    }

    #[test]
    fn a_second_run_waits_for_the_first() {
        let (mut app, _) = writing();
        helper(&mut app, vec![READY, service(ServiceResult::Restarted)]);
        press(&mut app, &[Esc, Enter]);
        assert_eq!(app.screen(), ScreenId::Confirm);
        assert!(press(&mut app, &[Right, Enter]).is_empty());
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::Busy);
        helper(&mut app, vec![HelperEvent::Done]);
        assert_eq!(press(&mut app, &[Enter]).len(), 1);
    }

    #[test]
    fn reloading_the_same_source_keeps_the_selection() {
        let mut app = at_devices(&[1, 2], &[]);
        press(&mut app, &[SPACE, Down, SPACE, Esc]);
        assert_eq!(app.screen(), ScreenId::Location);
        assert_eq!(press(&mut app, &[Enter]).len(), 1);
        app.update(Event::Loaded(Ok(loaded(&[1, 3]))));
        assert_eq!(app.selected(), [(ADAPTER, addr(1))]);
        assert_eq!(app.notice, Some(Notice::SelectionReduced(1)));
    }

    #[test]
    fn another_source_asks_before_clearing_the_selection() {
        let mut app = at_devices(&[1], &[]);
        press(&mut app, &[SPACE, Esc, Down]);
        app.update(Event::Paste("/other\n".into()));
        assert!(press(&mut app, &[Enter]).is_empty());
        assert_eq!(app.buttons(), [Button::Back, Button::Continue]);
        press(&mut app, &[Enter]);
        assert_eq!(app.selected().len(), 1, "初期選択は、取り消さない側");
        press(&mut app, &[Enter]);
        assert_eq!(
            press(&mut app, &[Right, Enter]),
            [Effect::Load(Source::WindowsDrive("/other".into()))]
        );
        app.update(Event::Loaded(Err(LoadError::NotFound("/other".into()))));
        assert_eq!(app.screen(), ScreenId::Error);
        assert_eq!(app.selected().len(), 1, "失敗したら残す");
        press(&mut app, &[Enter]);
        app.update(Event::Loaded(Ok(loaded(&[1]))));
        assert!(app.selected().is_empty());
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
        press(&mut app, &[SPACE, Enter, Right, Enter]);
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::NoElevator);
    }

    #[test]
    fn the_guide_and_a_small_terminal_keep_everything() {
        let mut app = app_with(vec![]);
        press(&mut app, &[Enter, Down]);
        press(&mut app, &[KeyCode::Char('a'), KeyCode::Char('q'), SPACE]);
        assert_eq!(app.location().input, "aq ");
        press(&mut app, &[KeyCode::Char('?')]);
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

    #[test]
    fn a_stale_source_asks_before_the_list() {
        let mut app = app_with(vec![]);
        press(&mut app, &[Enter, Enter]);
        let mut stale = loaded(&[1]);
        stale.stale = vec![StaleReason::Hibernated];
        app.update(Event::Loaded(Ok(stale)));
        assert_eq!(app.screen(), ScreenId::Stale);
        press(&mut app, &[Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Devices);
    }
}
