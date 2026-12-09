//! Delayed sending with undo, like Apple Mail's "Undo send delay".
//!
//! Every send (from the TUI or the CLI) is written to the outbox as
//! `<id>.json` with a due time. A small detached `termpost __deliver <id>`
//! process waits until it is due and then hands it to Mail.app. Cancelling
//! just deletes the file; the deliverer claims it by renaming it to
//! `<id>.sending` first, so a cancel and a send can never both win.
//!
//! The delay follows Mail's own setting (Settings → Composing → Undo send
//! delay; `UndoSendDelayTime`, default 10 s) unless `send_delay` is set in
//! config.toml.

use super::{actions, actions::Outgoing, compose};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Queued {
    pub id: String,
    pub created: i64,
    /// Unix time the message goes to Mail.app.
    pub due: i64,
    pub out: Outgoing,
    /// The draft file, kept until the message is sent (so undo can reopen it).
    pub draft: Option<PathBuf>,
    /// "tui" | "cli"
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Sending,
    Failed(String),
    Sent,
    /// Cancelled, or never existed.
    Gone,
}

impl State {
    pub fn label(&self) -> String {
        match self {
            State::Queued => "queued".into(),
            State::Sending => "sending".into(),
            State::Failed(_) => "failed".into(),
            State::Sent => "sent".into(),
            State::Gone => "cancelled".into(),
        }
    }
}

pub fn dir() -> PathBuf {
    let d = crate::config::data_dir().join("outbox");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn file(id: &str, ext: &str) -> PathBuf {
    dir().join(format!("{id}.{ext}"))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Mail.app's "Undo send delay" in seconds (0 = off). Mail stores nothing
/// until the setting is changed, and its default is 10 seconds.
pub fn mail_undo_delay() -> u64 {
    Command::new("defaults")
        .args(["read", "com.apple.mail", "UndoSendDelayTime"])
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<f64>().ok())
        .map(|v| v.max(0.0) as u64)
        .unwrap_or(10)
}

/// Delay to use: config.toml `send_delay` if set, else Mail's own setting.
pub fn default_delay(cfg: &crate::config::Config) -> u64 {
    cfg.send_delay.unwrap_or_else(mail_undo_delay)
}

fn new_id() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mix = (n as u64) ^ ((std::process::id() as u64) << 32);
    format!("{:06x}", (mix ^ (mix >> 23)) & 0xff_ffff)
}

/// Queue a message to go out at `due` (unix time) and start its deliverer.
pub fn enqueue(mut out: Outgoing, draft: Option<PathBuf>, due: i64, source: &str) -> Result<Queued> {
    out.visible = false;
    if out.is_blank() {
        bail!("the message has no text (nothing above the quote) — not sent");
    }
    let mut id = new_id();
    while file(&id, "json").exists() {
        id = new_id();
    }
    let q = Queued { id: id.clone(), created: now(), due, out, draft, source: source.into() };
    let tmp = file(&id, "tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&q)?)?;
    std::fs::rename(&tmp, file(&id, "json"))?;
    spawn_deliverer(&id)?;
    Ok(q)
}

fn spawn_deliverer(id: &str) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    let child = Command::new(exe)
        .args(["__deliver", id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // own process group: survives the TUI quitting and terminal Ctrl-C
        .process_group(0)
        .spawn()?;
    let _ = std::fs::write(file(id, "pid"), child.id().to_string());
    Ok(())
}

fn alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid.trim()]).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// Restart deliverers for queued messages whose process is gone (after a
/// reboot or crash). Overdue messages go out right away.
pub fn resume() {
    for (q, st) in list() {
        if st == State::Queued {
            let running = std::fs::read_to_string(file(&q.id, "pid")).map(|p| alive(&p)).unwrap_or(false);
            if !running {
                let _ = spawn_deliverer(&q.id);
            }
        }
    }
}

