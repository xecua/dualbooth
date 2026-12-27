//! 値とラベルを組み合わせた文字列と、表示幅の計算。

use dualbooth_core::elevate::Elevator;
use dualbooth_core::{BdAddr, Device, DeviceKind, LinuxStatus, Reason, Side, Source, Unwritable};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{DeviceId, RowState};
use crate::text::{Lang, TextId, text};

/// `{}` に値を順に入れる。
pub fn fill(lang: Lang, id: TextId, values: &[&str]) -> String {
    let mut parts = text(lang, id).split("{}");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for (i, part) in parts.enumerate() {
        out += values.get(i).copied().unwrap_or_default();
        out += part;
    }
    out
}

pub fn label_value(lang: Lang, label: TextId, value: &str) -> String {
    format!("{}: {value}", text(lang, label))
}

pub fn device_count(lang: Lang, count: usize) -> String {
    match (lang, count) {
        (Lang::Ja, n) => format!("{n} 台"),
        (Lang::En, 1) => "1 device".to_owned(),
        (Lang::En, n) => format!("{n} devices"),
    }
}

/// `デバイス（3 台）`
pub fn devices_heading(lang: Lang, count: usize) -> String {
    let (heading, count) = (text(lang, TextId::PaneDevices), device_count(lang, count));
    match lang {
        Lang::Ja => format!("{heading}（{count}）"),
        Lang::En => format!("{heading} ({count})"),
    }
}

/// `4 / 7`。一覧の中の位置。`index` は 0 から数える。
pub fn position(index: usize, count: usize) -> String {
    format!("{} / {count}", index + 1)
}

/// `C ドライブ: /mnt/c`
pub fn source_label(lang: Lang, source: &Source) -> String {
    let label = match source {
        Source::WindowsDrive(_) => TextId::SourceDrive,
        Source::SystemHive(_) => TextId::SourceHive,
        Source::RegFile(_) => TextId::SourceReg,
    };
    label_value(lang, label, &source.path().to_string_lossy())
}

/// 一覧の「状態」。種別の列がなければ、`is_experimental` で、未処理の BLE を区別する。
pub(crate) fn row_state(lang: Lang, state: RowState, is_experimental: bool) -> &'static str {
    let id = match state {
        RowState::Writing => TextId::RowWriting,
        RowState::Connecting => TextId::RowConnecting,
        RowState::Waiting => TextId::RowWaiting,
        RowState::Finishing => TextId::RowFinishing,
        RowState::NeedsRestart => TextId::RowNeedsRestart,
        RowState::ResultUnknown => TextId::RowUnknown,
        RowState::NotWritten => TextId::RowNotWritten,
        RowState::Unconnected => TextId::RowUnconnected,
        RowState::Done => TextId::RowDone,
        RowState::Unwritable => TextId::RowUnwritable,
        RowState::Untouched if is_experimental => TextId::RowExperimental,
        RowState::Untouched => return "",
    };
    text(lang, id)
}

pub fn kind(lang: Lang, kind: DeviceKind) -> &'static str {
    text(
        lang,
        match kind {
            DeviceKind::Classic => TextId::KindClassic,
            DeviceKind::Le => TextId::KindLe,
            DeviceKind::Dual => TextId::KindDual,
        },
    )
}

pub fn status(lang: Lang, status: LinuxStatus) -> &'static str {
    text(
        lang,
        match status {
            LinuxStatus::NotPaired => TextId::StatusNotPaired,
            LinuxStatus::Paired => TextId::StatusPaired,
            LinuxStatus::Unknown => TextId::StatusUnknown,
        },
    )
}

/// デバイスの名前。どの名前を使うかは `App::name` で決める。
pub fn device_name(lang: Lang, name: Option<&str>) -> String {
    match name {
        Some(name) => display_name(name),
        None => text(lang, TextId::NoName).to_owned(),
    }
}

/// 文の中と見出しで使う、名前の表示幅の上限。全体は、詳細や補足に出す。
pub const NAME_LIMIT: usize = 40;

/// 見出しで使う名前。長ければ `..` で終わるように切る。
pub fn short_name(lang: Lang, name: Option<&str>) -> String {
    truncate(&device_name(lang, name), NAME_LIMIT)
}

