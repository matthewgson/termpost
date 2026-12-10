//! Doing things in Messages.app: sending through its scripting dictionary
//! (in the background), and reactions, edits, unsend and read / unread
//! through the embedded accessibility helper (helper/msghelper.swift).

use super::db::Chat;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{io::Write, path::PathBuf, process::Command};

static HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/termpost-msghelper"));

fn helper_path() -> Result<PathBuf> {
    let dir = dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("termpost");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join("termpost-msghelper");
    if std::fs::read(&p).ok().as_deref() != Some(HELPER) {
        let tmp = dir.join("termpost-msghelper.tmp");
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

fn ensure_running() {
    let running = || Command::new("pgrep").args(["-xq", "Messages"]).status().map(|s| s.success()).unwrap_or(true);
    if running() {
        return;
    }
    let _ = Command::new("open").args(["-g", "-j", "-b", "com.apple.MobileSMS"]).status();
    for _ in 0..100 {
        if running() {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Which message an action is for: its text, and how many later messages in
/// the chat have the same text (so the helper picks the right bubble).
pub struct Which<'a> {
    pub text: &'a str,
    pub nth: usize,
}

fn target(chat: &Chat) -> Value {
    let book = super::contacts::book();
    let mut names = vec![chat.name.clone()];
    if !chat.title.is_empty() {
        names.push(chat.title.clone());
    }
    let members: Vec<Vec<String>> = chat.handles.iter().map(|h| super::contacts::forms_for(&book, h)).collect();
    // the list shows the last message: a fallback for finding the chat
    let preview = if chat.last_text.contains(" reacted") || chat.last_text.contains("nsent a message") || chat.last_text == "Attachment" {
        String::new()
    } else {
        chat.last_text.chars().take(30).collect()
    };
    // What to type in Messages' search to find the chat. Several numbers or
    // addresses separated by spaces find the conversations with all of them:
    // a 1:1 chat by its number, a group by its members' numbers.
    let mut queries: Vec<String> = vec![];
    if chat.group {
        if !chat.title.is_empty() {
            queries.push(chat.title.clone());
        }
        queries.push(chat.handles.join(" "));
    } else {
        queries.extend(chat.handles.iter().cloned());
        if !chat.name.is_empty() && !chat.handles.contains(&chat.name) {
            queries.push(chat.name.clone());
        }
    }
    let mut seen = std::collections::HashSet::new();
    queries.retain(|q| !q.trim().is_empty() && seen.insert(q.clone()));
    queries.truncate(4);
    // the chat's latest texts, to make sure Messages is showing the right one
    let recent: Vec<String> = super::db::open()
        .and_then(|c| super::db::messages(&c, chat, 12, &book))
        .map(|ms| {
            ms.iter()
                .rev()
                .filter(|m| !m.is_system() && !m.unsent && !m.text.trim().is_empty())
                .take(4)
                .map(|m| m.text.clone())
                .collect()
        })
        .unwrap_or_default();
    json!({"handles": chat.handles, "group": chat.group, "names": names, "members": members, "preview": preview,
           "queries": queries, "recent": recent})
}

fn run_helper(req: Value) -> Result<Value> {
    if crate::demo::active() {
        return Ok(json!({"ok": true}));
    }
    ensure_running();
    let out = Command::new(helper_path()?).arg(req.to_string()).output().context("starting the Messages helper")?;
    if let Ok(f) = std::env::var("TERMPOST_DEBUG") {
        use std::io::Write;
        if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(if f.len() > 1 { PathBuf::from(f) } else { std::env::temp_dir().join("termpost-msghelper.log") }) {
            let _ = writeln!(log, "> {req}\n{}{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
        }
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| anyhow!("the Messages helper failed: {}", String::from_utf8_lossy(&out.stderr).trim()))?;
    if v["ok"].as_bool() == Some(true) {
        Ok(v)
    } else {
        Err(anyhow!(v["error"].as_str().unwrap_or("failed").to_string()))
    }
}

pub fn react(chat: &Chat, w: &Which, action: &str) -> Result<()> {
    if crate::demo::active() {
        return crate::demo::chat_react(chat, w.text, w.nth, action);
    }
    run_helper(json!({"cmd": "react", "chat": target(chat), "msg": {"text": w.text, "nth": w.nth}, "action": action})).map(|_| ())
}

pub fn edit(chat: &Chat, w: &Which, text: &str) -> Result<()> {
    if crate::demo::active() {
        return crate::demo::chat_edit(chat, w.text, w.nth, text, false);
    }
    run_helper(json!({"cmd": "edit", "chat": target(chat), "msg": {"text": w.text, "nth": w.nth}, "text": text})).map(|_| ())
}

pub fn unsend(chat: &Chat, w: &Which) -> Result<()> {
    if crate::demo::active() {
        return crate::demo::chat_edit(chat, w.text, w.nth, "", true);
    }
    run_helper(json!({"cmd": "unsend", "chat": target(chat), "msg": {"text": w.text, "nth": w.nth}})).map(|_| ())
}

/// The actions Messages offers on a message (tapback emoji included).
pub fn message_actions(chat: &Chat, w: &Which) -> Result<Vec<String>> {
    if crate::demo::active() {
        return Ok(["😄", "🔥", "🎉", "🥺"].iter().map(|s| s.to_string()).collect());
    }
    let v = run_helper(json!({"cmd": "actions", "chat": target(chat), "msg": {"text": w.text, "nth": w.nth}}))?;
    Ok(v["actions"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default())
}

pub fn set_read(chat: &Chat, read: bool) -> Result<()> {
    if crate::demo::active() {
        return crate::demo::chat_set_read(chat, read);
    }
    run_helper(json!({"cmd": if read { "read" } else { "unread" }, "chat": target(chat)})).map(|_| ())
}

// ---------------------------------------------------------------------------
// Sending

const SEND: &str = r#"
on run argv
	set tpKind to item 1 of argv
	set tpHow to item 2 of argv
	set tpDest to item 3 of argv
	set tpPayload to item 4 of argv
	tell application "Messages"
		if tpHow is "chat" then
			set tpTarget to chat id tpDest
		else if tpHow is "sms" then
			set tpTarget to participant tpDest of (1st account whose service type = SMS)
		else
			set tpTarget to participant tpDest of (1st account whose service type = iMessage)
		end if
		if tpKind is "file" then
			send (POSIX file tpPayload) to tpTarget
		else
			send tpPayload to tpTarget
		end if
	end tell
	return "ok"
end run
"#;

fn osa_send(kind: &str, how: &str, dest: &str, payload: &str) -> Result<()> {
    let mut child = Command::new("osascript")
        .args(["-", kind, how, dest, payload])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(SEND.as_bytes())?;
    let out = child.wait_with_output()?;
    if out.status.success() {
        Ok(())
    } else {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let e = e.split("execution error: ").last().unwrap_or(&e).trim().to_string();
        Err(anyhow!(e))
    }
}

/// Send text (`file: false`) or a file to a chat, in the background.
pub fn send(chat: &Chat, payload: &str, file: bool) -> Result<()> {
    if crate::demo::active() {
        return crate::demo::chat_send(chat, payload, file);
    }
    ensure_running();
    let kind = if file { "file" } else { "text" };
    let first = osa_send(kind, "chat", &chat.guid, payload);
    let Err(e) = first else { return Ok(()) };
    if !chat.group {
        if let Some(h) = chat.handles.first() {
            // the chat may not be loaded in Messages yet: address the person
            let how = if chat.service.eq_ignore_ascii_case("iMessage") { "imessage" } else { "sms" };
            if osa_send(kind, how, h, payload).is_ok() {
                return Ok(());
            }
            let other = if how == "sms" { "imessage" } else { "sms" };
            if osa_send(kind, other, h, payload).is_ok() {
                return Ok(());
            }
        }
    }
    if !file {
        // last resort: type it into the chat's message field
        return run_helper(json!({"cmd": "send", "chat": target(chat), "text": payload})).map(|_| ()).map_err(|e2| anyhow!("{e}; {e2}"));
    }
    Err(e)
}

const DELETE: &str = r#"
on run argv
	tell application "Messages"
		repeat with tpId in argv
			delete chat id (tpId as text)
		end repeat
	end tell
	return "ok"
end run
"#;

/// Delete a conversation in Messages (it goes to Messages' Recently Deleted).
/// A 1:1 chat termpost shows as one may be several in Messages (iMessage and
/// SMS): all of them go.
pub fn delete_chat(chat: &Chat) -> Result<()> {
    if crate::demo::active() {
        return crate::demo::chat_delete(chat);
    }
    ensure_running();
    let conn = super::db::open()?;
    let ids = chat.ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let guids: Vec<String> = if ids.is_empty() {
        vec![chat.guid.clone()]
    } else {
        let mut st = conn.prepare(&format!("SELECT guid FROM chat WHERE ROWID IN ({ids})"))?;
        st.query_map([], |r| r.get(0))?.flatten().collect()
    };
    let left = || -> i64 {
        if ids.is_empty() {
            return 0;
        }
        conn.query_row(&format!("SELECT count(*) FROM chat_message_join WHERE chat_id IN ({ids})"), [], |r| r.get(0)).unwrap_or(0)
    };
    let gone = || {
        for _ in 0..30 {
            if left() == 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    };
    let mut child = Command::new("osascript")
        .arg("-")
        .args(&guids)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(DELETE.as_bytes())?;
    let out = child.wait_with_output()?;
    if out.status.success() && gone() {
        return Ok(());
    }
    // Messages' own Delete… on the chat
    run_helper(json!({"cmd": "delete", "chat": target(chat)}))?;
    if gone() { Ok(()) } else { Err(anyhow!("Messages didn't delete the conversation")) }
}

/// Start a conversation: text to a phone number or address (iMessage, then SMS).
pub fn send_new(handle: &str, text: &str) -> Result<()> {
    if crate::demo::active() {
        let chat = Chat { handles: vec![handle.to_string()], guid: format!("any;-;{handle}"), ..Default::default() };
        return crate::demo::chat_send(&chat, text, false);
    }
    ensure_running();
    let handle = handle.trim();
    if handle.is_empty() {
        bail!("no recipient");
    }
    match osa_send("text", "imessage", handle, text) {
        Ok(()) => Ok(()),
        Err(e) => osa_send("text", "sms", handle, text).map_err(|e2| anyhow!("{e}; {e2}")),
    }
}

// ---------------------------------------------------------------------------
// Deletes queued from the command line: like a mail send, a delete waits
// out an undo delay in a detached `termpost __chat-delete ID` process, and
// `termpost chat cancel ID` stops it until then.

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct QueuedDelete {
    pub id: String,
    pub chat: String,
    pub name: String,
    /// Unix time it happens.
    pub due: i64,
}

fn delete_dir() -> PathBuf {
    let d = crate::config::data_dir().join("chat-deletes");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn queue_delete(chat: &Chat, delay: u64) -> Result<QueuedDelete> {
    use std::os::unix::process::CommandExt;
    let now = chrono::Utc::now();
    let id = format!("{:x}", (now.timestamp_micros() as u64) & 0xff_ffff);
    let q = QueuedDelete { id: id.clone(), chat: chat.guid.clone(), name: chat.name.clone(), due: now.timestamp() + delay as i64 };
    let tmp = delete_dir().join(format!("{id}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&q)?)?;
    std::fs::rename(&tmp, delete_dir().join(format!("{id}.json")))?;
    Command::new(std::env::current_exe()?)
        .args(["__chat-delete", &id])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()?;
    Ok(q)
}

pub fn cancel_delete(id: &str) -> Result<QueuedDelete> {
    let p = delete_dir().join(format!("{id}.json"));
    let q: QueuedDelete = match std::fs::read(&p) {
        Ok(b) => serde_json::from_slice(&b)?,
        Err(_) => bail!("no pending delete {id} (already done, or cancelled)"),
    };
    std::fs::remove_file(&p).with_context(|| format!("couldn't cancel {id}: it's being deleted"))?;
    Ok(q)
}

/// The detached worker: wait, then delete unless cancelled.
pub fn run_queued_delete(id: &str) -> Result<()> {
    let p = delete_dir().join(format!("{id}.json"));
    let q: QueuedDelete = serde_json::from_slice(&std::fs::read(&p)?)?;
    let wait = q.due - chrono::Utc::now().timestamp();
    if wait > 0 {
        std::thread::sleep(std::time::Duration::from_secs(wait as u64));
    }
    // claim it; if the file is gone it was cancelled
    let running = delete_dir().join(format!("{id}.running"));
    if std::fs::rename(&p, &running).is_err() {
        return Ok(());
    }
    let result = (|| -> Result<()> {
        let conn = super::db::open()?;
        let chats = super::db::chats(&conn, &super::contacts::book())?;
        match chats.iter().find(|c| c.guid == q.chat) {
            Some(c) => delete_chat(c),
            None => Ok(()), // already gone
        }
    })();
    match &result {
        Ok(()) => {
            let _ = std::fs::remove_file(&running);
        }
        Err(e) => {
            let _ = std::fs::write(delete_dir().join(format!("{id}.failed")), format!("{e:#}"));
            let _ = std::fs::remove_file(&running);
        }
    }
    result
}

/// Pending (and failed) command-line deletes.
pub fn pending_deletes() -> Vec<(QueuedDelete, String)> {
    let mut out = vec![];
    for e in std::fs::read_dir(delete_dir()).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) == Some("json") {
            if let Ok(q) = serde_json::from_slice::<QueuedDelete>(&std::fs::read(&p).unwrap_or_default()) {
                let state = if delete_dir().join(format!("{}.running", q.id)).exists() { "deleting" } else { "queued" };
                out.push((q, state.to_string()));
            }
        }
    }
    out.sort_by_key(|(q, _)| q.due);
    out
}
