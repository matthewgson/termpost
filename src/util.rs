use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn local(ts: i64) -> DateTime<Local> {
    Local.timestamp_opt(ts, 0).single().unwrap_or_else(Local::now)
}

/// Apple-Mail style list date: "3:15 PM", "Yesterday", "Tuesday", "12/1/26".
pub fn list_date(ts: i64) -> String {
    let d = local(ts);
    let now = Local::now();
    let days = (now.date_naive() - d.date_naive()).num_days();
    if days == 0 {
        d.format("%-I:%M %p").to_string()
    } else if days == 1 {
        "Yesterday".into()
    } else if (2..7).contains(&days) {
        d.format("%A").to_string()
    } else {
        d.format("%-m/%-d/%y").to_string()
    }
}

/// Reader header date: "Thursday, December 4, 2026 at 3:15 PM".
pub fn long_date(ts: i64) -> String {
    local(ts).format("%A, %B %-d, %Y at %-I:%M %p").to_string()
}

pub fn short_time(ts: i64) -> String {
    let d = local(ts);
    if d.format("%M").to_string() == "00" {
        d.format("%-I %p").to_string()
    } else {
        d.format("%-I:%M %p").to_string()
    }
}

pub fn compact_time(ts: i64) -> String {
    // "9a", "9:30a", "12p" — Apple Calendar month view style.
    let d = local(ts);
    let h = d.format("%-I").to_string();
    let m = d.format("%M").to_string();
    let ap = if d.format("%p").to_string() == "AM" { "a" } else { "p" };
    if m == "00" { format!("{h}{ap}") } else { format!("{h}:{m}{ap}") }
}

pub fn day_start_ts(d: NaiveDate) -> i64 {
    Local
        .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .map(|x| x.timestamp())
        .unwrap_or(0)
}

pub fn first_of_month(d: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(d.year(), d.month(), 1).unwrap()
}

pub fn add_months(d: NaiveDate, n: i32) -> NaiveDate {
    let total = d.year() * 12 + d.month0() as i32 + n;
    let (y, m) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
    let mut day = d.day();
    loop {
        if let Some(x) = NaiveDate::from_ymd_opt(y, m, day) {
            return x;
        }
        day -= 1;
    }
}

pub fn days_in_month(d: NaiveDate) -> u32 {
    let f = first_of_month(d);
    (add_months(f, 1) - f).num_days() as u32
}

/// Start of the week containing `d`.
pub fn week_start(d: NaiveDate, monday: bool) -> NaiveDate {
    let off = if monday { d.weekday().num_days_from_monday() } else { d.weekday().num_days_from_sunday() };
    d - chrono::Duration::days(off as i64)
}

pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Truncate to a display width, adding an ellipsis when cut.
pub fn trunc(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if width(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if w + cw + 1 > max {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

pub fn pad_right(s: &str, w: usize) -> String {
    let s = trunc(s, w);
    let n = w.saturating_sub(width(&s));
    format!("{s}{}", " ".repeat(n))
}

pub fn pad_left(s: &str, w: usize) -> String {
    let s = trunc(s, w);
    let n = w.saturating_sub(width(&s));
    format!("{}{s}", " ".repeat(n))
}

/// Word-wrap a single logical line to `max` display columns (CJK aware).
pub fn wrap(line: &str, max: usize) -> Vec<String> {
    if max < 4 || width(line) <= max {
        return vec![line.to_string()];
    }
    let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '>').collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0;
    for word in line.split_inclusive(' ') {
        let ww = width(word);
        if cur_w + ww > max && !cur.is_empty() {
            out.push(cur.trim_end().to_string());
            cur = indent.clone();
            cur_w = width(&indent);
        }
        if ww > max {
            // hard-break very long tokens (URLs etc.)
            for ch in word.chars() {
                let cw = ch.width().unwrap_or(0);
                if cur_w + cw > max {
                    out.push(std::mem::take(&mut cur));
                    cur_w = 0;
                }
                cur.push(ch);
                cur_w += cw;
            }
        } else {
            cur.push_str(word);
            cur_w += ww;
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim_end().to_string());
    }
    out
}

/// The part of `s` between display columns `c0` and `c1`.
pub fn slice_cols(s: &str, c0: usize, c1: usize) -> String {
    let mut col = 0;
    let mut out = String::new();
    for ch in s.chars() {
        let w = ch.width().unwrap_or(0);
        if col >= c0 && col + w <= c1 {
            out.push(ch);
        }
        col += w;
        if col >= c1 {
            break;
        }
    }
    out
}

/// `wrap`, as byte ranges of `line`: each output line is `line[start..end]`,
/// prefixed with the line's indent (leading spaces and `>`) when the flag is
/// set. `wrap(line)` equals these ranges spelled out.
pub fn wrap_ranges(line: &str, max: usize) -> (String, Vec<(usize, usize, bool)>) {
    if max < 4 || width(line) <= max {
        return (String::new(), vec![(0, line.len(), false)]);
    }
    let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '>').collect();
    let iw = width(&indent);
    let mut out = Vec::new();
    let (mut s, mut e, mut ind, mut cur_w) = (0usize, 0usize, false, 0usize);
    let nonempty = |s: usize, e: usize, ind: bool| e > s || (ind && !indent.is_empty());
    let trimmed = |s: usize, e: usize| s + line[s..e].trim_end().len();
    let mut pos = 0;
    for word in line.split_inclusive(' ') {
        let ww = width(word);
        if cur_w + ww > max && nonempty(s, e, ind) {
            out.push((s, trimmed(s, e), ind));
            s = pos;
            e = pos;
            ind = true;
            cur_w = iw;
        }
        if ww > max {
            for (i, ch) in word.char_indices() {
                let cw = ch.width().unwrap_or(0);
                if cur_w + cw > max {
                    out.push((s, e, ind));
                    s = pos + i;
                    ind = false;
                    cur_w = 0;
                }
                e = pos + i + ch.len_utf8();
                cur_w += cw;
            }
        } else {
            e = pos + word.len();
            cur_w += ww;
        }
        pos += word.len();
    }
    let rest_blank = line[s..e].trim().is_empty() && !(ind && !indent.trim().is_empty());
    if !rest_blank {
        out.push((s, trimmed(s, e), ind));
    }
    (indent, out)
}

/// Web and mail links in plain text, as byte ranges: `https://…`, `http://…`,
/// `mailto:…` and `www.…`, without trailing punctuation.
pub fn find_urls(text: &str) -> Vec<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &lower[i..];
        let next = ["https://", "http://", "mailto:", "www."].iter().filter_map(|p| rest.find(p).map(|k| (k, *p))).min_by_key(|x| x.0);
        let Some((k, pre)) = next else { break };
        let start = i + k;
        // `www.` only at a word start
        let word_start = start == 0 || !text[..start].chars().next_back().map(|c| c.is_alphanumeric() || c == '/' || c == '.' || c == '@').unwrap_or(false);
        let mut end = start + text[start..].find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '[' | ']' | '{' | '}' | '|' | '\\' | '^')).unwrap_or(text.len() - start);
        while end > start {
            let c = text[..end].chars().next_back().unwrap();
            let unbalanced_paren = c == ')' && text[start..end].matches('(').count() < text[start..end].matches(')').count();
            if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*') || unbalanced_paren {
                end -= c.len_utf8();
            } else {
                break;
            }
        }
        if word_start && end > start + pre.len() + 1 {
            out.push((start, end));
            i = end;
        } else {
            i = start + pre.len();
        }
    }
    out
}

