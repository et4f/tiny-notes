//! 便签数据：时间戳、条目、文本编码与文件读取。除取当前时间外不依赖界面。

#[cfg(test)]
use std::{fs, path::Path};

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

impl Stamp {
    pub fn now() -> Self {
        unsafe {
            let mut st = SYSTEMTIME::default();
            GetLocalTime(&mut st);
            Self::from_system_time(&st)
        }
    }

    fn from_system_time(st: &SYSTEMTIME) -> Self {
        Self {
            year: st.wYear,
            month: st.wMonth,
            day: st.wDay,
            hour: st.wHour,
            minute: st.wMinute,
            second: st.wSecond,
        }
    }

    pub fn storage(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// 解析 `YYYY-MM-DD HH:MM[:SS]`；秒可以省略。
    pub fn parse(text: &str) -> Option<Self> {
        let (date, time) = text.trim().split_once(' ')?;
        let mut d = date.split('-');
        let year = d.next()?.parse().ok()?;
        let month = d.next()?.parse().ok()?;
        let day = d.next()?.parse().ok()?;
        if d.next().is_some() {
            return None;
        }
        let mut t = time.split(':');
        let hour = t.next()?.parse().ok()?;
        let minute = t.next()?.parse().ok()?;
        let second = match t.next() {
            Some(s) => s.parse().ok()?,
            None => 0,
        };
        if t.next().is_some() {
            return None;
        }
        Some(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        })
    }
}

#[derive(Clone)]
pub struct Task {
    pub text: String,
    pub done: bool,
    pub created: Stamp,
    pub done_at: Option<Stamp>,
}

/// 未完成保持原有顺序排在前面；已完成沉底，并按完成时间倒序（最新在前）。
pub fn sort_tasks(tasks: &mut [Task]) {
    tasks.sort_by_key(|t| t.done);
    let first_done = tasks.iter().position(|t| t.done).unwrap_or(tasks.len());
    tasks[first_done..].sort_by_key(|t| std::cmp::Reverse(t.done_at));
}

/// 序列化为制表符分隔的行：`[x]\t填写时间\t完成时间\t正文`。
pub fn encode_tasks(tasks: &[Task]) -> String {
    let mut out = String::new();
    for t in tasks {
        out.push_str(if t.done { "[x]" } else { "[ ]" });
        out.push('\t');
        out.push_str(&t.created.storage());
        out.push('\t');
        if let Some(d) = t.done_at {
            out.push_str(&d.storage());
        }
        out.push('\t');
        out.push_str(&escape_text(&t.text));
        out.push('\n');
    }
    out
}