/// `Example Mouse`。名前がなければアドレス。`columns` 桁に収める。
///
/// `others` に同じ名前があれば、見分けられるものを添える。アドレスの末尾 `(00:05)`、
/// アダプターだけが違えばその末尾 `(@00:01)`。末尾も同じなら、名前の代わりにアドレスを出す。
pub fn device_label(
    name: Option<&str>,
    id: DeviceId,
    others: &[(Option<&str>, DeviceId)],
    columns: usize,
) -> String {
    let tail = |address: BdAddr| {
        let [.., a, b] = address.octets();
        format!("{a:02X}:{b:02X}")
    };
    let base =
        |name: Option<&str>, id: DeviceId| name.map_or_else(|| id.1.to_string(), display_name);
    // 切った後に同じになる名前も、同じ名前とみなす。
    let shown = |name, id| truncate(&base(name, id), columns);
    let own = shown(name, id);
    let same = others.iter().filter(|&&(n, other)| shown(n, other) == own);
    let same: Vec<DeviceId> = same.map(|&(_, other)| other).collect();

    let mut base = base(name, id);
    let mut marks = String::new();
    let mut different = same.iter().filter(|other| other.1 != id.1).peekable();
    if different.peek().is_some() {
        if different.any(|other| tail(other.1) == tail(id.1)) {
            base = id.1.to_string();
        } else {
            marks += &tail(id.1);
        }
    }
    if same.iter().any(|other| other.1 == id.1) {
        marks += "@";
        marks += &tail(id.0);
    }
    if marks.is_empty() {
        return truncate(&base, columns);
    }
    let marks = format!(" ({marks})");
    truncate(&base, columns.saturating_sub(width(&marks))) + &marks
}

/// `- Example Mouse  0A:1B:2C:00:00:02: 接続しました`。1 行に収まるよう、名前を切る。
pub fn state_row(lang: Lang, name: Option<&str>, address: BdAddr, state: TextId) -> String {
    const NAME: usize = 21;
    let name = truncate(&device_name(lang, name), NAME);
    format!("- {name}  {address}: {}", text(lang, state))
}

/// `「A」「B」を使用中です。`。名前の分からないものは省く。
pub fn keyboards_in_use(lang: Lang, names: &[&str]) -> String {
    let quoted: Vec<String> = names
        .iter()
        .filter(|name| !name.is_empty())
        .map(|name| short_name(lang, Some(name)))
        .map(|name| match lang {
            Lang::Ja => format!("「{name}」"),
            Lang::En => format!("\"{name}\""),
        })
        .collect();
    if quoted.is_empty() {
        return text(lang, TextId::KeyboardUnnamed).to_owned();
    }
    let names = match lang {
        Lang::Ja => quoted.concat(),
        Lang::En => quoted.join(", "),
    };
    fill(lang, TextId::KeyboardNamed, &[&names])
}

/// 続けて読む文をつなぐ。
pub fn sentences<S: AsRef<str>>(lang: Lang, parts: &[S]) -> String {
    let parts: Vec<&str> = parts.iter().map(AsRef::as_ref).collect();
    parts.join(match lang {
        Lang::Ja => "",
        Lang::En => " ",
    })
}

/// 続けて読めるよう、文の終わりの記号を付ける。
pub fn sentence(lang: Lang, id: TextId) -> String {
    let (text, end) = match lang {
        Lang::Ja => (text(lang, id), "。"),
        Lang::En => (text(lang, id), "."),
    };
    text.strip_suffix(end).unwrap_or(text).to_owned() + end
}

/// 端末によって幅が変わる絵文字の合成をほどき、列がずれないようにする。
pub fn display_name(name: &str) -> String {
    name.chars()
        .filter(|&c| !matches!(c, '\u{200b}'..='\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}'))
        .collect()
}

/// `BLE 側: 必要な値がそろっていません`
pub fn problem(lang: Lang, problem: Unwritable) -> String {
    let side = match problem.side {
        Side::Classic => TextId::SideClassic,
        Side::Le => TextId::SideLe,
    };
    let reason = match problem.reason {
        Reason::BadKeyLength => TextId::ReasonKeyLength,
        Reason::MissingValue(_) => TextId::ReasonMissing,
        Reason::BadAddressType => TextId::ReasonAddressType,
        Reason::NotIdentityAddress => TextId::ReasonNotIdentity,
        Reason::BadEncSize => TextId::ReasonEncSize,
    };
    label_value(lang, side, text(lang, reason))
}

