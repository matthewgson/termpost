//! Events are created and edited as small text files in your editor:
//!
//! ```text
//! Title: Lab meeting
//! Calendar: Work (Exchange)
//! Start: 2026-12-05 10:00
//! End: 2026-12-05 11:00
//! All-day: no
//! Location: MUMA 220
//! URL:
//! Alerts: 15m
//!
//! notes…
//! ```

use super::{Calendar, Event};
use crate::util::local;
use anyhow::{Result, anyhow, bail};
use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use serde_json::{Value, json};
use std::path::PathBuf;

pub fn cal_label(c: &Calendar) -> String {
    format!("{} ({})", c.title, c.source)
}

fn fmt_alarms(a: &[i64]) -> String {
    a.iter()
        .map(|m| if *m == 0 { "0m".to_string() } else if m % 1440 == 0 { format!("{}d", m / 1440) } else if m % 60 == 0 { format!("{}h", m / 60) } else { format!("{m}m") })
        .collect::<Vec<_>>()
        .join(", ")
}

pub struct EventDraft {
    pub path: PathBuf,
    pub original: String,
    pub editing: Option<Event>,
}

pub fn write(
    ev: Option<&Event>,
    start: i64,
    end: i64,
    all_day: bool,
    cal: &Calendar,
    title: &str,
    notes: &str,
    calendars: &[Calendar],
) -> Result<EventDraft> {
    let fmt = |ts: i64, all: bool| {
        if all { local(ts).format("%Y-%m-%d").to_string() } else { local(ts).format("%Y-%m-%d %H:%M").to_string() }
    };
    let (t, s, e, ad, loc, url, alarms, nt, c) = match ev {
        Some(ev) => (
            ev.title.clone(),
            ev.start_ts(),
            if ev.all_day { ev.end_ts() - 1 } else { ev.end_ts() },
            ev.all_day,
            ev.location.clone(),
            ev.url.clone(),
            fmt_alarms(&ev.alarms),
            ev.notes.clone(),
            calendars.iter().find(|c| c.id == ev.cal).unwrap_or(cal),
        ),
        None => (title.to_string(), start, end, all_day, String::new(), String::new(), "15m".into(), notes.to_string(), cal),
    };
    let writable: Vec<String> = calendars.iter().filter(|c| c.writable).map(cal_label).collect();
    let mut s_out = String::new();
    s_out.push_str(&format!("Title: {t}\n"));
    s_out.push_str(&format!("Calendar: {}\n", cal_label(c)));
    s_out.push_str(&format!("Start: {}\n", fmt(s, ad)));
    s_out.push_str(&format!("End: {}\n", fmt(e, ad)));
    s_out.push_str(&format!("All-day: {}\n", if ad { "yes" } else { "no" }));
    s_out.push_str(&format!("Location: {loc}\n"));
    s_out.push_str(&format!("URL: {url}\n"));
    s_out.push_str(&format!("Alerts: {alarms}\n"));
    s_out.push('\n');
    s_out.push_str(&nt);
    if !nt.ends_with('\n') {
        s_out.push('\n');
    }
    s_out.push_str("\n# Lines starting with # are ignored. Times: YYYY-MM-DD HH:MM (24h) or 'tomorrow 14:00'.\n");
    s_out.push_str("# Alerts: comma-separated like 10m, 1h, 1d. Calendars you can write to:\n");
    for w in writable {
        s_out.push_str(&format!("#   {w}\n"));
    }
    let dir = crate::config::cache_dir().join("events");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("event-{}.txt", Local::now().format("%Y%m%d-%H%M%S")));
    std::fs::write(&path, &s_out)?;
    Ok(EventDraft { path, original: s_out, editing: ev.cloned() })
}

