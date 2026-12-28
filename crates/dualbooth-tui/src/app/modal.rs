//! メイン画面の上に重ねるモーダル。

use std::path::Path;

use dualbooth_core::protocol::{PrepareCode, Request};
use dualbooth_core::{LoadError, Source};
use ratatui::crossterm::event::KeyCode;

use super::{Data, DeviceId, ScreenId};
use crate::text::TextId;

pub(crate) enum Modal {
    Source,
    Location,
    Loading(Source),
    /// 続けると決めるまで、一覧は前の内容のまま変えない。
    Stale(Data),
    Confirm(DeviceId),
    /// 認証待ちから、補助コマンドが結果を返すまで。
    Writing(DeviceId),
    /// その後。電源と接続の復帰、最初の接続、結果。
    Result(DeviceId),
    Error(ErrorState),
    Guide,
}

impl Modal {
    pub fn screen(&self) -> ScreenId {
        match self {
            Self::Source => ScreenId::Source,
            Self::Location => ScreenId::Location,
            Self::Loading(_) => ScreenId::Loading,
            Self::Stale(_) => ScreenId::Stale,
            Self::Confirm(_) => ScreenId::Confirm,
            Self::Writing(_) => ScreenId::Writing,
            Self::Result(_) => ScreenId::Result,
            Self::Error(_) => ScreenId::Error,
            Self::Guide => ScreenId::Guide,
        }
    }

    pub fn device(&self) -> Option<DeviceId> {
        match self {
            Self::Confirm(id) | Self::Writing(id) | Self::Result(id) => Some(*id),
            _ => None,
        }
    }
}

/// 重ねた 1 枚。上に別のものを開いても、フォーカスとスクロール位置が残る。
pub(crate) struct Layer {
    pub modal: Modal,
    /// ボタンのフォーカス。
    pub focus: usize,
    pub scroll: usize,
}

impl From<Modal> for Layer {
    fn from(modal: Modal) -> Self {
        Self {
            modal,
            focus: 0,
            scroll: 0,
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
    WriteAgain,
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
            Self::WriteAgain => TextId::WriteAgain,
            Self::ChooseElevator => TextId::ChooseElevator,
            Self::ConnectAgain => TextId::ConnectAgain,
            Self::StopConnecting => TextId::StopConnecting,
        }
    }
}

/// 読み込みの失敗と、何も書き込んでいない失敗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    Load(LoadError),
    AuthCancelled,
    AuthFailed,
    NoElevator,
    HelperMissing,
    HelperVersion,
    Busy,
    Rejected,
    UnsafePath,
    Prepare(PrepareCode),
}

#[derive(Debug, Clone)]
pub(crate) struct ErrorState {
    pub failure: Failure,
    pub retry: RetryAction,
}

impl ErrorState {
    /// 読み込めなかった場所。
    pub fn load_path(&self) -> Option<&Path> {
        match &self.retry {
            RetryAction::Load(source) => Some(source.path()),
            RetryAction::Run(..) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum RetryAction {
    Load(Source),
    Run(DeviceId, Request),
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
}

impl Location {
    pub fn insert(&mut self, s: &str) {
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

    pub fn on_input_key(&mut self, code: KeyCode) {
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