/// Decode %XX escapes (and `+` when `plus` is set).
pub fn percent_decode(s: &str, plus: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' && plus { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where a link really goes: unwraps Outlook Safe Links and similar
/// redirectors (`…?url=<target>`), for showing it.
pub fn link_target(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let redirect = ["safelinks.protection.outlook.com", "urldefense.com/v3/", "urldefense.proofpoint.com", "google.com/url?"];
    if redirect.iter().any(|r| lower.contains(r)) {
        if let Some(q) = url.find('?') {
            for kv in url[q + 1..].split('&') {
                if let Some(v) = kv.strip_prefix("url=").or_else(|| kv.strip_prefix("u=")).or_else(|| kv.strip_prefix("q=")) {
                    let t = percent_decode(v, false);
                    if t.starts_with("http") {
                        return t;
                    }
                }
            }
        }
    }
    url.to_string()
}

/// A link as people read it: the real target, without the scheme or `www.`.
pub fn link_display(url: &str) -> String {
    let t = link_target(url);
    let t = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(&t).to_string();
    t.strip_prefix("www.").unwrap_or(&t).trim_end_matches('/').to_string()
}

/// A path with the home folder shown as `~`.
pub fn home_short(p: &std::path::Path) -> String {
    // the demo sandbox's folders stand in for the real ones
    if let Some(d) = crate::demo::dir() {
        if let Ok(r) = p.strip_prefix(&d) {
            return format!("~/{} (demo)", r.display());
        }
    }
    match dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(|r| r.to_path_buf())) {
        Some(r) => format!("~/{}", r.display()),
        None => p.display().to_string(),
    }
}

/// 42s · 5m · 3h 10m · 2d
pub fn human_secs(s: i64) -> String {
    let s = s.max(0);
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h {}m", s / 3600, (s % 3600) / 60),
        _ => format!("{}d", s / 86400),
    }
}

/// An attachment's size; 0 means Mail hasn't downloaded it (it still can).
pub fn att_size(n: usize) -> String {
    if n == 0 { "on server".into() } else { human_size(n as u64) }
}

pub fn human_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.0} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / 1048576.0)
    }
}

pub fn initials(name: &str, addr: &str) -> String {
    let src = if name.trim().is_empty() { addr } else { name };
    let parts: Vec<&str> = src.split(|c: char| c.is_whitespace() || c == '.' || c == '@').filter(|p| !p.is_empty()).collect();
    let mut s = String::new();
    for p in parts.iter().take(2) {
        if let Some(c) = p.chars().next() {
            s.extend(c.to_uppercase());
        }
    }
    if s.is_empty() { "?".into() } else { s }
}

/// Icons with ASCII fallbacks for terminals without a Nerd Font.
pub struct Icons {
    pub on: bool,
}

