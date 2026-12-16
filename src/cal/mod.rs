//! Calendar data via the embedded EventKit helper (see helper/calhelper.swift).

pub mod meeting;
pub mod template;

use crate::app::AppMsg;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::Sender,
};

static HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/termpost-calhelper"));

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Calendar {
    pub id: String,
    pub title: String,
    pub source: String,
    pub color: String,
    pub writable: bool,
    #[serde(default)]
    pub subscribed: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct Person {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub me: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Event {
    pub id: String,
    pub cal: String,
    pub title: String,
    pub start: f64,
    pub end: f64,
    pub all_day: bool,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub recurring: bool,
    #[serde(default)]
    pub occurrence: f64,
    #[serde(default)]
    pub organizer: Option<Person>,
    #[serde(default)]
    pub attendees: Vec<Person>,
    #[serde(default)]
    pub alarms: Vec<i64>,
    /// Its video-meeting join link, found once on loading.
    #[serde(skip)]
    pub meeting: Option<meeting::Meeting>,
}

impl Event {
    pub fn start_ts(&self) -> i64 {
        self.start as i64
    }
    pub fn end_ts(&self) -> i64 {
        self.end as i64
    }
    /// Whether the event touches the local day [day_start, day_start+86400).
    pub fn on_day(&self, day_start: i64) -> bool {
        let day_end = day_start + 86400;
        let s = self.start_ts();
        let e = self.end_ts().max(s + 1);
        s < day_end && e > day_start
    }
    /// Where it is, for showing: the location, or "Zoom" when the location is
    /// empty or just the meeting link.
    pub fn place(&self) -> String {
        match &self.meeting {
            Some(m) if self.location.trim().is_empty() || self.location.contains("://") => m.service.to_string(),
            _ => self.location.clone(),
        }
    }
    pub fn my_status(&self) -> Option<&str> {
        self.attendees.iter().find(|a| a.me).map(|a| a.status.as_str())
    }
}

#[derive(Debug)]
pub enum CalMsg {
    Ready { granted: bool, error: String },
    Changed,
    Calendars { calendars: Vec<Calendar>, default: String },
    Events { start: i64, end: i64, events: Vec<Event> },
    Done { cmd: String, ok: bool, error: String },
    Died(String),
}

pub struct CalClient {
    stdin: ChildStdin,
    child: Child,
    next_id: u64,
}

fn helper_path() -> Result<PathBuf> {
    let dir = dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("termpost");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join("termpost-calhelper");
    let current = std::fs::read(&p).ok();
    if current.as_deref() != Some(HELPER) {
        let tmp = dir.join("termpost-calhelper.tmp");
        std::fs::write(&tmp, HELPER)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&tmp, &p)?;
    }
    Ok(p)
}

impl CalClient {
    pub fn spawn(tx: Sender<AppMsg>) -> Result<CalClient> {
        let demo = crate::demo::active();
        let path = if demo { std::env::current_exe()? } else { helper_path()? };
        let mut child = Command::new(&path)
            .args(if demo { &["__demo-cal"][..] } else { &[][..] })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("starting {}", path.display()))?;
        let stdout = child.stdout.take().unwrap();
        let stdin = child.stdin.take().unwrap();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(m) = decode(v) {
                    if tx.send(AppMsg::Cal(m)).is_err() {
                        break;
                    }
                }
            }
            let _ = tx.send(AppMsg::Cal(CalMsg::Died("calendar helper exited".into())));
        });
        Ok(CalClient { stdin, child, next_id: 1 })
    }

    fn send(&mut self, mut v: Value) {
        v["id"] = json!(self.next_id);
        self.next_id += 1;
        let _ = writeln!(self.stdin, "{v}");
        let _ = self.stdin.flush();
    }

    pub fn calendars(&mut self) {
        self.send(json!({"cmd": "calendars"}));
    }
    pub fn events(&mut self, start: i64, end: i64) {
        self.send(json!({"cmd": "events", "start": start as f64, "end": end as f64}));
    }
    pub fn create(&mut self, fields: Value) {
        self.send(json!({"cmd": "create", "event": fields}));
    }
    pub fn update(&mut self, ev: &Event, fields: Value, future: bool) {
        self.send(json!({"cmd": "update", "event_id": ev.id, "occurrence": ev.occurrence, "span": if future {"future"} else {"this"}, "event": fields}));
    }
    pub fn delete(&mut self, ev: &Event, future: bool) {
        self.delete_id(&ev.id, ev.occurrence, future);
    }
    pub fn delete_id(&mut self, id: &str, occurrence: f64, future: bool) {
        self.send(json!({"cmd": "delete", "event_id": id, "occurrence": occurrence, "span": if future {"future"} else {"this"}}));
    }
}

impl Drop for CalClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn decode(v: Value) -> Option<CalMsg> {
    if let Some(ev) = v.get("event").and_then(|e| e.as_str()) {
        return match ev {
            "ready" => Some(CalMsg::Ready {
                granted: v["granted"].as_bool().unwrap_or(false),
                error: v["error"].as_str().unwrap_or("").to_string(),
            }),
            "changed" => Some(CalMsg::Changed),
            _ => None,
        };
    }
    let ok = v["ok"].as_bool().unwrap_or(false);
    let cmd = v["cmd"].as_str().unwrap_or("").to_string();
    if ok && cmd == "calendars" {
        let calendars = serde_json::from_value(v["calendars"].clone()).unwrap_or_default();
        return Some(CalMsg::Calendars { calendars, default: v["default"].as_str().unwrap_or("").into() });
    }
    if ok && cmd == "events" {
        let mut events: Vec<Event> = serde_json::from_value(v["events"].clone()).unwrap_or_default();
        for e in &mut events {
            e.meeting = meeting::find(e);
        }
        return Some(CalMsg::Events { start: v["start"].as_f64()? as i64, end: v["end"].as_f64()? as i64, events });
    }
    Some(CalMsg::Done { cmd, ok, error: v["error"].as_str().unwrap_or("").to_string() })
}
