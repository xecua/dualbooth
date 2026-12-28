//! 画面の状態遷移。入出力はせず、必要な処理は [`Effect`] として返す。

mod modal;
mod record;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use dualbooth_core::elevate::Elevator;
use dualbooth_core::protocol::{
    self, DeviceRequest, DeviceResult, HelperEvent, ReconnectResult, RejectCode, Request,
    ServiceResult, ServicesResult, StageName,
};
use dualbooth_core::{
    Adapter, BdAddr, BluezState, BtKeyboard, ConnectState, Device, DeviceKind, LinuxStatus,
    LoadError, Loaded, Source, StaleReason,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

pub use self::modal::Button;
pub(crate) use self::modal::{ErrorState, Failure, Layer, Location, Modal, RetryAction};
pub(crate) use self::record::{
    Activity, NextStep, Record, Records, RestartNeed, RowState, ServiceDown, Success, Undo,
};
use crate::format;
use crate::text::Lang;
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

/// 最前面のモーダル。`Devices` は、モーダルのないメイン画面。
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
    /// 最初の接続を試し終えたか、やめた。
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
        device: DeviceId,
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

pub(crate) struct Data {
    pub source: Source,
    pub adapters: Vec<Adapter>,
    pub stale: Vec<StaleReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    /// フォーカスのあるデバイスは書き込めない。
    CannotWrite,
    /// 書き込み中は閉じられない。
    NoInput,
    /// 場所の入力欄には、文字のキーでは移れない。
    ArrowToInput,
    /// 終わっていない操作がある。もう一度 q を押すと終了する。
    QuitPending,
}

/// 動作中の補助コマンド。
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub device: DeviceId,
    pub request: Request,
    pub is_authenticated: bool,
    pub stage: Option<StageName>,
    /// 書き込む内容の読み込み元。
    source: Option<Source>,
    /// デバイスの記録を、この実行のものに改めた。
    has_begun: bool,
    /// 書き込みの結果が届いた。
    has_written: bool,
    /// サービスの結果が届いた。
    pub has_result: bool,
}

impl Run {
    fn is_restart_only(&self) -> bool {
        matches!(self.request, Request::Restart { .. })
    }
}

/// 最初の接続の試行。同時に 1 つだけ。
#[derive(Debug, Clone, Copy)]
struct Attempt {
    /// 始めるたびに増やす。前の試行の、遅れて届く経過と区別する。
    session: u32,
    device: DeviceId,
    is_running: bool,
}

/// 確認で承認する内容のうち、開いている間に変わりうるもの。
#[derive(Debug, Clone, Copy)]
struct Plan {
    status: LinuxStatus,
    is_keyboard: bool,
    can_write: bool,
    /// 中止する接続。
    attempt: Option<DeviceId>,
    has_queue: bool,
}

impl Plan {
    /// `before` を読んだ利用者が、読み直さなければならないか。中止するものが減っただけなら要らない。
    fn differs_from(&self, before: &Self) -> bool {
        self.status != before.status
            || self.is_keyboard != before.is_keyboard
            || self.can_write != before.can_write
            || (self.attempt.is_some() && self.attempt != before.attempt)
            || (self.has_queue && !before.has_queue)
    }
}

/// Vim 系のキーが指す、既存のキー。
fn vim_alias(key: KeyEvent) -> Option<KeyCode> {
    // Shift の印は端末によって付かないので、大文字と小文字だけで見分ける。
    let modifiers = key.modifiers.difference(KeyModifiers::SHIFT);
    let KeyCode::Char(c) = key.code else {
        return None;
    };
    Some(match (c, modifiers) {
        ('j', KeyModifiers::NONE) => KeyCode::Down,
        ('k', KeyModifiers::NONE) => KeyCode::Up,
        ('h', KeyModifiers::NONE) => KeyCode::Left,
        ('l', KeyModifiers::NONE) => KeyCode::Right,
        ('g', KeyModifiers::NONE) => KeyCode::Home,
        ('G', KeyModifiers::NONE) => KeyCode::End,
        ('d', KeyModifiers::CONTROL) => KeyCode::PageDown,
        ('u', KeyModifiers::CONTROL) => KeyCode::PageUp,
        _ => return None,
    })
}

pub struct App {
    pub(crate) config: Config,
    pub(crate) env: Environment,
    pub(crate) size: (u16, u16),
    pub(crate) ticks: usize,

    // メイン画面
    pub(crate) data: Option<Data>,
    /// 一覧のフォーカス。読み直しても追えるよう、番号ではなくデバイスで持つ。
    cursor: Option<DeviceId>,
    pub(crate) detail_scroll: usize,
    bluez: Option<BluezState>,
    /// 書き込みに成功したか、書き込もうとして登録があると分かったデバイス。
    /// bluetoothd を再起動するまで、BlueZ への問い合わせには現れない。
    known_paired: BTreeSet<DeviceId>,
    /// これまでに分かった Linux での名前。置き換えると BlueZ から消えるので、残しておく。
    linux_names: BTreeMap<DeviceId, String>,
    pub(crate) keyboards: Vec<BtKeyboard>,

    /// 重ねたモーダル。末尾が最前面。空ならメイン画面だけ。
    layers: Vec<Layer>,
    pub(crate) notice: Option<Notice>,

