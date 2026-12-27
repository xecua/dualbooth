//! 画面の状態遷移。入出力はせず、必要な処理は [`Effect`] として返す。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use dualbooth_core::elevate::Elevator;
use dualbooth_core::protocol::{
    self, DeviceRequest, DeviceResult, HelperEvent, PowerResult, PrepareCode, ReconnectResult,
    RejectCode, Request, ServiceResult, ServicesResult, StageName,
};
use dualbooth_core::{
    Adapter, BdAddr, BluezState, BtKeyboard, ConnectState, Device, LinuxStatus, LoadError, Loaded,
    Source, StaleReason,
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
    /// 最初の接続の経過。
    Connect {
        session: u32,
        device: DeviceId,
        state: ConnectState,
    },
    /// 最初の接続をすべて試し終えたか、やめた。
    ConnectFinished {
        session: u32,
    },
    /// C ドライブの候補の全体。
    Drives(Vec<PathBuf>),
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
    /// 最初の接続を始める。前のものが続いていれば、その後始末の後で始める。
    Connect {
        session: u32,
        devices: Vec<DeviceId>,
    },
    /// 最初の接続をやめる。後始末を待たない。
    StopConnecting,
    /// C ドライブの候補を調べ直す。
    FindDrives,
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
    ConnectAgain,
    StopConnecting,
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
            Self::ConnectAgain => TextId::ConnectAgain,
            Self::StopConnecting => TextId::StopConnecting,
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
    /// 書けなかったデバイスのうち、今の一覧では選び直せない台数。
    UnwrittenNotListed(usize),
    /// まだ接続していない台数。
    ConnectPending(usize),
    /// 終わっていない操作がある。もう一度 q を押すと終了する。
    QuitPending,
}

/// 動作中の補助コマンド。
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub request: Request,
    /// 起動する前にいた画面。
    pub back: ScreenId,
    pub is_authenticated: bool,
    pub stage: Option<StageName>,
    /// 書き込む内容の読み込み元。
    source: Option<Source>,
    /// 結果が届いたデバイス。
    received: BTreeSet<DeviceId>,
}

/// デバイスごとの、最後の書き込みの結果。別の場所を読み込んでも示せるよう、
/// 名前と読み込み元も、書き込んだ時点のものを持つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written {
    pub name: Option<String>,
    pub source: Option<Source>,
    pub result: DeviceResult,
}

/// 最後に成功した書き込み。その後の書き込みに失敗しても、この設定が残っている。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Success {
    pub result: DeviceResult,
    pub services: Option<ServicesResult>,
}

impl Success {
    /// 自動では接続されないか。対応サービスの一覧がないと、待ち受けの対象にならない。
    pub fn needs_first_connection(self) -> bool {
        self.result == DeviceResult::Created || self.services != Some(ServicesResult::Kept)
    }

    pub fn has_dropped_services(self) -> bool {
        matches!(
            self.services,
            Some(ServicesResult::DroppedInvalid | ServicesResult::DroppedKind)
        )
    }
}

/// 書き込んだデバイスへの、最初の接続の経過。
#[derive(Debug, Clone, Default)]
pub(crate) struct Connection {
    /// 始めるたびに増やす。前の接続の、遅れて届く経過と区別する。
    session: u32,
    pub is_running: bool,
    /// 最後に再起動が必要になってから、一度でも始めたか。
    pub has_started: bool,
    /// 途中でやめた後、まだ始め直していない。
    is_interrupted: bool,
    states: BTreeMap<DeviceId, ConnectState>,
}

/// 書き込んだ設定を読ませるための再起動が、まだ要るか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartNeed {
    Needed,
    /// systemd がなく、手動で再起動したかどうかが分からない。
    Unknown,
    NotNeeded,
}

/// 結果画面で、利用者が今すること。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextStep {
    Restart,
    TurnPowerOn,
    /// 補助コマンドが、使用中だったデバイスをつなぎ直している。終わると自動で接続を始める。
    WaitForHelper,
    /// 同じ。ただし、終わっても自動では始まらない。
    WaitForHelperOnly,
    /// 今試しているか、次に試すデバイスと、残りの台数。
    TurnDevicesOn(Option<DeviceId>, usize),
    ConnectManually,
    /// 電源を入れても変わらないものだけが残っている。
    Fix {
        /// 鍵が受け付けられないものがある。
        key: bool,
        /// Linux から見えないものがある。
        adapter: bool,
    },
    ConnectAgain,
    Done,
}

/// 1 回の書き込みで置き換えたデバイスと、その前の設定への戻し方。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Undo {
    /// バックアップを置いた、日時のディレクトリ。
    pub directory: String,
    pub script: String,
    pub devices: BTreeSet<DeviceId>,
}

/// 書き込みと再起動の結果。続けて書き込んでも、別の場所を読み込んでも、前の結果に足していく。
#[derive(Debug, Clone, Default)]
pub(crate) struct Outcome {
    /// 最後の結果。やり直す対象は、これで決める。
    pub devices: BTreeMap<DeviceId, Written>,
    /// 今ある設定についての案内は、これで決める。
    pub successes: BTreeMap<DeviceId, Success>,
    /// 書き込んだ順。
    pub undos: Vec<Undo>,
    /// このアプリが新しく登録したデバイス。その後のバックアップは、利用者の元の設定ではない。
    created: BTreeSet<DeviceId>,
    /// 書き込んだ設定を読ませるための再起動が、まだ成功していない。
    pub needs_restart: bool,
    pub service: Option<(ServiceResult, bool)>,
    /// 直前の処理が、再起動だけだった。
    pub is_restart_only: bool,
    pub power: Option<PowerResult>,
    pub reconnect: Vec<(BdAddr, ReconnectResult)>,
    /// 補助コマンドの処理がすべて終わった。
    pub is_finished: bool,
    /// 直前の補助コマンドが、最後まで進まずに終わった。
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

    /// 最後の書き込みはできなかったが、前に書いた設定が残っている台数。
    pub fn still_written_count(&self) -> usize {
        let unwritten = self.unwritten();
        let has_success = |(id, _): &&(DeviceId, _)| self.successes.contains_key(id);
        unwritten.iter().filter(has_success).count()
    }

    /// 日時のディレクトリの記録。まだなければ足す。
    fn undo_mut(&mut self, directory: &str) -> &mut Undo {
        let index = self.undos.iter().position(|u| u.directory == directory);
        let index = index.unwrap_or_else(|| {
            self.undos.push(Undo {
                directory: directory.to_owned(),
                // 補助コマンドは置き換える前に作るので、場所が届く前に終わっても使える。
                script: format!("{directory}/restore.sh"),
                devices: BTreeSet::new(),
            });
            self.undos.len() - 1
        });
        &mut self.undos[index]
    }