pub fn parse_when(s: &str, all_day: bool) -> Result<i64> {
    let s = s.trim().to_ascii_lowercase();
    let today = Local::now().date_naive();
    let (date_part, time_part) = {
        let mut words = s.splitn(2, ' ');
        (words.next().unwrap_or(""), words.next().unwrap_or("").trim().to_string())
    };
    let date = match date_part {
        "today" => today,
        "tomorrow" => today.succ_opt().unwrap(),
        "yesterday" => today.pred_opt().unwrap(),
        d => NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .or_else(|_| NaiveDate::parse_from_str(d, "%m/%d/%Y"))
            .map_err(|_| anyhow!("can't read date '{d}'"))?,
    };
    let time = if all_day || time_part.is_empty() {
        NaiveTime::from_hms_opt(0, 0, 0).unwrap()
    } else {
        let t = time_part.replace(' ', "");
        NaiveTime::parse_from_str(&t, "%H:%M")
            .or_else(|_| NaiveTime::parse_from_str(&t, "%I:%M%p"))
            .or_else(|_| NaiveTime::parse_from_str(&format!("{}:00{}", &t[..t.len().saturating_sub(2)], &t[t.len().saturating_sub(2)..]), "%I:%M%p"))
            .map_err(|_| anyhow!("can't read time '{time_part}'"))?
    };
    let dt = NaiveDateTime::new(date, time);
    Local.from_local_datetime(&dt).earliest().map(|d| d.timestamp()).ok_or_else(|| anyhow!("invalid local time"))
}

fn parse_alarms(s: &str) -> Vec<i64> {
    s.split(',')
        .filter_map(|p| {
            let p = p.trim().to_ascii_lowercase();
            if p.is_empty() || p == "none" {
                return None;
            }
            let (n, unit) = p.split_at(p.find(|c: char| !c.is_ascii_digit()).unwrap_or(p.len()));
            let n: i64 = n.parse().ok()?;
            Some(match unit.trim() {
                "h" | "hr" | "hour" | "hours" => n * 60,
                "d" | "day" | "days" => n * 1440,
                _ => n,
            })
        })
        .collect()
}

/// Returns the EventKit field map for create/update.
pub fn parse(d: &EventDraft, calendars: &[Calendar]) -> Result<Value> {
    parse_str(&crate::mail::compose::read_text(&d.path)?, calendars)
}

/// Same as [`parse`], from the template text itself (used by the CLI).
pub fn parse_str(s: &str, calendars: &[Calendar]) -> Result<Value> {
    let s: String = s.lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>().join("\n");
    let (head, notes) = match s.find("\n\n") {
        Some(i) => (&s[..i], s[i + 2..].trim().to_string()),
        None => (s.as_str(), String::new()),
    };
    let get = |k: &str| {
        head.lines()
            .find_map(|l| l.split_once(':').filter(|(kk, _)| kk.trim().eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string()))
            .unwrap_or_default()
    };
    let title = get("Title");
    if title.is_empty() {
        bail!("event needs a title");
    }
    let all_day = matches!(get("All-day").to_ascii_lowercase().as_str(), "yes" | "y" | "true");
    let start = parse_when(&get("Start"), all_day)?;
    let end_s = get("End");
    let mut end = if end_s.is_empty() { if all_day { start } else { start + 3600 } } else { parse_when(&end_s, all_day)? };
    if all_day {
        end += 86400 - 1; // inclusive last day
    }
    if end < start {
        bail!("end is before start");
    }
    let cal_name = get("Calendar");
    let cal = calendars
        .iter()
        .find(|c| cal_label(c).eq_ignore_ascii_case(&cal_name) || c.title.eq_ignore_ascii_case(&cal_name))
        .ok_or_else(|| anyhow!("unknown calendar '{cal_name}'"))?;
    if !cal.writable {
        bail!("calendar '{}' is read-only", cal.title);
    }
    Ok(json!({
        "title": title,
        "cal": cal.id,
        "start": start as f64,
        "end": end as f64,
        "all_day": all_day,
        "location": get("Location"),
        "url": get("URL"),
        "notes": notes,
        "alarms": parse_alarms(&get("Alerts")),
    }))
}

pub fn unchanged(d: &EventDraft) -> bool {
    crate::mail::compose::read_text(&d.path).map(|s| s == d.original).unwrap_or(false)
}