    // 入力の下書き。モーダルを閉じても残る。
    pub(crate) method: usize,
    locations: [Location; 3],
    /// C ドライブの候補を調べている。
    pub(crate) is_finding_drives: bool,

    pub(crate) records: Records,

    // 裏で続くもの
    attempt: Option<Attempt>,
    last_session: u32,
    /// 最初の接続を自動で始める順番待ち。
    queue: Vec<DeviceId>,
    pub(crate) run: Option<Run>,
    /// 終了通知より先に結果が決まった補助コマンドの数。遅れて届く通知は、もう使わない。
    unfinished_exits: usize,
    /// 利用者が待つのをやめた読み込みの数。その結果は、届いても使わない。
    abandoned_loads: usize,
    elevator: usize,
}

impl App {
    pub fn new(config: Config, env: Environment) -> Self {
        Self {
            config,
            env,
            size: (MIN_WIDTH, MIN_HEIGHT),
            ticks: 0,
            data: None,
            cursor: None,
            detail_scroll: 0,
            bluez: None,
            known_paired: BTreeSet::new(),
            linux_names: BTreeMap::new(),
            keyboards: Vec::new(),
            layers: vec![Modal::Source.into()],
            notice: None,
            method: 0,
            locations: Default::default(),
            is_finding_drives: false,
            records: Records::default(),
            attempt: None,
            last_session: 0,
            queue: Vec::new(),
            run: None,
            unfinished_exits: 0,
            abandoned_loads: 0,
            elevator: 0,
        }
    }

    /// 最前面のモーダル。なければ `Devices`。
    pub fn screen(&self) -> ScreenId {
        if self.size.0 < MIN_WIDTH || self.size.1 < MIN_HEIGHT {
            ScreenId::TooSmall
        } else {
            self.front()
        }
    }

    /// 開いているモーダル。下から順。端末の大きさによらない。
    pub fn modals(&self) -> Vec<ScreenId> {
        self.layers.iter().map(|l| l.modal.screen()).collect()
    }

    /// 一覧でフォーカスのあるデバイス。
    pub fn focused(&self) -> Option<DeviceId> {
        self.cursor
    }

    /// 確認・進行・結果のモーダルが扱うデバイス。
    pub fn target(&self) -> Option<DeviceId> {
        self.layers.iter().rev().find_map(|l| l.modal.device())
    }

    pub fn update(&mut self, event: Event) -> Vec<Effect> {
        let shown = self.screen();
        let before: Vec<_> = self
            .layers
            .iter()
            .map(|l| {
                (
                    l.modal.screen(),
                    l.modal.device(),
                    self.buttons_of(&l.modal),
                )
            })
            .collect();
        let plan = self.plan();
        let mut effects = self.handle(event);

        // 経過の更新でボタンが増減しても、フォーカスは同じボタンに保つ。
        for (i, (screen, device, buttons)) in before.iter().enumerate() {
            let Some(layer) = self.layers.get(i) else {
                break;
            };
            let updated = self.buttons_of(&layer.modal);
            let is_same = (layer.modal.screen(), layer.modal.device()) == (*screen, *device);
            if is_same && updated != *buttons {
                let position = |button: &Button| updated.iter().position(|b| b == button);
                let focused = buttons.get(layer.focus).and_then(position);
                self.layers[i].focus = focused.or_else(|| position(&Button::Back)).unwrap_or(0);
            }
        }
        // 確認している内容が変わったら、読み直さずに実行されないよう初期選択に戻す。
        if let (Some((before, _)), Some((after, layer))) = (plan, self.plan())
            && after.differs_from(&before)
        {
            self.layers[layer].focus = 0;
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
            Event::Key(key) => return self.on_key(key),
            Event::Paste(text) => self.on_paste(&text),
            Event::Resize(width, height) => {
                self.size = (width, height);
                self.detail_scroll = self.detail_scroll.min(ui::max_detail_scroll(self));
                let max = ui::max_scroll(self);
                if let Some(layer) = self.layers.last_mut() {
                    layer.scroll = layer.scroll.min(max);
                }
            }
            Event::Tick => self.ticks = self.ticks.wrapping_add(1),
            Event::Loaded(result) => return self.on_loaded(result),
            Event::Bluez(state) => self.on_bluez(state),
            Event::Keyboards(keyboards) => self.keyboards = keyboards,
            Event::Helper(event) => return self.on_helper(event),
            Event::HelperExited {
                code,
                ready_seen,
                done_seen,
            } => return self.on_helper_exited(code, ready_seen, done_seen),
            Event::Connect {
                session,
                device,
                state,
            } => self.on_connect(session, device, state),
            Event::ConnectFinished { session } => return self.on_connect_finished(session),
            Event::Drives(drives) => self.on_drives(drives),
        }
        vec![]
    }

    // ---- 描画が使う問い合わせ ----

    pub(crate) fn layer(&self) -> Option<&Layer> {
        self.layers.last()
    }

    /// 端末の大きさによらず、最前面のもの。
    fn front(&self) -> ScreenId {
        self.layer().map_or(ScreenId::Devices, |l| l.modal.screen())
    }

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

    /// 今の読み込み元にあるデバイス。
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

    pub(crate) fn is_writable(&self, id: DeviceId) -> bool {
        self.device(id).is_some_and(Device::is_writable)
    }