    /// デバイスごとの最初のバックアップを、ディレクトリごとにまとめたもの。
    ///
    /// `is_original` なら利用者の元の設定、そうでなければこのアプリが書いた設定の写し。
    pub fn first_backups(&self, is_original: bool) -> Vec<(&str, Vec<DeviceId>)> {
        let mut seen = BTreeSet::new();
        let mut backups = Vec::new();
        for undo in &self.undos {
            let first = undo.devices.iter().copied().filter(|&id| seen.insert(id));
            let devices: Vec<DeviceId> = first
                .filter(|id| self.created.contains(id) != is_original)
                .collect();
            if !devices.is_empty() {
                backups.push((undo.directory.as_str(), devices));
            }
        }
        backups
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
    /// 失敗するまでに、結果が届いたデバイス。
    pub received: BTreeSet<DeviceId>,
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
    /// C ドライブの候補を調べている。
    pub(crate) is_finding_drives: bool,
    pub(crate) data: Option<Data>,
    selected: BTreeSet<DeviceId>,
    /// 一覧でのフォーカス。アダプターをまたいで数えた番号。
    pub(crate) cursor: usize,
    pub(crate) bluez: Option<BluezState>,
    /// 書き込みに成功したか、書き込もうとして登録があると分かったデバイス。
    /// bluetoothd を再起動するまで、BlueZ への問い合わせには現れない。
    known_paired: BTreeSet<DeviceId>,
    /// これまでに分かった Linux での名前。置き換えると BlueZ から消えるので、残しておく。
    linux_names: BTreeMap<DeviceId, String>,
    pub(crate) keyboards: Vec<BtKeyboard>,
    elevator: usize,
    pub(crate) run: Option<Run>,
    /// 終了通知より先に結果が決まった補助コマンドの数。遅れて届く通知は、もう使わない。
    unfinished_exits: usize,
    pub(crate) connection: Connection,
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
            is_finding_drives: false,
            data: None,
            selected: BTreeSet::new(),
            cursor: 0,
            bluez: None,
            known_paired: BTreeSet::new(),
            linux_names: BTreeMap::new(),
            keyboards: Vec::new(),
            elevator: 0,
            run: None,
            unfinished_exits: 0,
            connection: Connection::default(),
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
        let (screen, buttons) = (self.current, self.buttons());
        let shown = self.screen();
        let mut effects = self.handle(event);
        // 経過の更新でボタンが増減しても、フォーカスは同じボタンに保つ。
        let updated = self.buttons();
        if self.current == screen && updated != buttons {
            let focused = buttons.get(self.focus);
            let position = |button| updated.iter().position(|b| Some(b) == button);
            self.focus = position(focused)
                .or_else(|| position(Some(&Button::Back)))
                .unwrap_or(0);
        }
        // どこから来ても、場所の指定が前に出るたびに候補を調べ直す。
        if self.screen() == ScreenId::Location
            && shown != ScreenId::Location
            && self.method() == Method::Drive
        {
            self.is_finding_drives = true;
            effects.push(Effect::FindDrives);
        }
        effects
    }