/// 書き込めない側とその理由。使える側が残っていれば、そちらだけを書き込むことも示す。
pub fn problems(lang: Lang, device: &Device) -> Vec<String> {
    let mut lines = Vec::new();
    for &p in &device.problems {
        let line = problem(lang, p);
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    if !lines.is_empty() {
        let only = match (&device.keys.link_key, &device.keys.le) {
            (Some(_), _) => TextId::OnlyClassic,
            (None, Some(_)) => TextId::OnlyLe,
            (None, None) => TextId::CannotWrite,
        };
        lines.insert(0, text(lang, only).to_owned());
    }
    lines
}

/// 利用者が自分で実行するコマンド。昇格手段を頭に付ける。
pub fn root_command(elevator: Option<Elevator>, command: &str) -> String {
    match elevator.and_then(Elevator::command_name) {
        Some(name) => format!("{name} {command}"),
        None => command.to_owned(),
    }
}

/// シェルにそのまま渡せるパス。特別な文字があるときだけ引用する。
pub fn shell_path(path: &str) -> String {
    let is_plain = path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-:".contains(&b));
    if is_plain {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

pub fn width(s: &str) -> usize {
    s.width()
}

fn char_width(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// `width` 桁に収め、足りない分を空白で埋める。
pub fn cell(s: &str, columns: usize) -> String {
    let mut out = truncate(s, columns);
    let used = width(&out);
    out.extend(std::iter::repeat_n(' ', columns.saturating_sub(used)));
    out
}

/// 長ければ `..` で終わるように切る。
pub fn truncate(s: &str, columns: usize) -> String {
    const MARK: &str = "..";
    if width(s) <= columns {
        return s.to_owned();
    }
    let limit = columns.saturating_sub(MARK.len());
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        used += char_width(c);
        if used > limit {
            break;
        }
        out.push(c);
    }
    out + MARK
}

/// 行の先頭に置けない文字。
fn cannot_start_line(c: char) -> bool {
    "、。，．・：；？！ー）］｝」』】〉》”’,.:;?!)]}".contains(c)
}

/// 行の終わりに置けない文字。
fn cannot_end_line(c: char) -> bool {
    "（［｛「『【〈《“‘([{".contains(c)
}

/// 表示幅で折り返す。英単語は途中で切らず、行頭と行末の約物を避ける。
pub fn wrap(s: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(2);
    let mut lines = Vec::new();
    let mut line = String::new();
    for unit in units(s) {
        let used = width(&line);
        if used + width(unit.trim_end()) > columns && !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
            line.clear();
        }
        // 1 行に収まらない語（長いパスなど）だけは、途中で折り返す。
        for c in unit.chars() {
            if line.is_empty() && c == ' ' && !lines.is_empty() {
                continue;
            }
            if width(&line) + char_width(c) > columns {
                lines.push(std::mem::take(&mut line).trim_end().to_owned());
                if c == ' ' {
                    continue;
                }
            }
            line.push(c);
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line.trim_end().to_owned());
    }
    lines
}

/// 折り返しの単位。後ろに続く空白も含める。
fn units(s: &str) -> Vec<&str> {
    let mut units = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    for (i, c) in s.char_indices() {
        if let Some(p) = previous {
            let can_break = if c == ' ' {
                false
            } else if p == ' ' {
                true
            } else {
                let has_wide = char_width(p) == 2 || char_width(c) == 2;
                has_wide && !cannot_start_line(c) && !cannot_end_line(p)
            };
            if can_break {
                units.push(&s[start..i]);
                start = i;
            }
        }
        previous = Some(c);
    }
    if start < s.len() {
        units.push(&s[start..]);
    }
    units
}

/// 折り返しの位置を選ばずに、桁数だけで分ける。コマンドと場所に使う。
pub fn split(s: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(2);
    let mut lines = vec![String::new()];
    let mut used = 0;
    for c in s.chars() {
        if used + char_width(c) > columns {
            lines.push(String::new());
            used = 0;
        }
        used += char_width(c);
        lines.last_mut().expect("必ず 1 行ある").push(c);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_combined_in_one_place() {
        assert_eq!(device_count(Lang::En, 1), "1 device");
        assert_eq!(devices_heading(Lang::Ja, 6), "デバイス（6 台）");
        assert_eq!(devices_heading(Lang::En, 1), "Devices (1 device)");
        assert_eq!(position(3, 7), "4 / 7");
        let source = Source::WindowsDrive("/mnt/c".into());
        assert_eq!(source_label(Lang::Ja, &source), "C ドライブ: /mnt/c");
        assert_eq!(
            sentence(Lang::Ja, TextId::ResultReplaced),
            "置き換えました。"
        );
        assert_eq!(
            sentence(Lang::En, TextId::NeedsAuth),
            text(Lang::En, TextId::NeedsAuth)
        );
        assert_eq!(
            root_command(Some(Elevator::Sudo), "systemctl restart bluetooth"),
            "sudo systemctl restart bluetooth"
        );
        assert_eq!(root_command(Some(Elevator::Sandbox), "x"), "x");
        assert_eq!(shell_path("/a/b-1.sh"), "/a/b-1.sh");
        assert_eq!(shell_path("/a b/it's"), r"'/a b/it'\''s'");
    }

    #[test]
    fn devices_with_the_same_name_are_told_apart() {
        let id = |adapter: u8, a: u8, b: u8, c: u8| -> DeviceId {
            let address = BdAddr::new([0x0a, 0x1b, 0x2c, a, b, c]);
            (BdAddr::new([0x0a, 0x1b, 0x2c, 0, 0, adapter]), address)
        };
        let own = id(1, 0, 0, 5);
        let label = |name, others: &[(Option<&str>, DeviceId)], columns| {
            let label = device_label(name, own, others, columns);
            assert!(width(&label) <= columns, "{label}");
            label
        };
        let mouse = Some("Mouse");
        assert_eq!(label(mouse, &[(Some("Pen"), id(1, 0, 0, 6))], 20), "Mouse");
        let other = (mouse, id(1, 0, 0, 6));
        assert_eq!(label(mouse, &[other], 20), "Mouse (00:05)");
        assert_eq!(label(mouse, &[other], 12), "Mo.. (00:05)");
        assert_eq!(
            label(mouse, &[(mouse, id(1, 9, 0, 5))], 20),
            "0A:1B:2C:00:00:05",
            "末尾も同じ"
        );
        let elsewhere = (mouse, id(2, 0, 0, 5));
        assert_eq!(label(mouse, &[elsewhere], 20), "Mouse (@00:01)");
        assert_eq!(label(mouse, &[elsewhere, other], 20), "Mouse (00:05@00:01)");
        // 名前がなければアドレス。
        assert_eq!(
            label(None, &[(None, id(1, 0, 0, 6))], 17),
            "0A:1B:2C:00:00:05"
        );
        assert_eq!(
            label(None, &[(None, id(2, 0, 0, 5))], 26),
            "0A:1B:2C:00:00:05 (@00:01)"
        );
        // 切ると同じになる名前。
        let [a, b] = ["とても長い名前 1", "とても長い名前 2"].map(Some);
        assert_eq!(label(a, &[(b, id(1, 0, 0, 6))], 14), "とて.. (00:05)");
        assert_eq!(label(a, &[(b, id(1, 0, 0, 6))], 20), "とても長い名前 1");
    }

    #[test]
    fn cells_have_the_requested_width() {
        for name in [
            "short",
            "とても長い名前の機器です",
            "半角とfullの混在",
            "🎧🎧🎧🎧🎧🎧",
        ] {
            for columns in 2..14 {
                assert_eq!(width(&cell(name, columns)), columns, "{name} {columns}");
            }
        }
        assert_eq!(cell("とても長い", 7), "とて.. ");
    }

    #[test]
    fn wrapping_keeps_words_and_loses_nothing() {
        assert_eq!(wrap("one two three", 8), ["one two", "three"]);
        assert_eq!(wrap("あいう。えお", 6), ["あい", "う。え", "お"]);
        assert_eq!(wrap("あい（うえ）", 6), ["あい", "（う", "え）"]);
        assert_eq!(wrap("", 10), [""]);
        assert_eq!(wrap("/a/very/long/path", 6), ["/a/ver", "y/long", "/path"]);
        let squeeze = |s: &str| s.replace(' ', "");
        for &id in TextId::ALL {
            for lang in [Lang::Ja, Lang::En] {
                let original = text(lang, id);
                for columns in [30, 76] {
                    let lines = wrap(original, columns);
                    assert!(lines.iter().all(|l| width(l) <= columns), "{id:?}");
                    assert_eq!(squeeze(&lines.concat()), squeeze(original), "{id:?}");
                }
            }
        }
    }

    #[test]
    fn splitting_keeps_every_character() {
        assert_eq!(split("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(split("a b c d", 3), ["a b", " c ", "d"]);
        assert_eq!(split("", 4), [""]);
    }

    #[test]
    fn joined_emoji_are_separated() {
        let name = display_name("👨\u{200d}👩\u{200d}👧 ❤\u{fe0f}👍🏽");
        assert_eq!(name, "👨👩👧 ❤👍");
    }
}