    /// 記録だけがあり、今の読み込み元にないデバイス。アドレス順。
    pub(crate) fn unlisted(&self) -> impl Iterator<Item = DeviceId> {
        self.records
            .iter()
            .map(|(id, _)| id)
            .filter(|&id| self.device(id).is_none())
    }

    /// 一覧の全行。
    pub(crate) fn rows(&self) -> Vec<DeviceId> {
        let listed = self.devices().map(|(a, d)| (a, d.address));
        listed.chain(self.unlisted()).collect()
    }

    pub(crate) fn kind(&self, id: DeviceId) -> Option<DeviceKind> {
        let listed = self.device(id).map(|d| d.kind);
        listed.or_else(|| self.records.get(id).map(|r| r.kind))
    }

    pub(crate) fn linux_name(&self, id: DeviceId) -> Option<&str> {
        self.linux_names.get(&id).map(String::as_str)
    }

    /// 全画面で使う、デバイスの名前。Windows での名前、書き込んだ時点の名前、Linux での名前の順。
    pub(crate) fn name(&self, id: DeviceId) -> Option<&str> {
        self.device(id)
            .and_then(|d| d.name.as_deref())
            .or_else(|| self.records.get(id).and_then(|r| r.name.as_deref()))
            .or_else(|| self.linux_name(id))
    }

    /// 一覧の行と文の中で使う名前。同じ名前のデバイスを見分けられるようにする。
    pub(crate) fn label(&self, id: DeviceId, columns: usize) -> String {
        let others: Vec<(Option<&str>, DeviceId)> = self
            .rows()
            .into_iter()
            .filter(|&other| other != id)
            .map(|other| (self.name(other), other))
            .collect();
        format::device_label(self.name(id), id, &others, columns)
    }

    /// 再接続の応答にはアダプターがないので、アドレスだけから探す。
    pub(crate) fn reconnected_name(&self, address: BdAddr) -> Option<&str> {
        self.rows()
            .into_iter()
            .chain(self.linux_names.keys().copied())
            .filter(|id| id.1 == address)
            .find_map(|id| self.name(id))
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

    /// 使用中の Bluetooth キーボードか。
    pub(crate) fn is_keyboard(&self, id: DeviceId) -> bool {
        self.keyboards.iter().any(|k| k.address == Some(id.1))
    }

    pub(crate) fn elevator(&self) -> Option<Elevator> {
        self.env.elevators.get(self.elevator).copied()
    }

    pub(crate) fn activity(&self) -> Activity<'_> {
        Activity {
            systemd: self.env.systemd,
            run: self.run.as_ref().map(|r| (r.device, r.has_result)),
            attempt: self.attempted(),
            queue: &self.queue,
        }
    }

    /// 最初の接続を試しているデバイス。
    pub(crate) fn attempted(&self) -> Option<DeviceId> {
        self.attempt.filter(|a| a.is_running).map(|a| a.device)
    }

    pub(crate) fn restart_need(&self, id: DeviceId) -> RestartNeed {
        self.records.restart_need(id, self.env.systemd)
    }

    pub(crate) fn next_step(&self, id: DeviceId) -> Option<NextStep> {
        self.records.next_step(id, &self.activity())
    }

    /// 順番待ちで、待っていれば自動で試されるか。
    pub(crate) fn is_waiting(&self, id: DeviceId) -> bool {
        self.records.is_waiting(id, &self.activity())
    }

    /// `id` のほかに、順番待ちのデバイスがあるか。
    pub(crate) fn has_queue_besides(&self, id: DeviceId) -> bool {
        self.queue.iter().any(|&waiting| waiting != id)
    }

    /// 開いている確認の内容と、そのモーダルの位置。
    fn plan(&self) -> Option<(Plan, usize)> {
        let find = |(i, l): (usize, &Layer)| match l.modal {
            Modal::Confirm(id) => Some((id, i)),
            _ => None,
        };
        let (id, layer) = self.layers.iter().enumerate().rev().find_map(find)?;
        let plan = Plan {
            status: self.status(id),
            is_keyboard: self.is_keyboard(id),
            can_write: self.run.is_none(),
            attempt: self.attempted(),
            has_queue: self.has_queue_besides(id),
        };
        Some((plan, layer))
    }

    // ---- ボタン ----

    /// 最前面のモーダルのボタン。
    pub(crate) fn buttons(&self) -> Vec<Button> {
        self.layer()
            .map_or_else(Vec::new, |l| self.buttons_of(&l.modal))
    }

    fn buttons_of(&self, modal: &Modal) -> Vec<Button> {
        match modal {
            Modal::Stale(_) => vec![Button::Back, Button::Continue],
            // 補助コマンドは、同時に 2 つ動かせない。
            Modal::Confirm(_) if self.run.is_some() => vec![Button::Back],
            Modal::Confirm(_) if self.env.systemd => {
                vec![Button::Back, Button::WriteAndRestart, Button::WriteOnly]
            }
            Modal::Confirm(_) => vec![Button::Back, Button::WriteOnly],
            Modal::Result(id) => self.result_buttons(*id),
            Modal::Error(error) => {
                let mut buttons = vec![Button::Retry];
                let is_auth = matches!(error.failure, Failure::AuthCancelled | Failure::AuthFailed);
                if is_auth && self.env.elevators.len() > 1 {
                    buttons.push(Button::ChooseElevator);
                }
                buttons.push(Button::Back);
                buttons
            }
            Modal::Source
            | Modal::Location
            | Modal::Loading(_)
            | Modal::Writing(_)
            | Modal::Guide => vec![],
        }
    }