/// 把 `text` 按显式换行和宽度限制折成多行，供逐行绘制和划删除线。
///
/// `fit` 给出一段 UTF-16 文本在 `max_width` 像素内能放下多少个单元（见 `gfx::fit_chars`）。
/// 规则：
/// - 一段放不下时，优先断在放得下的最后一个空格处；没有空格就按字符硬断。
/// - 行尾的空白去掉；因断行产生的空行不保留，显式换行产生的空行保留。
/// - 单个字符比一行还宽时也至少放一个字符；不会把一个字符（如表情）从中间切开。
pub fn wrap_text(text: &str, max_width: i32, fit: impl Fn(&[u16], i32) -> usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let units: Vec<u16> = paragraph.encode_utf16().collect();
        let mut start = 0;
        while start < units.len() {
            let rest = &units[start..];
            let measured = fit(rest, max_width);
            if measured >= rest.len() {
                push_line(&mut lines, rest, true);
                break;
            }
            // 至少放一个单元；末尾若是一个字符的前半段，就退回去不在字符中间断开。
            let mut cut = measured.max(1);
            if cut < rest.len() && (0xd800..=0xdbff).contains(&rest[cut - 1]) {
                cut = if cut == 1 { 2 } else { cut - 1 };
            }
            // 中文行首避开闭合标点，行尾避开起始标点；退让时按完整字符移动。
            while cut > 1 && cut < rest.len() {
                let at = |i: usize| {
                    char::from_u32(rest[i] as u32).unwrap_or(char::REPLACEMENT_CHARACTER)
                };
                if !"，。！？；：、）》】」』”’…".contains(at(cut))
                    && !"（《【「『“‘".contains(at(cut - 1))
                {
                    break;
                }
                let step = if (0xdc00..=0xdfff).contains(&rest[cut - 1]) {
                    2
                } else {
                    1
                };
                if cut <= step {
                    break;
                }
                cut -= step;
            }
            match rest[..cut].iter().rposition(|&u| u == b' ' as u16) {
                // 行首的空格直接丢弃，从下一个字符重新开始这一行。
                Some(0) => start += 1,
                Some(pos) => {
                    push_line(&mut lines, &rest[..pos], false);
                    start += pos + 1;
                }
                None => {
                    push_line(&mut lines, &rest[..cut], false);
                    start += cut;
                }
            }
        }
        if units.is_empty() {
            lines.push(String::new());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 把一段 UTF-16 文本作为一行加入；`required` 为假时跳过去掉尾部空白后为空的行。
fn push_line(lines: &mut Vec<String>, units: &[u16], required: bool) {
    let text = String::from_utf16_lossy(units);
    let text = text.trim_end();
    if required || !text.is_empty() {
        lines.push(text.to_string());
    }
}

pub fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn unescape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => {}
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// 读取便签文件。兼容旧版单行格式：`[x] 事项` / `[ ] 事项`（填写时间记为加载当天）。
#[cfg(test)]
pub fn load_tasks(path: &Path) -> Vec<Task> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    decode_tasks(&bytes)
}

pub fn decode_tasks(bytes: &[u8]) -> Vec<Task> {
    let text = String::from_utf8_lossy(bytes);
    let text = text
        .as_ref()
        .strip_prefix('\u{feff}')
        .unwrap_or(text.as_ref());
    let now = Stamp::now();
    let mut out = Vec::new();

    for line in text.lines() {
        // 旧版单行格式：没有时间列，正文跟在状态后面。
        let legacy = if let Some(r) = line.strip_prefix("[x] ") {
            Some((true, r))
        } else {
            line.strip_prefix("[ ] ").map(|r| (false, r))
        };
        if let Some((done, body)) = legacy {
            let body = body.trim();
            if !body.is_empty() {
                out.push(Task {
                    text: body.to_string(),
                    done,
                    created: now,
                    done_at: None,
                });
            }
            continue;
        }

        let rest = if let Some(r) = line.strip_prefix("[x]\t") {
            r
        } else if let Some(r) = line.strip_prefix("[ ]\t") {
            r
        } else {
            continue;
        };
        let mut parts = rest.splitn(3, '\t');
        let (Some(created_text), Some(done_text), Some(body)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let body = unescape_text(body);
        if body.trim().is_empty() {
            continue;
        }
        let done = line.starts_with("[x]\t");
        out.push(Task {
            text: body,
            done,
            created: Stamp::parse(created_text).unwrap_or(now),
            done_at: if done { Stamp::parse(done_text) } else { None },
        });
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn chinese_punctuation_stays_with_its_neighbor() {
        let lines = super::wrap_text("读《设计》", 4, |_, _| 4);
        assert_eq!(lines, ["读《设", "计》"]);
        assert_eq!(
            super::wrap_text("读完《书》", 3, |_, _| 3),
            ["读完", "《书》"]
        );
        assert_eq!(super::wrap_text("骑🚲。", 3, |_, _| 3), ["骑", "🚲。"]);
    }

    #[test]
    fn narrow_wrap_preserves_surrogate_pair() {
        for fit in [0, 1] {
            assert_eq!(super::wrap_text("🚲甲", 1, |_, _| fit), ["🚲", "甲"]);
        }
    }

    use super::*;

    /// 测试用的临时文件，放在 `target\test-data` 下（系统临时目录不一定可写）。
    fn temp_file(name: &str, text: &str) -> std::path::PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}.txt"));
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn stamp_round_trip() {
        let stamp = Stamp::parse("2026-12-11 09:05:07").unwrap();
        assert_eq!(stamp.storage(), "2026-12-11 09:05:07");
        assert_eq!(
            Stamp::parse("2026-12-11 09:05"),
            Some(Stamp { second: 0, ..stamp })
        );
    }

    #[test]
    fn stamp_rejects_malformed_text() {
        assert!(Stamp::parse("").is_none());
        assert!(Stamp::parse("2026-12-11").is_none());
        assert!(Stamp::parse("2026-12-11 9").is_none());
        assert!(Stamp::parse("2026-12-11 09:05:07x").is_none());
        assert!(Stamp::parse("昨天 09:05").is_none());
    }

    #[test]
    fn escape_round_trip() {
        for text in [
            "普通文本",
            "第一行\n第二行\t缩进",
            "反斜杠 \\ 结尾\\",
            "字面的 \\n 两个字符",
            "",
        ] {
            assert_eq!(unescape_text(&escape_text(text)), text);
        }
    }

    #[test]
    fn escape_drops_carriage_returns() {
        assert_eq!(escape_text("a\r\nb"), "a\\nb");
        assert_eq!(unescape_text("a\\rb"), "ab");
    }

    #[test]
    fn encode_load_round_trip() {
        let created = Stamp::parse("2026-12-01 10:20:30").unwrap();
        let done_at = Stamp::parse("2026-12-02 11:00:00").unwrap();
        let tasks = vec![
            Task {
                text: "多行\\含反斜杠\n第二行".to_string(),
                done: true,
                created,
                done_at: Some(done_at),
            },
            Task {
                text: "未完成".to_string(),
                done: false,
                created,
                done_at: None,
            },
        ];
        let path = temp_file("round-trip", &encode_tasks(&tasks));
        let loaded = load_tasks(&path);
        let _ = fs::remove_file(&path);

        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].text, tasks[0].text);
        assert!(loaded[0].done);
        assert_eq!(loaded[0].created, created);
        assert_eq!(loaded[0].done_at, Some(done_at));
        assert_eq!(loaded[1].text, "未完成");
        assert!(!loaded[1].done);
        assert_eq!(loaded[1].done_at, None);
    }

    #[test]
    fn load_accepts_legacy_and_short_formats() {
        let path = temp_file(
            "legacy",
            "\u{feff}[x] 旧版已完成\n[ ]   旧版待办  \n[ ]\t2026-12-01 08:30\t\t没有秒的待办\n[x]\t坏掉的一行\n随便一行\n",
        );
        let tasks = load_tasks(&path);
        let _ = fs::remove_file(&path);

        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0].text, "旧版已完成");
        assert!(tasks[0].done);
        assert_eq!(tasks[0].done_at, None);
        assert_eq!(tasks[1].text, "旧版待办");
        assert!(!tasks[1].done);
        assert_eq!(tasks[2].text, "没有秒的待办");
        assert_eq!(tasks[2].created.hour, 8);
        assert_eq!(tasks[2].created.second, 0);
    }

    #[test]
    fn load_of_missing_file_is_empty() {
        assert!(load_tasks(Path::new("Z:\\tiny-notes-does-not-exist\\notes.txt")).is_empty());
    }

    #[test]
    fn sort_keeps_open_order_and_newest_done_first() {
        let t = |text: &str, done_at: Option<&str>| Task {
            text: text.to_string(),
            done: done_at.is_some(),
            created: Stamp::now(),
            done_at: done_at.and_then(Stamp::parse),
        };
        let mut tasks = vec![
            t("甲", None),
            t("早完成", Some("2026-12-01 10:00:00")),
            t("乙", None),
            t("晚完成", Some("2026-12-03 10:00:00")),
            t("丙", None),
        ];
        sort_tasks(&mut tasks);
        let names: Vec<&str> = tasks.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(names, ["甲", "乙", "丙", "晚完成", "早完成"]);
    }

    #[test]
    fn encode_uses_tab_separated_columns() {
        let task = Task {
            text: "a\nb".to_string(),
            done: false,
            created: Stamp::parse("2026-12-01 10:20:30").unwrap(),
            done_at: None,
        };
        assert_eq!(encode_tasks(&[task]), "[ ]\t2026-12-01 10:20:30\t\ta\\nb\n");
    }

    /// 模拟测量：ASCII 每个单元 10 像素，其余每个单元 20 像素。
    fn fake_fit(units: &[u16], max: i32) -> usize {
        let mut width = 0;
        for (i, &u) in units.iter().enumerate() {
            width += if u < 0x80 { 10 } else { 20 };
            if width > max {
                return i;
            }
        }
        units.len()
    }

    fn wrap(text: &str, max: i32) -> Vec<String> {
        wrap_text(text, max, fake_fit)
    }

    #[test]
    fn wrap_breaks_long_text_without_spaces() {
        assert_eq!(wrap("一二三四五", 50), ["一二", "三四", "五"]);
    }

    #[test]
    fn wrap_prefers_breaking_at_spaces() {
        assert_eq!(
            wrap("hello world foo bar", 80),
            ["hello", "world", "foo bar"]
        );
    }

    #[test]
    fn wrap_keeps_explicit_line_breaks_and_blank_lines() {
        assert_eq!(wrap("a\n\nb", 1000), ["a", "", "b"]);
        assert_eq!(wrap("", 1000), [""]);
    }

    #[test]
    fn wrap_trims_trailing_spaces() {
        assert_eq!(wrap("ab   ", 1000), ["ab"]);
        assert_eq!(wrap("ab   cd", 1000), ["ab   cd"]);
    }

    #[test]
    fn wrap_never_splits_one_character_in_two() {
        // 每个表情占两个 UTF-16 单元、40 像素；一行 60 像素放不下两个。
        assert_eq!(wrap("😀😀😀", 60), ["😀", "😀", "😀"]);
    }

    #[test]
    fn wrap_places_at_least_one_character_per_line() {
        // 单个字符就比一行宽，也要每次前进一个字符，不能卡住。
        assert_eq!(wrap("一二", 10), ["一", "二"]);
        assert_eq!(wrap("    ", 10), [""]);
    }

    #[test]
    fn wrap_drops_leading_space_of_an_overflowing_line() {
        // 行首两个空格后放不下时，空格被丢弃，这一行从第一个 a 重新排。
        assert_eq!(wrap("  aaaaaa", 50), ["aaaaa", "a"]);
    }

    #[test]
    fn wrap_preserves_all_text() {
        // 折行只改变断点：把各行拼回去（去掉断行处的空格）应与原文一致。
        let text = "报价单 FOB 直签 KAI 电解铝仪 二三四五六七八九十 aaaaaaaaaa";
        let lines = wrap(text, 75);
        let joined: String = lines.concat();
        assert_eq!(joined, text.replace(' ', ""));
        assert!(lines.len() > 1);
    }
}
