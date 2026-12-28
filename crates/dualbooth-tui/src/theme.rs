//! 操作の種類と色の定義。部品の中で色やスタイルを直接指定しない。
//!
//! 本文は端末の既定の色を使い、強調だけに ANSI 16 色を使う。色を使わないときも
//! 区別できるよう、どの強調にも太字や反転を付ける。

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    Ansi16,
    /// `NO_COLOR` が指定されている。
    None,
}

impl ColorMode {
    pub fn from_no_color(value: Option<&std::ffi::OsStr>) -> Self {
        if value.is_some_and(|v| !v.is_empty()) {
            Self::None
        } else {
            Self::Ansi16
        }
    }
}

/// 操作の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// 主操作。1 画面に 1 つまで。
    Primary,
    Secondary,
    /// 元の設定を失う操作。
    Danger,
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub color: ColorMode,
}

impl Theme {
    fn colored(self, style: Style, color: Color) -> Style {
        match self.color {
            ColorMode::Ansi16 => style.fg(color),
            ColorMode::None => style,
        }
    }

    fn bold(self) -> Style {
        Style::new().add_modifier(Modifier::BOLD)
    }

    pub fn title(self) -> Style {
        self.colored(self.bold(), Color::Cyan)
    }

    pub fn heading(self) -> Style {
        self.bold()
    }

    /// フォーカスのある行とボタン。
    pub fn focus(self) -> Style {
        self.colored(self.bold(), Color::Cyan)
            .add_modifier(Modifier::REVERSED)
    }

    /// 進行中の表示。
    pub fn selected(self) -> Style {
        self.colored(self.bold(), Color::Cyan)
    }

    pub fn button(self, role: Role) -> Style {
        match role {
            Role::Primary => self.colored(self.bold(), Color::Cyan),
            Role::Secondary => Style::new(),
            Role::Danger => self
                .colored(self.bold(), Color::Red)
                .add_modifier(Modifier::UNDERLINED),
        }
    }

    pub fn warning(self) -> Style {
        self.colored(self.bold(), Color::Yellow)
    }

    pub fn error(self) -> Style {
        self.colored(self.bold(), Color::Red)
    }

    pub fn success(self) -> Style {
        self.colored(self.bold(), Color::Green)
    }

    /// 補足。読めなくならないよう、色は変えない。
    pub fn muted(self) -> Style {
        Style::new().add_modifier(Modifier::DIM)
    }

    /// ペインの枠。
    pub fn border(self) -> Style {
        self.muted()
    }

    /// モーダルの枠。
    pub fn modal_border(self) -> Style {
        self.colored(self.bold(), Color::Cyan)
    }

    /// モーダルの背後。反転を外し、フォーカスに見える場所を 1 か所にする。
    pub fn backdrop(self) -> Style {
        self.muted()
            .remove_modifier(Modifier::BOLD | Modifier::REVERSED)
    }

    /// そのまま入力するコマンドと場所。
    pub fn command(self) -> Style {
        self.bold()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn an_empty_no_color_is_ignored() {
        let mode = |v: Option<&str>| ColorMode::from_no_color(v.map(OsStr::new));
        assert_eq!(mode(None), ColorMode::Ansi16);
        assert_eq!(mode(Some("")), ColorMode::Ansi16);
        assert_eq!(mode(Some("1")), ColorMode::None);
    }

    #[test]
    fn no_style_has_a_color_without_color() {
        let theme = Theme {
            color: ColorMode::None,
        };
        for style in [
            theme.title(),
            theme.focus(),
            theme.selected(),
            theme.button(Role::Primary),
            theme.button(Role::Danger),
            theme.warning(),
            theme.error(),
            theme.success(),
            theme.muted(),
            theme.border(),
            theme.modal_border(),
            theme.backdrop(),
        ] {
            assert_eq!((style.fg, style.bg), (None, None));
            assert!(!style.add_modifier.is_empty());
        }
    }
}