    /// 結果のボタン。［閉じる］のほかに、接続か再起動を 1 つと、書き直しを 1 つまで。
    pub(crate) fn result_buttons(&self, id: DeviceId) -> Vec<Button> {
        let mut buttons = vec![Button::Back];
        let Some(record) = self.records.get(id) else {
            return buttons;
        };
        if self.attempted() == Some(id) {
            buttons.push(Button::StopConnecting);
            return buttons;
        }
        if self.run.is_some() {
            return buttons;
        }
        let must_restart = self.restart_need(id) == RestartNeed::Needed;
        // systemd がなければ、手動で再起動したかどうかは分からないので、いつでも選べる。
        if record.is_unconnected() && !(self.env.systemd && must_restart) {
            buttons.push(Button::ConnectAgain);
        } else if self.env.systemd && must_restart {
            buttons.push(Button::RestartNow);
        }
        if self.is_writable(id) {
            buttons.push(if record.is_written() {
                Button::WriteAgain
            } else {
                Button::Retry
            });
        }
        buttons
    }

    /// 最前面のモーダルでの、ボタンの種類。主操作は 1 つまで。
    pub(crate) fn button_role(&self, button: Button) -> Role {
        let may_replace = || {
            let target = self.target();
            target.is_some_and(|id| self.status(id) != LinuxStatus::NotPaired)
        };
        let has = |button| self.buttons().contains(&button);
        match button {
            Button::WriteAndRestart if may_replace() => Role::Danger,
            Button::WriteOnly if self.env.systemd => Role::Secondary,
            Button::WriteOnly if may_replace() => Role::Danger,
            Button::Retry if has(Button::ConnectAgain) || has(Button::RestartNow) => {
                Role::Secondary
            }
            Button::WriteAndRestart
            | Button::WriteOnly
            | Button::Continue
            | Button::Retry
            | Button::ConnectAgain
            | Button::RestartNow => Role::Primary,
            Button::Back | Button::WriteAgain | Button::ChooseElevator | Button::StopConnecting => {
                Role::Secondary
            }
        }
    }

    // ---- 最初の接続 ----

    fn start_connecting(&mut self, id: DeviceId) -> Vec<Effect> {
        self.last_session += 1;
        let session = self.last_session;
        let Some(record) = self.records.get_mut(id) else {
            return vec![];
        };
        record.forget_connection();
        record.session = Some(session);
        // 利用者が電源を入れてから選んでいるので、前に調べた結果は当てはまらない。
        self.records.clear_power();
        self.queue.retain(|&waiting| waiting != id);
        self.attempt = Some(Attempt {
            session,
            device: id,
            is_running: true,
        });
        vec![Effect::Connect {
            session,
            device: id,
        }]
    }

    /// 順番待ちの先頭を始める。
    fn connect_next(&mut self) -> Vec<Effect> {
        match self.queue.first() {
            Some(&id) => self.start_connecting(id),
            None => vec![],
        }
    }

    /// 試している接続を中止したことにする。続いていたら真。
    fn interrupt(&mut self) -> bool {
        let Some(attempt) = self.attempt.as_mut().filter(|a| a.is_running) else {
            return false;
        };
        attempt.is_running = false;
        if let Some(record) = self.records.get_mut(attempt.device) {
            use ConnectState::{Connecting, Failed, Waiting};
            record.is_interrupted = true;
            // 結果が確定したものは、待っても変わらないので、次に試すまで残す。
            if matches!(record.connect, Connecting | Waiting | Failed) {
                record.connect = Waiting;
            }
        }
        true
    }

    /// 試している接続をやめ、続きも始めない。
    fn stop_connecting(&mut self) -> Vec<Effect> {
        self.queue.clear();
        if self.interrupt() {
            vec![Effect::StopConnecting]
        } else {
            vec![]
        }
    }

    fn on_connect(&mut self, session: u32, id: DeviceId, state: ConnectState) {
        let Some(record) = self.records.get_mut(id) else {
            return;
        };
        if record.session != Some(session) {
            return;
        }
        // やめた後に届く経過は、つながっていた場合だけ使う。
        if state.is_done() {
            self.connected(id, state);
        } else if self
            .attempt
            .is_some_and(|a| a.is_running && a.session == session)
        {
            record.connect = state;
        }
    }

    fn on_connect_finished(&mut self, session: u32) -> Vec<Effect> {
        match &mut self.attempt {
            Some(attempt) if attempt.is_running && attempt.session == session => {
                attempt.is_running = false;
                self.connect_next()
            }
            _ => vec![],
        }
    }

    /// 最初の接続が済んだ。
    fn connected(&mut self, id: DeviceId, state: ConnectState) {
        self.records.on_connected(id, state, self.env.systemd);
        self.queue.retain(|&waiting| waiting != id);
        // 手動で再起動されていたと分かったので、前に書いたデバイスも続けて試す。
        if !self.env.systemd && self.attempted().is_some() {
            for ready in self.records.queue(None) {
                if !self.queue.contains(&ready) {
                    self.queue.push(ready);
                }
            }
        }
    }