impl Icons {
    pub fn get(&self, name: &str) -> &'static str {
        if self.on {
            match name {
                "inbox" => "󰚇",
                "allinbox" => "󰶈",
                "unread" => "󰇮",
                "flag" => "󰈻",
                "drafts" => "󰏫",
                "sent" => "󰑚",
                "trash" => "󰩺",
                "junk" => "󰍷",
                "archive" => "󰀼",
                "folder" => "󰉋",
                "label" => "󰓹",
                "attach" => "󰁦",
                "reply" => "󰑚",
                "fwd" => "󰒊",
                "dot" => "●",
                "mail" => "󰇮",
                "cal" => "\u{f0e17}",
                "clock" => "󰥔",
                "loc" => "󰍎",
                "people" => "󰡉",
                "link" => "󰌹",
                "download" => "󰇚",
                "cmdline" => "\u{f054}",
                "note" => "󰠮",
                "search" => "",
                "sync" => "󰑓",
                "check" => "",
                "cross" => "",
                "question" => "",
                "bell" => "󰂞",
                "thread" => "󰅺",
                "repeat" => "󰑖",
                "theme" => "󰏘",
                "outbox" => "󰅗",
                "chat" => "󰍩",
                "video" => "\u{f0567}",
                _ => "•",
            }
        } else {
            match name {
                "dot" => "*",
                "flag" => "!",
                "attach" => "@",
                "download" => "v",
                "cmdline" => ":",
                "check" => "v",
                "cross" => "x",
                "question" => "?",
                "video" => ">",
                _ => " ",
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spelled(line: &str, max: usize) -> Vec<String> {
        let (indent, r) = wrap_ranges(line, max);
        r.into_iter().map(|(s, e, ind)| format!("{}{}", if ind { indent.as_str() } else { "" }, &line[s..e])).collect()
    }

    #[test]
    fn wrap_ranges_match_wrap() {
        let long = format!("see https://example.com/{} now", "x".repeat(90));
        let samples = [
            "short",
            "The quick brown fox jumps over the lazy dog and keeps running far away",
            "> quoted text that goes on and on and on and on and on and on and on",
            "  indented paragraph with several words that will need wrapping here",
            "한글 텍스트도 줄바꿈이 되어야 합니다 한글 텍스트도 줄바꿈이 되어야 합니다",
            long.as_str(),
            "word   with   many    spaces   between   them   and   more   words   here",
            "",
        ];
        for s in samples {
            for w in [10, 20, 33, 50] {
                assert_eq!(spelled(s, w), wrap(s, w), "{s:?} at {w}");
            }
        }
    }

    #[test]
    fn urls_in_text() {
        let t = "Go to https://a.com/x?y=1. Or (see http://b.org/p_(q)) and <https://c.net/>, mail mailto:x@y.com or www.d.com!";
        let found: Vec<&str> = find_urls(t).into_iter().map(|(s, e)| &t[s..e]).collect();
        assert_eq!(found, ["https://a.com/x?y=1", "http://b.org/p_(q)", "https://c.net/", "mailto:x@y.com", "www.d.com"]);
        assert!(find_urls("email me at bob@www.example.com").is_empty());
        assert!(find_urls("https:// alone").is_empty());
    }

    #[test]
    fn safelinks() {
        let u = "https://nam04.safelinks.protection.outlook.com/?url=https%3A%2F%2Fclaude.ai%2Fmagic-link%23abc&data=05%7C02";
        assert_eq!(link_target(u), "https://claude.ai/magic-link#abc");
        assert_eq!(link_display(u), "claude.ai/magic-link#abc");
        assert_eq!(link_display("https://www.example.edu/"), "example.edu");
        assert_eq!(link_display("https://www.google.com/url?q=https://drive.google.com/x&sa=D"), "drive.google.com/x");
    }
}


// ---------------------------------------------------------------------------
// System clipboard (pbcopy / pbpaste). TERMPOST_CLIPBOARD=<file> uses a file
// instead (for tests).

#[cfg(test)]
thread_local! {
    static TEST_CLIPBOARD: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

pub fn copy_to_clipboard(s: &str) -> bool {
    use std::io::Write;
    #[cfg(test)]
    {
        TEST_CLIPBOARD.with(|c| *c.borrow_mut() = s.to_string());
        return true;
    }
    #[allow(unreachable_code)]
    if let Some(f) = std::env::var_os("TERMPOST_CLIPBOARD") {
        return std::fs::write(f, s).is_ok();
    }
    std::process::Command::new("pbcopy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            c.stdin.take().unwrap().write_all(s.as_bytes())?;
            c.wait()
        })
        .map(|st| st.success())
        .unwrap_or(false)
}

pub fn paste_from_clipboard() -> String {
    #[cfg(test)]
    {
        return TEST_CLIPBOARD.with(|c| c.borrow().clone());
    }
    #[allow(unreachable_code)]
    if let Some(f) = std::env::var_os("TERMPOST_CLIPBOARD") {
        return std::fs::read_to_string(f).unwrap_or_default();
    }
    std::process::Command::new("pbpaste").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}
