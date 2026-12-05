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
                "cal" => "",
                "clock" => "󰥔",
                "loc" => "󰍎",
                "people" => "󰡉",
                "link" => "󰌹",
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
                _ => "•",
            }
        } else {
            match name {
                "dot" => "*",
                "flag" => "!",
                "attach" => "@",
                "check" => "v",
                "cross" => "x",
                "question" => "?",
                _ => " ",
            }
        }
    }
}