    /// BlueZ の状態から、ほかの方法でつながったデバイスと、後から戻ったデバイスを反映する。
    fn note_connected(&mut self) {
        // 接続を試した直後は、下位の接続が残っているだけでもつながって見える。
        let is_unreliable =
            self.attempted().is_some() || self.run.is_some() || self.records.service_down.is_some();
        if is_unreliable {
            return;
        }
        let connected: Vec<DeviceId> = self
            .bluez
            .iter()
            .flat_map(|b| &b.devices)
            .filter(|d| d.connected)
            .map(|d| (d.adapter, d.address))
            .collect();
        for id in connected {
            self.records.on_returned(id.1);
            let can_trust = self.records.get(id).is_some_and(|r| {
                // 鍵の拒否は待たずに返るので、終わった直後でもつながって見える。
                let is_rejected = r.connect == ConnectState::KeyRejected;
                r.is_unconnected() && !r.is_interrupted && !r.needs_restart && !is_rejected
            });
            if can_trust {
                self.connected(id, ConnectState::Connected);
            }
        }
    }

    // ---- モーダルの出し入れ ----

    /// ボタンから次を開く。戻ったときに続けて実行されないよう、フォーカスを初期選択に戻しておく。
    fn open(&mut self, modal: Modal) {
        if let Some(layer) = self.layers.last_mut() {
            layer.focus = 0;
        }
        self.layers.push(modal.into());
    }

    /// 取得手順を除いて最前面のもの。
    fn base(&self) -> Option<&Modal> {
        let mut modals = self.layers.iter().rev().map(|l| &l.modal);
        modals.find(|m| !matches!(m, Modal::Guide))
    }

    /// 届いた通知で、取得手順の下を入れ替える。取得手順は開いたままにする。
    fn rearrange(&mut self, change: impl FnOnce(&mut Vec<Layer>)) {
        let is_guide = |l: &mut Layer| matches!(l.modal, Modal::Guide);
        let guide = self.layers.pop_if(is_guide);
        change(&mut self.layers);
        self.layers.extend(guide);
    }

    /// 書き込みが済んだら、承認前の確認には戻らない。
    fn show_result(&mut self, id: DeviceId) {
        self.rearrange(|layers| *layers = vec![Modal::Result(id).into()]);
        self.notice = None;
    }

    fn fail(&mut self, failure: Failure, retry: RetryAction) {
        let error = ErrorState { failure, retry };
        self.rearrange(|layers| {
            layers.pop_if(|l| matches!(l.modal, Modal::Loading(_) | Modal::Writing(_)));
            // 戻ったときに、読み直さずに実行されないようにする。
            if let Some(layer) = layers.last_mut() {
                layer.focus = 0;
            }
            layers.push(Modal::Error(error).into());
        });
        self.notice = None;
    }

    // ---- キー ----

    fn on_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.kind == KeyEventKind::Release {
            return vec![];
        }
        if self.front() == ScreenId::Writing {
            self.notice = Some(Notice::NoInput);
            return vec![];
        }
        let is_control = key.modifiers.contains(KeyModifiers::CONTROL);
        if is_control && matches!(key.code, KeyCode::Char('c' | 'C')) {
            return vec![Effect::Quit];
        }
        let is_typing = self.front() == ScreenId::Location && self.is_input_focused();
        let alias = vim_alias(key).filter(|_| !is_typing);
        if self.screen() == ScreenId::TooSmall
            || (is_control && alias.is_none())
            || key.modifiers.contains(KeyModifiers::ALT)
        {
            return vec![];
        }
        let previous = self.notice.take();
        if key.code == KeyCode::Char('q') && !is_typing {
            // 閉じると失われるものがあれば、1 回目は知らせるだけにする。
            let is_unfinished = self.records.is_unfinished(self.env.systemd);
            if is_unfinished && previous != Some(Notice::QuitPending) {
                self.notice = Some(Notice::QuitPending);
                return vec![];
            }
            return vec![Effect::Quit];
        }
        // Windows のファイル名に ? は使えないので、入力欄でも取得手順を開く。
        if key.code == KeyCode::Char('?') {
            if self.front() == ScreenId::Guide {
                self.layers.pop();
            } else {
                self.layers.push(Modal::Guide.into());
            }
            return vec![];
        }

