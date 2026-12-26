//! 値とラベルを組み合わせた文字列と、表示幅の計算。

use dualbooth_core::elevate::Elevator;
use dualbooth_core::{BdAddr, Device, DeviceKind, LinuxStatus, Reason, Side, Unwritable};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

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

pub fn heading_count(lang: Lang, heading: TextId, count: usize) -> String {
    match lang {
        Lang::Ja => format!("{}（{}）", text(lang, heading), device_count(lang, count)),
        Lang::En => format!("{} ({})", text(lang, heading), device_count(lang, count)),
    }
}

/// `選択中: 1 台（全 3 台）`
pub fn selection(lang: Lang, selected: usize, total: usize) -> String {
    let (selected, total) = match lang {
        Lang::Ja => (device_count(lang, selected), device_count(lang, total)),
        Lang::En => (selected.to_string(), device_count(lang, total)),
    };
    let count = fill(lang, TextId::SelectionOf, &[&selected, &total]);
    label_value(lang, TextId::Selected, &count)
}

/// `書き込むデバイス（3 台）: 新規 1 台、置き換え 2 台`。0 台のものは出さない。
pub fn plan_summary(lang: Lang, statuses: &[LinuxStatus]) -> String {
    let count = |status| statuses.iter().filter(|&&s| s == status).count();
    let parts: Vec<String> = [
        (LinuxStatus::NotPaired, TextId::CountCreate),
        (LinuxStatus::Paired, TextId::CountReplace),
        (LinuxStatus::Unknown, TextId::CountReplaceIfExists),
    ]
    .into_iter()
    .map(|(status, label)| (count(status), label))
    .filter(|&(count, _)| count > 0)
    .map(|(count, label)| match lang {
        Lang::Ja => format!("{} {}", text(lang, label), device_count(lang, count)),
        Lang::En => format!("{count} {}", text(lang, label)),
    })
    .collect();
    let heading = heading_count(lang, TextId::HeadingDevices, statuses.len());
    format!("{heading}: {}", join(lang, &parts))
}

fn join(lang: Lang, parts: &[String]) -> String {
    parts.join(match lang {
        Lang::Ja => "、",
        Lang::En => ", ",
    })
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

/// デバイスの名前。どの名前を使うかは `App::name` などで決める。
pub fn device_name(lang: Lang, name: Option<&str>) -> String {
    match name {
        Some(name) => display_name(name),
        None => text(lang, TextId::NoName).to_owned(),
    }
}

/// `Example Mouse  0A:1B:2C:00:00:02`。同じ名前のデバイスを区別できるようにする。
pub fn named_device(lang: Lang, name: Option<&str>, address: BdAddr) -> String {
    format!("{}  {address}", device_name(lang, name))
}

/// 1 行に収めるための、名前の表示幅の上限。全体は、画面の下の一覧に出す。
pub const NAME_LIMIT: usize = 40;

/// 1 行に収める行で使う名前。長ければ `..` で終わるように切る。
pub fn short_name(lang: Lang, name: Option<&str>) -> String {
    truncate(&device_name(lang, name), NAME_LIMIT)
}

/// `置き換え: A、B、ほか 3 台`。`columns` 桁に収まる分だけを並べる。
///
/// 1 台目は必ず出す。`label` がなければ、名前だけを並べる。
pub fn names_line(lang: Lang, label: Option<TextId>, names: &[String], columns: usize) -> String {
    let build = |count: usize| {
        let mut parts = names[..count].to_vec();
        if count < names.len() {
            let others = (names.len() - count).to_string();
            parts.push(fill(lang, TextId::OtherDevices, &[&others]));
        }
        let list = join(lang, &parts);
        label.map_or_else(|| list.clone(), |label| label_value(lang, label, &list))
    };
    (1..=names.len())
        .rev()
        .map(build)
        .find(|line| width(line) <= columns)
        .unwrap_or_else(|| build(names.len().min(1)))
}

/// `- Example Mouse: 接続しました`。1 行に収まるよう、名前を切る。
///
/// 名前だけで区別できなければ、アドレスを添える。
pub fn state_row(lang: Lang, name: Option<&str>, address: Option<BdAddr>, state: TextId) -> String {
    const NAME_WITH_ADDRESS: usize = 21;
    let name = device_name(lang, name);
    let name = match address {
        Some(address) => format!("{}  {address}", truncate(&name, NAME_WITH_ADDRESS)),
        None => truncate(&name, NAME_LIMIT),
    };
    format!("- {name}: {}", text(lang, state))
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

/// `対象: Example Mouse、Example Keyboard`
pub fn targets(lang: Lang, names: &[String]) -> String {
    label_value(lang, TextId::UndoTargets, &join(lang, names))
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
fn truncate(s: &str, columns: usize) -> String {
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
        assert_eq!(selection(Lang::Ja, 1, 3), "選択中: 1 台（全 3 台）");
        assert_eq!(selection(Lang::En, 1, 3), "Selected: 1 of 3 devices");
        assert_eq!(device_count(Lang::En, 1), "1 device");
        let plan = [
            LinuxStatus::NotPaired,
            LinuxStatus::Paired,
            LinuxStatus::Paired,
        ];
        assert_eq!(
            plan_summary(Lang::Ja, &plan),
            "書き込むデバイス（3 台）: 新規 1 台、置き換え 2 台"
        );
        assert_eq!(
            plan_summary(Lang::En, &plan),
            "Devices to write (3 devices): 1 new, 2 replacing"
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