    fn handle(&mut self, event: Event) -> Vec<Effect> {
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
            Event::Helper(event) => self.on_helper(event),
            Event::HelperExited {
                code,
                ready_seen,
                done_seen,
            } => self.on_helper_exited(code, ready_seen, done_seen),
            Event::Connect {
                session,
                device,
                state,
            } => {
                self.on_connect(session, device, state);
                vec![]
            }
            Event::Drives(drives) => {
                self.on_drives(drives);
                vec![]
            }
            Event::ConnectFinished { session } => {
                if session == self.connection.session {
                    self.connection.is_running = false;
                }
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

    pub(crate) fn linux_name(&self, id: DeviceId) -> Option<&str> {
        self.linux_names.get(&id).map(String::as_str)
    }

    /// 全画面で使う、デバイスの名前。Windows での名前がなければ、Linux での名前を使う。
    pub(crate) fn name(&self, id: DeviceId) -> Option<&str> {
        self.device(id)
            .and_then(|d| d.name.as_deref())
            .or_else(|| self.linux_name(id))
    }

    /// 結果に出す名前。書き込んだデバイスは、書き込んだ時点の名前にする。
    pub(crate) fn result_name(&self, id: DeviceId) -> Option<&str> {
        match self.outcome.devices.get(&id) {
            Some(written) => written.name.as_deref(),
            None => self.name(id),
        }
    }

    /// 再接続の応答にはアダプターがないので、アドレスだけから探す。
    pub(crate) fn reconnected_name(&self, address: BdAddr) -> Option<&str> {
        let written = self.outcome.devices.keys();
        let listed = self.devices().map(|(a, d)| (a, d.address));
        written
            .copied()
            .chain(listed)
            .chain(self.linux_names.keys().copied())
            .filter(|id| id.1 == address)
            .find_map(|id| self.result_name(id))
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
                if self.connection.is_running {
                    buttons.push(Button::StopConnecting);
                } else if self.can_connect_again() {
                    buttons.push(Button::ConnectAgain);
                }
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
            Button::Retry | Button::RestartNow
                if self.current == ScreenId::Result && self.can_connect_again() =>
            {
                Role::Secondary
            }
            Button::WriteOnly | Button::Retry | Button::ConnectAgain => Role::Primary,
            Button::RestartNow if self.outcome.unwritten().is_empty() => Role::Primary,
            Button::RestartNow | Button::Back | Button::ChooseElevator | Button::StopConnecting => {
                Role::Secondary
            }
        }
    }

    fn can_restart_now(&self) -> bool {
        let has_failed = matches!(
            self.outcome.service,
            Some((ServiceResult::StopFailed | ServiceResult::StartFailed, _))
        );
        self.env.systemd && self.outcome.is_finished && (self.outcome.needs_restart || has_failed)
    }

    // ---- 最初の接続 ----

    /// 対象の全デバイス。アドレス順。
    pub(crate) fn connection_targets(&self) -> impl Iterator<Item = DeviceId> {
        self.outcome
            .successes
            .iter()
            .filter(|(_, success)| success.needs_first_connection())
            .map(|(&id, _)| id)
    }

    pub(crate) fn connect_state(&self, id: DeviceId) -> ConnectState {
        let state = self.connection.states.get(&id);
        state.copied().unwrap_or(ConnectState::Waiting)
    }

    /// まだ済んでいない対象。
    pub(crate) fn unconnected(&self) -> Vec<DeviceId> {
        self.connection_targets()
            .filter(|&id| !self.connect_state(id).is_done())
            .collect()
    }

    fn can_connect_again(&self) -> bool {
        // systemd がなければ、手動で再起動したかどうかは分からないので、いつでも選べる。
        let must_restart = self.env.systemd && self.outcome.needs_restart;
        !self.connection.is_running
            && self.run.is_none()
            && !must_restart
            && !self.unconnected().is_empty()
    }

    fn start_connecting(&mut self) -> Vec<Effect> {
        let devices = self.unconnected();
        if devices.is_empty() {
            return vec![];
        }
        self.connection.session += 1;
        self.connection.is_running = true;
        self.connection.has_started = true;
        self.connection.is_interrupted = false;
        self.connection.states.retain(|_, state| state.is_done());
        // 利用者が電源を入れてから選んでいるので、前に調べた結果は当てはまらない。
        self.outcome.power = None;
        vec![Effect::Connect {
            session: self.connection.session,
            devices,
        }]
    }

    fn stop_connecting(&mut self) -> Vec<Effect> {
        if !self.connection.is_running {
            return vec![];
        }
        self.connection.is_running = false;
        self.connection.is_interrupted = true;
        // 結果が確定したものは、待っても変わらないので、次に試すまで残す。
        self.connection.states.retain(|_, state| {
            use ConnectState::{Connecting, Failed, Waiting};
            !matches!(state, Connecting | Waiting | Failed)
        });
        vec![Effect::StopConnecting]
    }

    fn on_connect(&mut self, session: u32, device: DeviceId, state: ConnectState) {
        // やめた後に届く経過は、つながっていた場合だけ使う。
        let is_current = session == self.connection.session;
        if is_current && (self.connection.is_running || state.is_done()) {
            self.connection.states.insert(device, state);
        }
    }

    /// BlueZ の状態から、ほかの方法でつながったデバイスと、後から戻ったデバイスを反映する。
    fn note_connected(&mut self) {
        // 接続を試した直後は、下位の接続が残っているだけでもつながって見える。
        let is_unreliable = self.connection.is_running
            || self.connection.is_interrupted
            || self.outcome.needs_restart
            || self.run.is_some();
        if is_unreliable {
            return;
        }
        let Some(bluez) = &self.bluez else {
            return;
        };
        for id in self.unconnected() {
            // 鍵の拒否は待たずに返るので、終わった直後でもつながって見える。
            let is_rejected = self.connect_state(id) == ConnectState::KeyRejected;
            let is_connected = bluez.device(id.0, id.1).is_some_and(|d| d.connected);
            if is_connected && !is_rejected {
                self.connection.states.insert(id, ConnectState::Connected);
            }
        }
        for (address, result) in &mut self.outcome.reconnect {
            let mut devices = bluez.devices.iter();
            if devices.any(|d| d.address == *address && d.connected) {
                *result = ReconnectResult::Connected;
            }
        }
    }

    /// 順番待ちのデバイスが、待っていれば試されるか。
    pub(crate) fn is_queue_moving(&self) -> bool {
        self.connection.is_running || (self.run.is_some() && self.can_connect_after_run())
    }

    /// 補助コマンドが終わったら、自動で接続を始めてよいか。
    fn can_connect_after_run(&self) -> bool {
        let is_restarted = matches!(self.outcome.service, Some((ServiceResult::Restarted, _)));
        is_restarted && self.outcome.power != Some(PowerResult::Timeout)
    }

    pub(crate) fn restart_need(&self) -> RestartNeed {
        if !self.outcome.needs_restart {
            RestartNeed::NotNeeded
        } else if self.env.systemd || !self.connection.has_started {
            RestartNeed::Needed
        } else if self.unconnected().is_empty() {
            // 全台がつながったのだから、新しい設定は読まれている。
            RestartNeed::NotNeeded
        } else {
            RestartNeed::Unknown
        }
    }

    /// 再起動するまで、新しい設定は読まれない。前に接続を試したことは、手がかりにならない。
    fn require_restart(&mut self) {
        self.outcome.needs_restart = true;
        self.connection.has_started = false;
    }

    /// 今することのうち、最初に当てはまるもの。なければ `None`。
    pub(crate) fn next_step(&self) -> Option<NextStep> {
        let waiting = self.unconnected();
        let find = |state| {
            let mut ids = waiting.iter().copied();
            ids.find(|&id| self.connect_state(id) == state)
        };
        let has = |state| find(state).is_some();
        let must_restart = self.restart_need() == RestartNeed::Needed;
        if waiting.is_empty() {
            let is_done =
                self.connection_targets().next().is_some() && self.run.is_none() && !must_restart;
            return is_done.then_some(NextStep::Done);
        }
        let is_power_lost =
            self.outcome.power == Some(PowerResult::Timeout) || has(ConnectState::PowerOff);
        let is_fixable = |id: &DeviceId| {
            let state = self.connect_state(*id);
            matches!(state, ConnectState::KeyRejected | ConnectState::NotFound)
        };
        Some(if must_restart {
            NextStep::Restart
        } else if self.connection.is_running {
            // 巡回の間は、応答のなかったものが次に試すデバイスにあたる。
            let current = find(ConnectState::Connecting)
                .or_else(|| find(ConnectState::Waiting))
                .or_else(|| find(ConnectState::Failed));
            NextStep::TurnDevicesOn(current, waiting.len())
        } else if self.run.is_some() {
            if self.can_connect_after_run() {
                NextStep::WaitForHelper
            } else {
                NextStep::WaitForHelperOnly
            }
        } else if is_power_lost {
            NextStep::TurnPowerOn
        } else if has(ConnectState::Unavailable) {
            NextStep::ConnectManually
        } else if waiting.iter().all(is_fixable) {
            NextStep::Fix {
                key: has(ConnectState::KeyRejected),
                adapter: has(ConnectState::NotFound),
            }
        } else {
            NextStep::ConnectAgain
        })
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
            received: BTreeSet::new(),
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
        let previous = self.notice.take();
        let is_typing = self.current == ScreenId::Location
            && self.location().pending.is_none()
            && self.is_input_focused()
            && self.guide.is_none();
        if key.code == KeyCode::Char('q') && !is_typing {
            // 閉じると失われるものがあれば、1 回目は知らせるだけにする。
            let is_pending =
                self.restart_need() == RestartNeed::Needed || !self.unconnected().is_empty();
            if is_pending && previous != Some(Notice::QuitPending) {
                self.notice = Some(Notice::QuitPending);
                return vec![];
            }
            return vec![Effect::Quit];
        }
        if let Some(scroll) = self.guide {
            self.on_guide_key(key.code, scroll);
            return vec![];
        }
        // Windows のファイル名に ? は使えないので、入力欄でも取得手順を開く。
        if key.code == KeyCode::Char('?') {
            self.guide = Some(0);
            return vec![];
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

    fn on_guide_key(&mut self, code: KeyCode, scroll: usize) {
        self.guide = match code {
            KeyCode::Char('?') | KeyCode::Esc => None,
            code => Some(self.scrolled(code, scroll).unwrap_or(scroll)),
        };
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

    /// 候補を入れ替える。入力したものには触れず、フォーカスは同じ候補か入力欄に保つ。
    fn on_drives(&mut self, drives: Vec<PathBuf>) {
        self.is_finding_drives = false;
        let before = std::mem::replace(&mut self.env.drives, drives);
        let after = &self.env.drives;
        // ほかの方法を選んでいる間にも届く。
        let method = Method::ALL.iter().position(|&m| m == Method::Drive);
        let location = &mut self.locations[method.unwrap_or(0)];
        location.focus = match before.get(location.focus) {
            // なくなったら入力欄に移す。ほかの候補では、直後の Enter で別のドライブを読み込む。
            Some(focused) => {
                let position = after.iter().position(|d| d == focused);
                position.unwrap_or(after.len())
            }
            // 候補がなかったときは、フォーカスを選ぶ余地がなかった。
            None if before.is_empty() && location.input.is_empty() => 0,
            None => after.len(),
        };
        if location.focus < after.len() {
            location.is_empty_error = false;
        }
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
        self.outcome.service.is_some() || !self.outcome.devices.is_empty()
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
                    let waiting = self.unconnected().len();
                    if waiting > 0 {
                        self.notice = Some(Notice::ConnectPending(waiting));
                    }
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
            Button::ConnectAgain => return self.start_connecting(),
            Button::StopConnecting => return self.stop_connecting(),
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
        for device in state.iter().flat_map(|s| &s.devices) {
            if let Some(name) = &device.name {
                let id = (device.adapter, device.address);
                self.linux_names.insert(id, name.clone());
            }
        }
        self.bluez = state;
        self.note_connected();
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
            source: self.data.as_ref().map(|d| d.source.clone()),
            received: BTreeSet::new(),
        });
        self.enter(ScreenId::Writing);
        // BlueZ への操作が重ならないよう、接続をやめてから起動する。
        let mut effects = self.stop_connecting();
        effects.push(Effect::RunHelper { elevator, request });
        effects
    }

    fn fail_run(&mut self, failure: Failure) {
        if let Some(mut run) = self.run.take() {
            if let Request::Write { devices, .. } = &mut run.request {
                // 途中で終わるまでに書けたデバイスは、置き換えとして送り直す。
                for device in devices {
                    let id = (device.adapter, device.address);
                    device.replace |= self.known_paired.contains(&id);
                }
            }
            self.fail(failure, run.back, RetryAction::Run(run.request));
            if let Some(error) = &mut self.error {
                error.received = run.received;
            }
        }
    }

    /// 応答を受けて失敗にする。終了通知は後から届く。
    fn refuse_run(&mut self, failure: Failure) {
        self.unfinished_exits += 1;
        self.fail_run(failure);
    }

    /// 書き込みの結果を記録する。
    fn record(
        &mut self,
        id: DeviceId,
        source: Option<Source>,
        result: DeviceResult,
        services: Option<ServicesResult>,
    ) {
        let name = self.name(id).map(str::to_owned);
        let written = Written {
            name,
            source,
            result,
        };
        if written.is_written() {
            let success = Success { result, services };
            self.outcome.successes.insert(id, success);
            // 書き直したら、対象かどうかも、済んだかどうかも決め直す。
            self.connection.states.remove(&id);
            self.known_paired.insert(id);
            self.require_restart();
        }
        let has_backup = self.outcome.undos.iter().any(|u| u.devices.contains(&id));
        if result == DeviceResult::Created && !has_backup {
            self.outcome.created.insert(id);
        }
        self.outcome.devices.insert(id, written);
    }

    fn on_helper(&mut self, event: HelperEvent) -> Vec<Effect> {
        let Some(run) = &mut self.run else {
            return vec![];
        };
        match event {
            HelperEvent::Ready { version } if version == protocol::VERSION => {
                run.is_authenticated = true;
            }
            HelperEvent::Ready { .. } => self.refuse_run(Failure::HelperVersion),
            HelperEvent::Busy => self.refuse_run(Failure::Busy),
            HelperEvent::Rejected {
                code: RejectCode::UnsafePath,
            } => self.refuse_run(Failure::UnsafePath),
            HelperEvent::Rejected { .. } => self.refuse_run(Failure::Rejected),
            HelperEvent::PrepareFailed { code } => self.refuse_run(Failure::Prepare(code)),
            HelperEvent::Stage { name } => run.stage = Some(name),
            HelperEvent::Device {
                adapter,
                address,
                result,
                backup,
                services,
            } => {
                let id = (adapter, address);
                run.received.insert(id);
                let source = run.source.clone();
                // <日時>/<アダプター>/<デバイス>/info
                if let Some(directory) = backup.as_deref().and_then(|p| p.rsplitn(4, '/').nth(3)) {
                    self.outcome.undo_mut(directory).devices.insert(id);
                }
                self.record(id, source, result, services);
            }
            HelperEvent::Service {
                result,
                retry_scheduled,
            } => {
                self.outcome.is_restart_only = matches!(run.request, Request::Restart { .. });
                self.outcome.service = Some((result, retry_scheduled.unwrap_or(false)));
                match result {
                    // 停止に失敗しても、その後の再起動は成功している。
                    ServiceResult::Restarted | ServiceResult::StopFailed => {
                        self.outcome.needs_restart = false;
                    }
                    ServiceResult::StartFailed => self.require_restart(),
                    ServiceResult::Skipped => {}
                }
                self.outcome.power = None;
                self.outcome.reconnect.clear();
                self.outcome.is_finished = false;
                self.outcome.has_died = false;
                if self.current == ScreenId::Writing {
                    self.enter(ScreenId::Result);
                }
            }
            HelperEvent::Restore { script } => {
                if let Some((directory, _)) = script.rsplit_once('/') {
                    self.outcome.undo_mut(directory).script = script.clone();
                }
            }
            HelperEvent::Power { result } => self.outcome.power = Some(result),
            HelperEvent::Reconnect { address, result } => {
                let reconnect = &mut self.outcome.reconnect;
                match reconnect.iter_mut().find(|(a, _)| *a == address) {
                    Some(entry) => entry.1 = result,
                    None => reconnect.push((address, result)),
                }
                if result == ReconnectResult::Connected {
                    let targets: Vec<DeviceId> = self.connection_targets().collect();
                    for id in targets.into_iter().filter(|id| id.1 == address) {
                        self.connection.states.insert(id, ConnectState::Connected);
                    }
                }
            }
            HelperEvent::Done => {
                self.unfinished_exits += 1;
                return self.finish_run();
            }
        }
        vec![]
    }

    /// 補助コマンドの処理を終える。再起動に成功していれば、最初の接続を始める。
    fn finish_run(&mut self) -> Vec<Effect> {
        let Some(run) = self.run.take() else {
            return vec![];
        };
        self.outcome.is_finished = true;
        if let Request::Write { devices, .. } = &run.request {
            // 結果が届かなかったデバイスは、書けなかったものとして扱う。
            for device in devices {
                let id = (device.adapter, device.address);
                if !run.received.contains(&id) {
                    self.record(id, run.source.clone(), DeviceResult::Failed, None);
                }
            }
        }
        if self.current == ScreenId::Writing {
            self.enter(ScreenId::Result);
        }
        if self.can_connect_after_run() {
            return self.start_connecting();
        }
        vec![]
    }

    fn on_helper_exited(
        &mut self,
        code: Option<i32>,
        ready_seen: bool,
        done_seen: bool,
    ) -> Vec<Effect> {
        // 前の補助コマンドの通知は、次を始めた後に届くことがある。取り違えると、動作中の
        // ものを終わったことにしてしまう。前のものは必ず ready を返しているので、
        // 認証に失敗した今回の通知とは区別できる。
        if ready_seen && self.unfinished_exits > 0 {
            self.unfinished_exits -= 1;
            return vec![];
        }
        let Some(run) = &self.run else {
            return vec![];
        };
        if done_seen {
            return self.finish_run();
        } else if !ready_seen {
            // 鍵は ready の後に渡すので、何も書かれていない。
            let can_cancel = matches!(self.elevator(), Some(Elevator::Pkexec | Elevator::Sandbox));
            self.fail_run(match code {
                None => Failure::HelperMissing,
                Some(126) if can_cancel => Failure::AuthCancelled,
                Some(_) => Failure::AuthFailed,
            });
        } else if self.current == ScreenId::Writing {
            if run.stage.is_some() {
                // どこまで進んだか分からないので、再起動が要るものとして扱う。
                // 前の実行の再起動の結果は、もう当てはまらない。
                self.require_restart();
                self.outcome.service = None;
                self.outcome.power = None;
                self.outcome.reconnect.clear();
                self.outcome.has_died = true;
                self.outcome.is_finished = true;
            }
            self.fail_run(Failure::HelperDied);
        } else {
            // 結果は既に見せているので、消さずに知らせる。
            self.outcome.has_died = true;
            return self.finish_run();
        }
        vec![]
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
            .filter(|&id| self.device(id).is_some_and(Device::is_writable))
            .collect();
        // 結果の後に別の場所を読み込んでいると、選び直せないものがある。
        let missing = unwritten.len() - self.selected.len();
        if missing == 0 && unwritten.iter().all(|(_, r)| is_exists(r)) {
            return self.confirm();
        }
        self.enter(ScreenId::Devices);
        if missing > 0 {
            self.notice = Some(Notice::UnwrittenNotListed(missing));
        }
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
        let stop = Button::StopConnecting;
        assert_eq!(app.buttons(), [Button::Back, stop, Button::Retry]);
        press(&mut app, &[Right, Right, Enter]);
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
        press(&mut app, &[Right, Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Confirm);
        assert_eq!(app.selected(), [(ADAPTER, addr(1))]);
        // 問い合わせで登録が見えなくても、置き換えとして送る。
        app.update(Event::Bluez(bluez(&[])));
        let effects = press(&mut app, &[Right, Enter]);
        assert!(matches!(
            &effects[..],
            [Effect::StopConnecting, Effect::RunHelper { request: Request::Write { devices, .. }, .. }]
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
        assert_eq!(app.buttons(), [Button::Back, Button::StopConnecting]);
    }

    const DONE_EXIT: (Option<i32>, bool, bool) = (Some(0), true, true);
    const REFUSED_EXIT: (Option<i32>, bool, bool) = (Some(1), true, false);

    fn exits(app: &mut App, (code, ready_seen, done_seen): (Option<i32>, bool, bool)) {
        app.update(exited(code, ready_seen, done_seen));
    }

    #[test]
    fn a_late_exit_after_done_does_not_end_the_next_run() {
        // 遅れた通知は、次の補助コマンドの ready の前にも後にも届きうる。
        for is_after_ready in [false, true] {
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
            press(&mut app, &[Right, Enter]);
            assert_eq!(app.screen(), ScreenId::Writing);
            if is_after_ready {
                helper(&mut app, vec![READY]);
            }
            exits(&mut app, DONE_EXIT);
            assert_eq!(app.screen(), ScreenId::Writing);
            if !is_after_ready {
                helper(&mut app, vec![READY]);
            }
            helper(
                &mut app,
                vec![service(ServiceResult::Restarted), HelperEvent::Done],
            );
            exits(&mut app, DONE_EXIT);
            assert_eq!(app.outcome.service, Some((ServiceResult::Restarted, false)));
            assert_eq!(app.outcome.written_count(), 2);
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
            helper(
                &mut app,
                vec![
                    READY,
                    device_event(1, DeviceResult::Created),
                    device_event(2, DeviceResult::Replaced),
                    service(ServiceResult::Restarted),
                    HelperEvent::Done,
                ],
            );
            exits(&mut app, DONE_EXIT);
            assert_eq!(app.screen(), ScreenId::Result);
            assert_eq!(app.outcome.written_count(), 2);
            assert!(!app.outcome.has_died);
        }
    }

    #[test]
    fn a_failed_authentication_is_noticed_before_the_late_exit() {
        let (mut app, _) = writing();
        helper(&mut app, vec![READY, HelperEvent::Busy]);
        press(&mut app, &[Enter]);
        app.update(exited(Some(126), false, false));
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::AuthCancelled);
        exits(&mut app, REFUSED_EXIT);
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::AuthCancelled);
        press(&mut app, &[Enter]);
        helper(&mut app, vec![READY]);
        app.update(exited(Some(137), true, false));
        assert_eq!(app.error.as_ref().unwrap().failure, Failure::HelperDied);
    }

    /// `last` を `backup` の日時で置き換えた応答。
    fn replaced_event(last: u8, date: &str) -> HelperEvent {
        HelperEvent::Device {
            adapter: ADAPTER,
            address: addr(last),
            result: DeviceResult::Replaced,
            backup: Some(format!("/b/{date}/{ADAPTER}/{}/info", addr(last))),
            services: Some(ServicesResult::Kept),
        }
    }

    /// 確認画面から書き込み、`events` の後に再起動せずに終わらせる。
    fn write_only(app: &mut App, events: Vec<HelperEvent>) {
        press(app, &[Enter, Right, Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Writing);
        helper(app, vec![READY]);
        helper(app, events);
        helper(
            app,
            vec![service(ServiceResult::Skipped), HelperEvent::Done],
        );
        exits(app, DONE_EXIT);
        assert_eq!(app.screen(), ScreenId::Result);
    }

    #[test]
    fn results_survive_reading_another_source() {
        let mut app = at_devices(&[1, 2], &[2]);
        press(&mut app, &[Down, SPACE]);
        write_only(&mut app, vec![replaced_event(2, "d1")]);
        // 選択を外してから、別の場所を読み込む。
        press(&mut app, &[Esc, SPACE, Esc, Down]);
        app.update(Event::Paste("/other".into()));
        press(&mut app, &[Enter]);
        app.update(Event::Loaded(Ok(loaded(&[5]))));
        assert_eq!(app.screen(), ScreenId::Devices);
        press(&mut app, &[KeyCode::Char('r')]);
        assert_eq!(app.screen(), ScreenId::Result);
        let written = &app.outcome.devices[&(ADAPTER, addr(2))];
        assert_eq!(written.name.as_deref(), Some("Device 2"));
        assert_eq!(written.source, Some(Source::WindowsDrive("/mnt/c".into())));
        assert_eq!(app.outcome.undos[0].script, "/b/d1/restore.sh");
        assert_eq!(app.buttons(), [Button::Back, Button::RestartNow]);
    }

    #[test]
    fn the_first_backup_of_each_device_stays() {
        let mut app = at_devices(&[1, 2], &[2]);
        press(&mut app, &[SPACE, Down, SPACE]);
        let created = device_event(1, DeviceResult::Created);
        write_only(&mut app, vec![created, replaced_event(2, "d1")]);
        press(&mut app, &[Esc]);
        let second = vec![replaced_event(1, "d2"), replaced_event(2, "d2")];
        write_only(&mut app, second);
        let id = |last| (ADAPTER, addr(last));
        assert_eq!(
            app.outcome.first_backups(true),
            [("/b/d1", vec![id(2)])],
            "2 回目のバックアップは、このアプリが書いた内容"
        );
        assert_eq!(app.outcome.first_backups(false), [("/b/d2", vec![id(1)])]);
    }

    #[test]
    fn written_devices_count_as_paired_and_the_restart_stays_needed() {
        let mut app = at_devices(&[1], &[]);
        press(&mut app, &[SPACE]);
        write_only(&mut app, vec![device_event(1, DeviceResult::Created)]);
        assert_eq!(press(&mut app, &[Esc]), [Effect::QueryBluez]);
        // 再起動するまで、BlueZ には現れない。
        app.update(Event::Bluez(bluez(&[])));
        assert_eq!(app.status((ADAPTER, addr(1))), LinuxStatus::Paired);
        press(&mut app, &[Enter]);
        let effects = press(&mut app, &[Right, Right, Enter]);
        assert!(matches!(
            &effects[..],
            [Effect::RunHelper { request: Request::Write { devices, .. }, .. }]
                if devices[0].replace
        ));
        // 2 回目に何も書けなくても、1 回目の分の再起動は要る。
        helper(
            &mut app,
            vec![
                READY,
                device_event(1, DeviceResult::Failed),
                service(ServiceResult::Skipped),
                HelperEvent::Done,
            ],
        );
        exits(&mut app, DONE_EXIT);
        assert!(app.outcome.needs_restart);
        assert_eq!(
            app.buttons(),
            [Button::Back, Button::Retry, Button::RestartNow]
        );
        press(&mut app, &[Right, Right, Enter]);
        helper(
            &mut app,
            vec![READY, service(ServiceResult::Restarted), HelperEvent::Done],
        );
        assert!(!app.outcome.needs_restart);
        let stop = Button::StopConnecting;
        assert_eq!(app.buttons(), [Button::Back, stop, Button::Retry]);
    }

    fn id(last: u8) -> DeviceId {
        (ADAPTER, addr(last))
    }

    fn connect(app: &mut App, session: u32, last: u8, state: ConnectState) {
        app.update(Event::Connect {
            session,
            device: id(last),
            state,
        });
    }

    fn power(result: PowerResult) -> HelperEvent {
        HelperEvent::Power { result }
    }

    /// 1 番は新規、2 番は `services` の置き換え。`result` の後、`done` の直前まで。
    fn written(services: ServicesResult, result: ServiceResult) -> App {
        let (mut app, _) = writing();
        let replaced = HelperEvent::Device {
            adapter: ADAPTER,
            address: addr(2),
            result: DeviceResult::Replaced,
            backup: None,
            services: Some(services),
        };
        let created = device_event(1, DeviceResult::Created);
        helper(&mut app, vec![READY, created, replaced, service(result)]);
        app
    }

    fn done(app: &mut App) -> Vec<Effect> {
        app.update(Event::Helper(HelperEvent::Done))
    }

    fn connecting(session: u32, devices: &[u8]) -> Effect {
        let devices = devices.iter().map(|&last| id(last)).collect();
        Effect::Connect { session, devices }
    }

    #[test]
    fn connecting_starts_after_done_for_devices_without_services() {
        for (services, targets) in [
            (ServicesResult::Kept, &[1][..]),
            (ServicesResult::None, &[1, 2]),
            (ServicesResult::DroppedInvalid, &[1, 2]),
            (ServicesResult::DroppedKind, &[1, 2]),
        ] {
            let mut app = written(services, ServiceResult::Restarted);
            assert!(!app.connection.is_running, "done の前には始めない");
            assert_eq!(app.next_step(), Some(NextStep::WaitForHelper));
            assert_eq!(done(&mut app), [connecting(1, targets)]);
            exits(&mut app, DONE_EXIT);
            assert_eq!(app.buttons(), [Button::Back, Button::StopConnecting]);
            let step = NextStep::TurnDevicesOn(Some(id(1)), targets.len());
            assert_eq!(app.next_step(), Some(step));
        }
        // done を返さずに終わっても、再起動に成功していれば始める。
        let mut app = written(ServicesResult::Kept, ServiceResult::Restarted);
        let effects = app.update(exited(Some(137), true, false));
        assert_eq!(effects, [connecting(1, &[1])]);
    }

    #[test]
    fn connecting_waits_for_a_restart_and_the_power() {
        for result in [
            ServiceResult::Skipped,
            ServiceResult::StopFailed,
            ServiceResult::StartFailed,
        ] {
            let mut app = written(ServicesResult::Kept, result);
            assert_eq!(done(&mut app), [], "{result:?}");
            let can_connect = app.buttons().contains(&Button::ConnectAgain);
            // 停止に失敗しても、その後の再起動には成功している。
            assert_eq!(can_connect, result == ServiceResult::StopFailed);
        }
        let mut app = written(ServicesResult::Kept, ServiceResult::Restarted);
        helper(&mut app, vec![power(PowerResult::Timeout)]);
        assert_eq!(done(&mut app), []);
        assert_eq!(app.next_step(), Some(NextStep::TurnPowerOn));
        assert_eq!(app.buttons(), [Button::Back, Button::ConnectAgain]);
        // もう一度接続するのに、認証は要らない。
        assert_eq!(press(&mut app, &[Right, Enter]), [connecting(1, &[1])]);
        assert_eq!(app.focus, 0, "消えたボタンから［戻る］に移る");
    }

    #[test]
    fn connecting_follows_a_later_restart_and_skips_what_is_done() {
        let mut app = written(ServicesResult::None, ServiceResult::Skipped);
        assert_eq!(done(&mut app), []);
        exits(&mut app, DONE_EXIT);
        assert_eq!(app.next_step(), Some(NextStep::Restart));
        press(&mut app, &[Right, Enter]);
        let reconnected = HelperEvent::Reconnect {
            address: addr(2),
            result: ReconnectResult::Connected,
        };
        let restarted = service(ServiceResult::Restarted);
        helper(&mut app, vec![READY, restarted.clone(), reconnected]);
        assert_eq!(done(&mut app), [connecting(1, &[1])], "2 番は済み");
        exits(&mut app, DONE_EXIT);
        connect(&mut app, 1, 1, ConnectState::Ready);
        app.update(Event::ConnectFinished { session: 1 });
        assert_eq!(app.next_step(), Some(NextStep::Done));
        assert_eq!(app.buttons(), [Button::Back]);

        // 書き直すと、済んだかどうかを決め直す。
        press(&mut app, &[Esc]);
        assert_eq!(app.notice, None);
        press(&mut app, &[Enter, Right, Enter]);
        let again = device_event(1, DeviceResult::Created);
        helper(&mut app, vec![READY, again, restarted]);
        assert_eq!(done(&mut app), [connecting(2, &[1])]);
    }

    #[test]
    fn progress_from_an_older_session_is_ignored() {
        let mut app = written(ServicesResult::None, ServiceResult::Restarted);
        done(&mut app);
        exits(&mut app, DONE_EXIT);
        connect(&mut app, 1, 1, ConnectState::Connecting);
        assert_eq!(press(&mut app, &[Right, Enter]), [Effect::StopConnecting]);
        assert_eq!(app.connect_state(id(1)), ConnectState::Waiting);
        assert_eq!(app.next_step(), Some(NextStep::ConnectAgain));
        connect(&mut app, 1, 1, ConnectState::Connecting);
        assert_eq!(app.connect_state(id(1)), ConnectState::Waiting);
        assert_eq!(press(&mut app, &[Right, Enter]), [connecting(2, &[1, 2])]);
        connect(&mut app, 1, 1, ConnectState::Connected);
        app.update(Event::ConnectFinished { session: 1 });
        assert_eq!(app.connect_state(id(1)), ConnectState::Waiting);
        assert!(app.connection.is_running);
        connect(&mut app, 2, 1, ConnectState::Failed);
        connect(&mut app, 2, 2, ConnectState::Unavailable);
        app.update(Event::ConnectFinished { session: 2 });
        assert_eq!(app.next_step(), Some(NextStep::ConnectManually));
    }

    #[test]
    fn writing_stops_connecting_first() {
        let mut app = written(ServicesResult::None, ServiceResult::Restarted);
        done(&mut app);
        exits(&mut app, DONE_EXIT);
        press(&mut app, &[Esc]);
        assert_eq!(app.notice, Some(Notice::ConnectPending(2)));
        assert!(app.connection.is_running, "画面を離れても続ける");
        let effects = press(&mut app, &[Enter, Right, Enter]);
        assert!(matches!(
            effects[..],
            [Effect::StopConnecting, Effect::RunHelper { .. }]
        ));
        // 認証を取り消しても、自動では再開しない。
        app.update(exited(Some(126), false, false));
        assert!(press(&mut app, &[Esc, Esc, KeyCode::Char('r')]).is_empty());
        assert_eq!(app.buttons(), [Button::Back, Button::ConnectAgain]);
    }

    #[test]
    fn a_connection_made_elsewhere_counts_when_it_can_be_trusted() {
        let connected = || {
            let mut state = bluez(&[1, 2]).unwrap();
            state.devices[0].connected = true;
            Event::Bluez(Some(state))
        };
        let state = |app: &App| app.connect_state(id(1));
        let mut app = written(ServicesResult::None, ServiceResult::Skipped);
        done(&mut app);
        exits(&mut app, DONE_EXIT);
        app.update(connected());
        assert_eq!(state(&app), ConnectState::Waiting, "再起動がまだ必要");

        let mut app = written(ServicesResult::None, ServiceResult::Restarted);
        done(&mut app);
        exits(&mut app, DONE_EXIT);
        app.update(connected());
        assert_eq!(state(&app), ConnectState::Waiting, "接続を試している");
        press(&mut app, &[Right, Enter]);
        app.update(connected());
        assert_eq!(state(&app), ConnectState::Waiting, "途中でやめた");
        press(&mut app, &[Right, Enter]);
        connect(&mut app, 2, 1, ConnectState::Failed);
        app.update(Event::ConnectFinished { session: 2 });
        app.update(connected());
        assert_eq!(state(&app), ConnectState::Connected);
        assert_eq!(app.unconnected(), [id(2)]);
    }

    #[test]
    fn without_systemd_connecting_is_offered_after_a_manual_restart() {
        let mut app = written(ServicesResult::Kept, ServiceResult::Skipped);
        app.env.systemd = false;
        assert_eq!(done(&mut app), []);
        exits(&mut app, DONE_EXIT);
        assert_eq!(app.next_step(), Some(NextStep::Restart));
        assert_eq!(app.buttons(), [Button::Back, Button::ConnectAgain]);
        assert_eq!(press(&mut app, &[Right, Enter]), [connecting(1, &[1])]);
        app.update(Event::ConnectFinished { session: 1 });
        assert_eq!(app.next_step(), Some(NextStep::ConnectAgain));
    }

    /// 1 番と 2 番の両方が対象で、接続を試しているところ。
    fn trying(states: [ConnectState; 2]) -> App {
        let mut app = written(ServicesResult::None, ServiceResult::Restarted);
        done(&mut app);
        exits(&mut app, DONE_EXIT);
        connect(&mut app, 1, 1, states[0]);
        connect(&mut app, 1, 2, states[1]);
        app
    }

    fn reconnect(last: u8, result: ReconnectResult) -> HelperEvent {
        let address = addr(last);
        HelperEvent::Reconnect { address, result }
    }

    #[test]
    fn the_next_step_is_the_first_that_applies() {
        use ConnectState::*;
        let fix = |key, adapter| NextStep::Fix { key, adapter };
        for (states, expected) in [
            ([PowerOff, Unavailable], NextStep::TurnPowerOn),
            ([KeyRejected, PowerOff], NextStep::TurnPowerOn),
            ([Unavailable, Failed], NextStep::ConnectManually),
            ([KeyRejected, KeyRejected], fix(true, false)),
            ([Connected, KeyRejected], fix(true, false)),
            ([NotFound, Ready], fix(false, true)),
            ([NotFound, KeyRejected], fix(true, true)),
            ([KeyRejected, Failed], NextStep::ConnectAgain),
            ([Failed, NotFound], NextStep::ConnectAgain),
            ([Ready, Connected], NextStep::Done),
        ] {
            let mut app = trying(states);
            app.update(Event::ConnectFinished { session: 1 });
            assert_eq!(app.next_step(), Some(expected), "{states:?}");
        }
        // 試している間は、今か次に試すデバイスを示す。出ていないボタンは案内しない。
        for (states, current) in [
            ([Failed, Connecting], Some(2)),
            ([Failed, Waiting], Some(2)),
            ([Waiting, Connecting], Some(2)),
            ([KeyRejected, Failed], Some(2)),
            ([PowerOff, Connecting], Some(2)),
            ([Unavailable, Failed], Some(2)),
            ([KeyRejected, NotFound], None),
        ] {
            let app = trying(states);
            let step = NextStep::TurnDevicesOn(current.map(id), 2);
            assert_eq!(app.next_step(), Some(step), "{states:?}");
        }
    }

    #[test]
    fn the_wait_for_the_helper_tells_whether_connecting_follows() {
        let mut app = written(ServicesResult::Kept, ServiceResult::Restarted);
        assert_eq!(app.next_step(), Some(NextStep::WaitForHelper));
        assert!(app.is_queue_moving());
        helper(&mut app, vec![power(PowerResult::Timeout)]);
        assert_eq!(app.next_step(), Some(NextStep::WaitForHelperOnly));
        assert!(!app.is_queue_moving());
        assert_eq!(done(&mut app), []);
        assert_eq!(app.next_step(), Some(NextStep::TurnPowerOn));

        let app = written(ServicesResult::Kept, ServiceResult::StopFailed);
        assert_eq!(app.next_step(), Some(NextStep::WaitForHelperOnly));
    }

    /// 済んでいない対象がなければ、途中の案内は出さない。
    #[test]
    fn nothing_is_asked_without_a_waiting_device() {
        // 対象なし。
        for result in [ServiceResult::Restarted, ServiceResult::Skipped] {
            let mut app = at_devices(&[2], &[2]);
            press(&mut app, &[SPACE, Enter, Right, Enter]);
            helper(
                &mut app,
                vec![READY, replaced_event(2, "d1"), service(result)],
            );
            assert_eq!(app.next_step(), None);
            helper(&mut app, vec![power(PowerResult::Timeout)]);
            assert_eq!(app.next_step(), None);
            assert_eq!(done(&mut app), []);
            assert_eq!(app.next_step(), None, "{result:?}");
        }
        // 補助コマンドの再接続で全台が済んでも、終わるまでは何も出さない。
        let mut app = written(ServicesResult::Kept, ServiceResult::Restarted);
        let connected = reconnect(1, ReconnectResult::Connected);
        let others = reconnect(8, ReconnectResult::Trying);
        helper(&mut app, vec![connected, others]);
        assert_eq!(app.next_step(), None);
        helper(&mut app, vec![power(PowerResult::Timeout)]);
        assert_eq!(app.next_step(), None);
        helper(&mut app, vec![power(PowerResult::Ok)]);
        done(&mut app);
        assert_eq!(app.next_step(), Some(NextStep::Done));
    }

    #[test]
    fn a_needed_restart_hides_the_completion() {
        for systemd in [true, false] {
            let mut app = trying([ConnectState::Connected; 2]);
            app.env.systemd = systemd;
            app.update(Event::ConnectFinished { session: 1 });
            assert_eq!(app.next_step(), Some(NextStep::Done));
            assert_eq!(app.restart_need(), RestartNeed::NotNeeded);
            // 対応サービスの一覧を引き継いだデバイスは、対象にならない。
            press(&mut app, &[Esc, Enter]);
            press(&mut app, &[Right].repeat(1 + usize::from(systemd)));
            press(&mut app, &[Enter]);
            helper(&mut app, vec![READY, replaced_event(2, "d1")]);
            // 1 番は、前に書いた設定が残っている。
            let failed = device_event(1, DeviceResult::Failed);
            helper(&mut app, vec![failed, service(ServiceResult::Skipped)]);
            done(&mut app);
            exits(&mut app, DONE_EXIT);
            assert_eq!(app.unconnected(), []);
            assert_eq!(app.restart_need(), RestartNeed::Needed);
            assert_eq!(app.next_step(), None, "systemd: {systemd}");
            let q = KeyCode::Char('q');
            assert!(press(&mut app, &[q]).is_empty());
            assert_eq!(press(&mut app, &[q]), [Effect::Quit]);
        }
    }

    #[test]
    fn without_systemd_trying_to_connect_weakens_the_restart() {
        let q = KeyCode::Char('q');
        // 接続を試し終えた状態。
        let tried = |state| {
            let mut app = written(ServicesResult::Kept, ServiceResult::Skipped);
            app.env.systemd = false;
            done(&mut app);
            exits(&mut app, DONE_EXIT);
            assert_eq!(app.restart_need(), RestartNeed::Needed);
            press(&mut app, &[Right, Enter]);
            assert_eq!(app.restart_need(), RestartNeed::Unknown);
            connect(&mut app, 1, 1, state);
            app.update(Event::ConnectFinished { session: 1 });
            app
        };
        let mut app = tried(ConnectState::Failed);
        assert_eq!(app.restart_need(), RestartNeed::Unknown);
        assert!(press(&mut app, &[q]).is_empty());
        let mut app = tried(ConnectState::Connected);
        assert_eq!(app.restart_need(), RestartNeed::NotNeeded);
        assert_eq!(press(&mut app, &[q]), [Effect::Quit]);

        // 新しい設定は、もう一度再起動するまで読まれない。
        let stage = HelperEvent::Stage {
            name: StageName::Writing,
        };
        let write =
            |last, result| vec![device_event(last, result), service(ServiceResult::Skipped)];
        for (events, exit, expected) in [
            (
                write(1, DeviceResult::Created),
                DONE_EXIT,
                RestartNeed::Needed,
            ),
            (
                write(1, DeviceResult::Failed),
                DONE_EXIT,
                RestartNeed::Unknown,
            ),
            (
                vec![service(ServiceResult::StartFailed)],
                DONE_EXIT,
                RestartNeed::Needed,
            ),
            (vec![stage], (Some(137), true, false), RestartNeed::Needed),
        ] {
            let mut app = tried(ConnectState::Failed);
            press(&mut app, &[Esc, Enter, Right, Enter]);
            assert_eq!(app.screen(), ScreenId::Writing);
            helper(&mut app, vec![READY]);
            helper(&mut app, events.clone());
            exits(&mut app, exit);
            assert_eq!(app.restart_need(), expected, "{events:?}");
            let is_restart = app.next_step() == Some(NextStep::Restart);
            assert_eq!(is_restart, expected == RestartNeed::Needed);
        }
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
            (Ready, Ready),
        ] {
            let mut app = trying([state, Connecting]);
            assert!(app.is_queue_moving());
            assert_eq!(press(&mut app, &[Right, Enter]), [Effect::StopConnecting]);
            assert!(!app.is_queue_moving());
            assert_eq!(app.connect_state(id(1)), expected);
            assert_eq!(app.connect_state(id(2)), Waiting);
            // もう一度選べば、済んだもの以外をすべて試し直す。
            let targets: &[u8] = if state == Ready { &[2] } else { &[1, 2] };
            assert_eq!(press(&mut app, &[Right, Enter]), [connecting(2, targets)]);
            let again = if state == Ready { Ready } else { Waiting };
            assert_eq!(app.connect_state(id(1)), again);
        }
    }

    #[test]
    fn a_rejected_key_is_not_done_even_if_bluez_shows_a_connection() {
        let connected = |devices: &[u8]| {
            let mut state = bluez(devices).unwrap();
            for device in &mut state.devices {
                device.connected = true;
            }
            Event::Bluez(Some(state))
        };
        let mut app = trying([ConnectState::KeyRejected, ConnectState::NotFound]);
        app.update(Event::ConnectFinished { session: 1 });
        app.update(connected(&[1, 2]));
        assert_eq!(app.unconnected(), [id(1)]);
        assert_eq!(app.connect_state(id(1)), ConnectState::KeyRejected);

        // 使用中だったデバイスは、戻ったと分かれば案内をやめる。
        let mut app = written(ServicesResult::Kept, ServiceResult::Restarted);
        for (last, result) in [
            (7, ReconnectResult::NotFound),
            (8, ReconnectResult::Failed),
            (6, ReconnectResult::Failed),
        ] {
            helper(&mut app, vec![reconnect(last, result)]);
        }
        let results = |app: &App| -> Vec<_> { app.outcome.reconnect.iter().map(|r| r.1).collect() };
        let before = results(&app);
        app.update(connected(&[7, 8]));
        assert_eq!(results(&app), before, "補助コマンドの動作中");
        done(&mut app);
        exits(&mut app, DONE_EXIT);
        app.update(connected(&[7, 8]));
        assert_eq!(results(&app), before, "接続を試している");
        app.update(Event::ConnectFinished { session: 1 });
        app.update(connected(&[7, 8]));
        use ReconnectResult::{Connected, Failed};
        assert_eq!(results(&app), [Connected, Connected, Failed]);
    }

    #[test]
    fn there_is_one_primary_button_and_the_focus_follows_its_button() {
        let (mut app, _) = writing();
        helper(
            &mut app,
            vec![
                READY,
                device_event(1, DeviceResult::Created),
                device_event(2, DeviceResult::Failed),
                service(ServiceResult::StopFailed),
                HelperEvent::Done,
            ],
        );
        exits(&mut app, DONE_EXIT);
        let buttons = app.buttons();
        assert_eq!(
            buttons,
            [
                Button::Back,
                Button::ConnectAgain,
                Button::Retry,
                Button::RestartNow
            ]
        );
        let is_primary = |b: &&Button| app.button_role(**b) == Role::Primary;
        let primary: Vec<_> = buttons.iter().filter(is_primary).collect();
        assert_eq!(primary, [&Button::ConnectAgain]);

        press(&mut app, &[Right, Enter, Right, Right]);
        assert_eq!(app.buttons()[app.focus], Button::Retry);
        connect(&mut app, 1, 1, ConnectState::Connected);
        app.update(Event::ConnectFinished { session: 1 });
        assert_eq!(app.buttons()[app.focus], Button::Retry);
        assert_eq!(app.focus, 1);
    }

    #[test]
    fn quitting_needs_a_second_press_while_something_is_left() {
        let q = KeyCode::Char('q');
        let unfinished = || {
            let mut app = written(ServicesResult::Kept, ServiceResult::Skipped);
            done(&mut app);
            exits(&mut app, DONE_EXIT);
            app
        };
        // 結果、一覧、確認、取得手順、場所の指定。
        for path in [
            &[][..],
            &[Esc],
            &[Esc, Enter],
            &[KeyCode::Char('?')],
            &[Esc, Esc],
            &[Esc, Esc, Esc],
        ] {
            let mut app = unfinished();
            press(&mut app, path);
            let screen = app.screen();
            assert!(press(&mut app, &[q]).is_empty(), "{screen:?}");
            assert_eq!(app.notice, Some(Notice::QuitPending));
            assert_eq!(app.screen(), screen);
            // ほかのキーで取り消す。
            press(&mut app, &[KeyCode::PageUp]);
            assert_eq!(app.notice, None);
            assert!(press(&mut app, &[q]).is_empty());
            assert_eq!(press(&mut app, &[q]), [Effect::Quit], "{screen:?}");
        }
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(unfinished().update(Event::Key(ctrl_c)), [Effect::Quit]);

        // 全台が済めば、1 回で終了する。
        let mut app = written(ServicesResult::Kept, ServiceResult::Restarted);
        done(&mut app);
        exits(&mut app, DONE_EXIT);
        assert!(press(&mut app, &[q]).is_empty());
        connect(&mut app, 1, 1, ConnectState::Connected);
        app.update(Event::ConnectFinished { session: 1 });
        press(&mut app, &[Esc]);
        assert_eq!(press(&mut app, &[q]), [Effect::Quit]);
    }

    #[test]
    fn a_sudden_end_keeps_how_to_undo() {
        let (mut app, _) = writing();
        let stage = HelperEvent::Stage {
            name: StageName::Writing,
        };
        helper(&mut app, vec![READY, stage, replaced_event(2, "d1")]);
        app.update(exited(Some(137), true, false));
        let error = app.error.as_ref().unwrap();
        assert_eq!(error.failure, Failure::HelperDied);
        assert!(error.received.contains(&(ADAPTER, addr(2))));
        assert_eq!(app.outcome.undos[0].script, "/b/d1/restore.sh");
        press(&mut app, &[Esc, Esc, KeyCode::Char('r')]);
        assert_eq!(app.screen(), ScreenId::Result);
        assert_eq!(app.buttons(), [Button::Back, Button::RestartNow]);
    }

    #[test]
    fn retrying_after_a_sudden_end_replaces_what_was_written() {
        // 1 番は新規、2 番は置き換え。1 番だけ書けたと分かった後に終わった。
        let (mut app, _) = writing();
        let stage = HelperEvent::Stage {
            name: StageName::Writing,
        };
        let created = device_event(1, DeviceResult::Created);
        helper(&mut app, vec![READY, stage, created]);
        app.update(exited(Some(137), true, false));
        let effects = press(&mut app, &[Enter]);
        let replaces = |effects: &[Effect]| match effects {
            [
                Effect::RunHelper {
                    request: Request::Write { devices, .. },
                    ..
                },
            ] => devices.iter().map(|d| d.replace).collect::<Vec<_>>(),
            _ => panic!("{effects:?}"),
        };
        assert_eq!(replaces(&effects), [true, true]);
        // 認証を取り消してからやり直しても、同じ要求を送る。
        app.update(exited(Some(126), false, false));
        assert_eq!(press(&mut app, &[Enter]), effects);
    }

    #[test]
    fn a_device_not_known_to_be_written_is_retried_as_it_was() {
        let (mut app, first) = writing();
        let stage = HelperEvent::Stage {
            name: StageName::Writing,
        };
        helper(&mut app, vec![READY, stage]);
        app.update(exited(Some(137), true, false));
        assert_eq!(press(&mut app, &[Enter]), first);
    }

    #[test]
    fn nothing_to_retry_in_this_list_never_reaches_the_confirmation() {
        let (mut app, _) = writing();
        helper(
            &mut app,
            vec![
                READY,
                device_event(1, DeviceResult::AlreadyExists),
                device_event(2, DeviceResult::AlreadyExists),
                service(ServiceResult::Skipped),
            ],
        );
        // 終わるのを待つ間に、別の場所を読み込む。
        press(&mut app, &[Esc, Esc, Down]);
        app.update(Event::Paste("/other".into()));
        press(&mut app, &[Enter, Right, Enter]);
        app.update(Event::Loaded(Ok(loaded(&[1, 5]))));
        helper(&mut app, vec![HelperEvent::Done]);
        press(&mut app, &[KeyCode::Char('r'), Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Devices);
        assert_eq!(app.selected(), [(ADAPTER, addr(1))]);
        assert_eq!(app.notice, Some(Notice::UnwrittenNotListed(1)));

        press(&mut app, &[Esc]);
        app.update(Event::Paste("2".into()));
        press(&mut app, &[Enter, Right, Enter]);
        app.update(Event::Loaded(Ok(loaded(&[5]))));
        press(&mut app, &[KeyCode::Char('r'), Right, Enter]);
        assert_eq!(app.screen(), ScreenId::Devices);
        assert_eq!(app.notice, Some(Notice::UnwrittenNotListed(2)));
        assert!(press(&mut app, &[Enter]).is_empty());
        assert_eq!(app.screen(), ScreenId::Devices, "0 台では進めない");
    }

    #[test]
    fn one_name_is_used_everywhere() {
        let mut app = at_devices(&[1], &[]);
        let mut data = loaded(&[1]);
        data.adapters[0].devices[0].name = None;
        press(&mut app, &[Esc, Enter]);
        app.update(Event::Loaded(Ok(data)));
        let id = (ADAPTER, addr(1));
        assert_eq!(app.name(id), None);
        let mut state = bluez(&[1]).unwrap();
        state.devices[0].name = Some("In Linux".into());
        app.update(Event::Bluez(Some(state)));
        assert_eq!(app.name(id), Some("In Linux"));
        press(&mut app, &[SPACE]);
        write_only(&mut app, vec![replaced_event(1, "d1")]);
        // 置き換えた後は、BlueZ から名前が消える。
        app.update(Event::Bluez(bluez(&[1])));
        for name in [app.name(id), app.result_name(id)] {
            assert_eq!(name, Some("In Linux"));
        }
        assert_eq!(app.reconnected_name(addr(1)), Some("In Linux"));
        assert_eq!(app.reconnected_name(addr(8)), None);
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
    fn a_question_about_the_source_survives_a_change_of_the_drives() {
        let mut app = at_devices(&[1], &[]);
        press(&mut app, &[SPACE, Esc, Down]);
        app.update(Event::Paste("/other".into()));
        press(&mut app, &[Enter, Right]);
        drives(&mut app, &["/a", "/b"]);
        assert_eq!(app.buttons(), [Button::Back, Button::Continue]);
        assert_eq!(app.focus, 1);
        assert_eq!(app.selected(), [(ADAPTER, addr(1))]);
        let other = Source::WindowsDrive("/other".into());
        assert_eq!(press(&mut app, &[Enter]), [Effect::Load(other)]);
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
        assert_eq!(press(&mut app, &[Esc]), find, "一覧から");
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