        let is_last_drive =
            self.front() == ScreenId::Location && self.location().focus + 1 == self.drives().len();
        if alias == Some(KeyCode::Down) && is_last_drive {
            // 入力欄に入ると、続けて押した文字がパスに混ざる。
            self.notice = Some(Notice::ArrowToInput);
            return vec![];
        }
        let code = alias.unwrap_or(key.code);
        match self.front() {
            ScreenId::Devices => return self.on_main_key(code),
            ScreenId::Source => self.on_source_key(code),
            ScreenId::Location => return self.on_location_key(code),
            ScreenId::Loading => {
                if code == KeyCode::Esc {
                    self.layers.pop();
                    self.abandoned_loads += 1;
                }
            }
            _ => return self.on_page_key(code),
        }
        vec![]
    }

    /// スクロールのキーなら、新しい位置。
    fn scrolled(&self, code: KeyCode, scroll: usize, max: usize) -> Option<usize> {
        let scroll = scroll.min(max);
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

    fn on_main_key(&mut self, code: KeyCode) -> Vec<Effect> {
        let rows = self.rows();
        let position = rows.iter().position(|&id| Some(id) == self.cursor);
        let position = position.unwrap_or(0);
        let last = rows.len().saturating_sub(1);
        let moved = match code {
            KeyCode::Up => position.saturating_sub(1),
            KeyCode::Down => (position + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::PageUp | KeyCode::PageDown => {
                let max = ui::max_detail_scroll(self);
                let scrolled = self.scrolled(code, self.detail_scroll, max);
                self.detail_scroll = scrolled.unwrap_or(self.detail_scroll);
                return vec![];
            }
            KeyCode::Char('o') => {
                self.open(Modal::Source);
                return vec![];
            }
            KeyCode::Enter => return self.open_device(),
            _ => return vec![],
        };
        if moved != position {
            self.cursor = rows.get(moved).copied();
            self.detail_scroll = 0;
        }
        vec![]
    }

    /// フォーカスのあるデバイスの、結果か確認を開く。
    fn open_device(&mut self) -> Vec<Effect> {
        let Some(id) = self.cursor else {
            return vec![];
        };
        if self.records.get(id).is_some() {
            self.open(Modal::Result(id));
            return vec![Effect::QueryBluez];
        }
        if !self.is_writable(id) {
            self.notice = Some(Notice::CannotWrite);
            return vec![];
        }
        self.confirm(id)
    }

    fn confirm(&mut self, id: DeviceId) -> Vec<Effect> {
        self.open(Modal::Confirm(id));
        vec![Effect::QueryBluez, Effect::ReadKeyboards]
    }

    fn on_source_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up => self.method = self.method.saturating_sub(1),
            KeyCode::Down => self.method = (self.method + 1).min(Method::ALL.len() - 1),
            KeyCode::Enter => self.open(Modal::Location),
            KeyCode::Esc => {
                self.layers.pop();
            }
            _ => {}
        }
    }

    fn on_location_key(&mut self, code: KeyCode) -> Vec<Effect> {
        let method = self.method();
        let drives = self.drives().to_vec();
        let location = &mut self.locations[self.method];
        location.is_empty_error = false;
        match code {
            KeyCode::Esc => {
                self.layers.pop();
            }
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
                return self.load(method.source(path));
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
        if self.screen() == ScreenId::Location {
            let input = self.drives().len();
            let location = &mut self.locations[self.method];
            location.focus = input;
            location.insert(text);
        }
    }

    /// 本文のスクロールとボタンだけのモーダル。
    fn on_page_key(&mut self, code: KeyCode) -> Vec<Effect> {
        let buttons = self.buttons();
        let max = ui::max_scroll(self);
        let Some(&Layer { focus, scroll, .. }) = self.layer() else {
            return vec![];
        };
        let scroll = self.scrolled(code, scroll, max);
        let focus = match code {
            KeyCode::Left => focus.saturating_sub(1),
            KeyCode::Right => (focus + 1).min(buttons.len().saturating_sub(1)),
            KeyCode::Enter => {
                return match buttons.get(focus) {
                    Some(&button) => self.press(button),
                    None => vec![],
                };
            }
            KeyCode::Esc => return self.press(Button::Back),
            _ => focus,
        };
        if let Some(layer) = self.layers.last_mut() {
            layer.focus = focus;
            layer.scroll = scroll.unwrap_or(layer.scroll);
        }
        vec![]
    }

    fn press(&mut self, button: Button) -> Vec<Effect> {
        let target = self.target();
        match (button, target) {
            (Button::Back, _) => {
                let closed = self.layers.pop();
                if closed.is_some_and(|l| matches!(l.modal, Modal::Result(_))) {
                    return vec![Effect::QueryBluez];
                }
            }
            (Button::Continue, _) => {
                if let Some(Modal::Stale(data)) = self.layers.pop().map(|l| l.modal) {
                    return self.show_data(data);
                }
            }
            (Button::WriteAndRestart | Button::WriteOnly, Some(id)) => {
                return match self.write_request(id, button == Button::WriteAndRestart) {
                    Some(request) => self.run_helper(id, request),
                    None => vec![],
                };
            }
            (Button::RestartNow, Some(id)) => {
                let request = Request::Restart {
                    version: protocol::VERSION,
                };
                return self.run_helper(id, request);
            }
            (Button::ConnectAgain, Some(id)) => {
                // 残りの順番待ちは、この試行の後に続ける。
                self.interrupt();
                return self.start_connecting(id);
            }
            (Button::StopConnecting, _) => return self.stop_connecting(),
            (Button::ChooseElevator, _) => {
                self.elevator = (self.elevator + 1) % self.env.elevators.len().max(1);
                if let Some(layer) = self.layers.last_mut() {
                    layer.focus = 0;
                }
            }
            (Button::Retry, _) if self.front() == ScreenId::Error => {
                if let Some(Modal::Error(error)) = self.layers.pop().map(|l| l.modal) {
                    return match error.retry {
                        RetryAction::Load(source) => self.load(source),
                        RetryAction::Run(id, request) => self.run_helper(id, request),
                    };
                }
            }
            (Button::Retry | Button::WriteAgain, Some(id)) => return self.confirm(id),
            _ => {}
        }
        vec![]
    }

    // ---- 読み込み ----

    fn load(&mut self, source: Source) -> Vec<Effect> {
        self.open(Modal::Loading(source.clone()));
        vec![Effect::Load(source)]
    }

    fn on_loaded(&mut self, result: Result<Loaded, LoadError>) -> Vec<Effect> {
        if self.abandoned_loads > 0 {
            self.abandoned_loads -= 1;
            return vec![];
        }
        let Some(Modal::Loading(source)) = self.base() else {
            return vec![];
        };
        let source = source.clone();
        let loaded = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                self.fail(Failure::Load(error), RetryAction::Load(source));
                return vec![];
            }
        };
        let data = Data {
            source,
            adapters: loaded.adapters,
            stale: loaded.stale,
        };
        if data.stale.is_empty() {
            return self.show_data(data);
        }
        self.rearrange(|layers| {
            layers.pop();
            layers.push(Modal::Stale(data).into());
        });
        self.notice = None;
        vec![]
    }

    /// 一覧を入れ替え、モーダルをすべて閉じる。
    fn show_data(&mut self, data: Data) -> Vec<Effect> {
        let is_same = self.data.as_ref().is_some_and(|d| d.source == data.source);
        self.data = Some(data);
        let rows = self.rows();
        if !is_same || !self.cursor.is_some_and(|id| rows.contains(&id)) {
            self.cursor = rows.first().copied();
        }
        self.detail_scroll = 0;
        self.rearrange(Vec::clear);
        self.notice = None;
        vec![Effect::QueryBluez]
    }

    fn on_bluez(&mut self, state: Option<BluezState>) {
        for device in state.iter().flat_map(|s| &s.devices) {
            if let Some(name) = &device.name {
                let id = (device.adapter, device.address);
                self.linux_names.insert(id, name.clone());
            }
        }
        self.bluez = state;
        self.note_connected();
    }

    // ---- 書き込み ----

    fn write_request(&self, id: DeviceId, restart: bool) -> Option<Request> {
        let device = self.device(id)?;
        // 登録があるか分からないときも、確認で置き換えを承認してもらっている。
        let replace = self.status(id) != LinuxStatus::NotPaired;
        let name = device.name.clone();
        let device = DeviceRequest::new(id.0, id.1, name, replace, &device.keys);
        Some(Request::Write {
            version: protocol::VERSION,
            restart,
            devices: vec![device],
        })
    }

    fn run_helper(&mut self, id: DeviceId, request: Request) -> Vec<Effect> {
        if self.run.is_some() {
            return vec![];
        }
        let Some(elevator) = self.elevator() else {
            self.fail(Failure::NoElevator, RetryAction::Run(id, request));
            return vec![];
        };
        self.run = Some(Run {
            device: id,
            request: request.clone(),
            is_authenticated: false,
            stage: None,
            source: self.data.as_ref().map(|d| d.source.clone()),
            has_begun: false,
            has_written: false,
            has_result: false,
        });
        self.open(Modal::Writing(id));
        // BlueZ への操作が重ならないよう、接続をやめてから起動する。
        let mut effects = self.stop_connecting();
        effects.push(Effect::RunHelper { elevator, request });
        effects
    }

    /// 何も書き込まずに終わった。
    fn fail_run(&mut self, failure: Failure) {
        if let Some(run) = self.run.take() {
            self.fail(failure, RetryAction::Run(run.device, run.request));
        }
    }

    /// 応答を受けて失敗にする。終了通知は後から届く。
    fn refuse_run(&mut self, failure: Failure) {
        self.unfinished_exits += 1;
        self.fail_run(failure);
    }

    /// 動作中の補助コマンドの対象の記録。最初の応答で、前の実行についての内容を消す。
    fn run_record(&mut self) -> Option<&mut Record> {
        let run = self.run.as_ref()?;
        let id = run.device;
        let (is_first, is_restart_only) = (!run.has_begun, run.is_restart_only());
        let name = self.name(id).map(str::to_owned);
        // 結果が届くまで一覧は変わらないので、種別は必ず分かる。
        let kind = self.kind(id).unwrap_or(DeviceKind::Classic);
        let source = run.source.clone();
        self.run.as_mut()?.has_begun = true;
        let record = self
            .records
            .entry(id, || Record::new(name.clone(), kind, source.clone()));
        if is_first {
            record.service = None;
            record.has_died = false;
            record.was_restart_only = is_restart_only;
            record.was_restarted_later = false;
            // 戻っていないものは、結果が届くまで残す。
            let is_back = |r: &ReconnectResult| *r == ReconnectResult::Connected;
            record.reconnect.retain(|(_, result)| !is_back(result));
            if !is_restart_only {
                record.name = name;
                record.kind = kind;
                record.source = source;
            }
        }
        Some(record)
    }

    /// 書き込みの結果を記録する。
    fn on_written(
        &mut self,
        result: DeviceResult,
        backup: Option<&str>,
        services: Option<ServicesResult>,
    ) {
        let Some(id) = self.run.as_ref().map(|r| r.device) else {
            return;
        };
        let Some(record) = self.run_record() else {
            return;
        };
        record.result = Some(result);
        if result == DeviceResult::Created && record.undos.is_empty() {
            record.was_created_here = true;
        }
        // <日時>/<アダプター>/<デバイス>/info
        if let Some(directory) = backup.and_then(|p| p.rsplitn(4, '/').nth(3)) {
            record.undo_mut(directory);
        }
        let is_written = record.is_written();
        if is_written {
            self.records.succeed(id, Success { result, services });
        }
        // 既に登録があると分かったら、次の確認では置き換えにする。
        if is_written || result == DeviceResult::AlreadyExists {
            self.known_paired.insert(id);
        }
        if let Some(run) = &mut self.run {
            run.has_written = true;
        }
    }

    fn on_helper(&mut self, event: HelperEvent) -> Vec<Effect> {
        let Some(run) = &mut self.run else {
            return vec![];
        };
        let id = run.device;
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
                if (adapter, address) == id {
                    self.on_written(result, backup.as_deref(), services);
                }
            }
            HelperEvent::Service {
                result,
                retry_scheduled,
            } => {
                run.has_result = true;
                self.on_service(id, result, retry_scheduled.unwrap_or(false));
            }
            HelperEvent::Restore { script } => {
                if let Some((directory, _)) = script.rsplit_once('/')
                    && let Some(record) = self.run_record()
                {
                    record.undo_mut(directory).script = script.clone();
                }
            }
            HelperEvent::Power { result } => {
                if let Some(record) = self.run_record() {
                    record.power = Some(result);
                }
            }
            HelperEvent::Reconnect { address, result } => {
                if let Some(record) = self.run_record() {
                    let reconnect = &mut record.reconnect;
                    match reconnect.iter_mut().find(|(a, _)| *a == address) {
                        Some(entry) => entry.1 = result,
                        None => reconnect.push((address, result)),
                    }
                }
                if result == ReconnectResult::Connected {
                    self.on_reconnected(address);
                }
            }
            HelperEvent::Done => {
                self.unfinished_exits += 1;
                return self.finish_run();
            }
        }
        vec![]
    }

    fn on_service(&mut self, id: DeviceId, result: ServiceResult, retry_scheduled: bool) {
        if let Some(record) = self.run_record() {
            record.service = Some((result, retry_scheduled));
        }
        self.records.clear_power();
        match result {
            // 停止に失敗しても、その後の再起動は成功している。
            ServiceResult::Restarted | ServiceResult::StopFailed => {
                self.records.on_restarted(id, self.env.systemd);
            }
            ServiceResult::StartFailed => {
                self.records.service_down = Some(ServiceDown::StartFailed { retry_scheduled });
            }
            ServiceResult::Skipped => {}
        }
        if result == ServiceResult::Restarted {
            self.queue = self.records.queue(Some(id));
        }
        self.show_result(id);
    }

    /// 補助コマンドが、使用中だったデバイスをつなぎ直した。
    fn on_reconnected(&mut self, address: BdAddr) {
        self.records.on_returned(address);
        let targets: Vec<DeviceId> = self
            .records
            .iter()
            .filter(|(id, r)| id.1 == address && r.is_target())
            .map(|(id, _)| id)
            .collect();
        for id in targets {
            self.connected(id, ConnectState::Connected);
        }
    }

    /// 補助コマンドの処理を終える。再起動に成功していれば、最初の接続を始める。
    fn finish_run(&mut self) -> Vec<Effect> {
        // 結果が届かなかったら、書けなかったものとして扱う。
        if self
            .run
            .as_ref()
            .is_some_and(|r| !r.is_restart_only() && !r.has_written)
        {
            self.on_written(DeviceResult::Failed, None, None);
        }
        if let Some(record) = self.run_record() {
            for (_, result) in &mut record.reconnect {
                if *result == ReconnectResult::Trying {
                    *result = ReconnectResult::Failed;
                }
            }
        }
        let Some(run) = self.run.take() else {
            return vec![];
        };
        if !run.has_result {
            self.show_result(run.device);
        }
        if self.records.can_connect_after(run.device) {
            return self.connect_next();
        }
        vec![]
    }

    /// 結果を返す前に、補助コマンドが突然終わった。どこまで進んだかは分からない。
    fn end_suddenly(&mut self) {
        let Some(record) = self.run_record() else {
            return;
        };
        record.has_died = true;
        let Some(run) = self.run.take() else {
            return;
        };
        let has_progressed = run.stage.is_some();
        if let Some(record) = self.records.get_mut(run.device) {
            if !run.is_restart_only() && !run.has_written {
                record.result = None;
                if has_progressed {
                    record.forget_connection();
                }
            }
            record.needs_restart |= has_progressed;
        }
        let restarts = !matches!(run.request, Request::Write { restart: false, .. });
        if has_progressed && restarts {
            self.records.service_down = Some(ServiceDown::Unknown);
        }
        self.show_result(run.device);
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
        }
        if !ready_seen {
            // 鍵は ready の後に渡すので、何も書かれていない。
            let can_cancel = matches!(self.elevator(), Some(Elevator::Pkexec | Elevator::Sandbox));
            self.fail_run(match code {
                None => Failure::HelperMissing,
                Some(126) if can_cancel => Failure::AuthCancelled,
                Some(_) => Failure::AuthFailed,
            });
        } else if run.has_result {
            // 結果は既に見せているので、消さずに知らせる。
            if let Some(record) = self.run_record() {
                record.has_died = true;
            }
            return self.finish_run();
        } else {
            self.end_suddenly();
        }
        vec![]
    }
}