/// Body of `termpost __deliver <id>`.
pub fn deliver(id: &str) -> Result<()> {
    let queued = file(id, "json");
    loop {
        let Ok(text) = std::fs::read_to_string(&queued) else { return Ok(()) }; // cancelled
        let q: Queued = serde_json::from_str(&text)?;
        let left = q.due - now();
        if left <= 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis((left as u64 * 1000).min(500)));
    }
    // Claim it; if this fails it was cancelled (or another deliverer won).
    let sending = file(id, "sending");
    if std::fs::rename(&queued, &sending).is_err() {
        return Ok(());
    }
    let q: Queued = serde_json::from_str(&std::fs::read_to_string(&sending)?)?;
    let native = crate::config::Config::load().0.native_send();
    let result = actions::send(&q.out, native);
    let _ = std::fs::remove_file(file(id, "pid"));
    match result {
        Ok(how) => {
            if std::env::var_os("TERMPOST_DRY_SEND").is_none() {
                log_sent(&q, if how.contains("scripted") { "script" } else { "native" });
            }
            if let Some(d) = &q.draft {
                compose::discard(d);
            }
            let _ = std::fs::remove_file(&sending);
            Ok(())
        }
        Err(e) => {
            let msg = format!("{e:#}");
            let _ = std::fs::write(file(id, "failed"), serde_json::json!({ "queued": q, "error": msg }).to_string());
            let _ = std::fs::remove_file(&sending);
            Err(anyhow!(msg))
        }
    }
}

fn log_sent(q: &Queued, method: &str) {
    use std::io::Write;
    let line = serde_json::json!({
        "id": q.id,
        "sent_at": now(),
        "subject": q.out.subject,
        "to": q.out.to.iter().chain(&q.out.cc).chain(&q.out.bcc).map(|x| x.1.clone()).collect::<Vec<_>>(),
        "source": q.source,
        "method": method,
    });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir().join("sent.jsonl")) {
        let _ = writeln!(f, "{line}");
    }
}

fn read_failed(id: &str) -> Option<(Queued, String)> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file(id, "failed")).ok()?).ok()?;
    Some((serde_json::from_value(v["queued"].clone()).ok()?, v["error"].as_str().unwrap_or("").to_string()))
}

pub fn state(id: &str) -> State {
    if file(id, "json").exists() {
        State::Queued
    } else if file(id, "sending").exists() {
        State::Sending
    } else if let Some((_, e)) = read_failed(id) {
        State::Failed(e)
    } else if std::fs::read_to_string(dir().join("sent.jsonl"))
        .map(|s| s.lines().any(|l| l.contains(&format!("\"id\":\"{id}\""))))
        .unwrap_or(false)
    {
        State::Sent
    } else {
        State::Gone
    }
}

/// Everything not yet sent: queued, sending and failed, oldest first.
pub fn list() -> Vec<(Queued, State)> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir()) {
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            let id = p.file_stem().and_then(|x| x.to_str()).unwrap_or("").to_string();
            match ext {
                "json" | "sending" => {
                    if let Some(q) = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<Queued>(&s).ok()) {
                        v.push((q, if ext == "json" { State::Queued } else { State::Sending }));
                    }
                }
                "failed" => {
                    if let Some((q, e)) = read_failed(&id) {
                        v.push((q, State::Failed(e)));
                    }
                }
                _ => {}
            }
        }
    }
    v.sort_by_key(|x| (x.0.due, x.0.created));
    v
}

/// Stop a queued message (or clear a failed one). Its draft is kept.
pub fn cancel(id: &str) -> Result<Queued> {
    let queued = file(id, "json");
    if let Ok(text) = std::fs::read_to_string(&queued) {
        // Removing the file is the cancel; the deliverer exits when it notices.
        if std::fs::remove_file(&queued).is_ok() {
            let _ = std::fs::remove_file(file(id, "pid"));
            return Ok(serde_json::from_str(&text)?);
        }
    }
    if let Some((q, _)) = read_failed(id) {
        let _ = std::fs::remove_file(file(id, "failed"));
        return Ok(q);
    }
    match state(id) {
        State::Sending => bail!("{id} is already being sent"),
        State::Sent => bail!("{id} was already sent"),
        _ => bail!("no queued message {id}"),
    }
}
