//! Mail drafts termpost saved (`draft --save-to-mail`), and what became of
//! them. Mail gives a draft a new ID each time it is saved again and drops it
//! from its index once it is sent or deleted, so without a record an agent
//! can't tell "still waiting" from "sent an hour ago". Each saved draft is
//! remembered (Mail ID, Message-ID, conversation, recipients, a hash of the
//! text) and later matched against Drafts, Sent and Trash.

use super::db::{self, Mailbox, MsgRow, Role};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Tracked {
    /// Mail's ID for the draft when termpost saved it.
    pub id: i64,
    #[serde(default)]
    pub message_id: String,
    #[serde(default)]
    pub in_reply_to: String,
    /// The message it answers or forwards.
    #[serde(default)]
    pub reply_to_id: Option<i64>,
    /// Mail conversation IDs of the draft and of the message it answers.
    #[serde(default)]
    pub conversations: Vec<i64>,
    pub subject: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    #[serde(default)]
    pub bcc: Vec<String>,
    /// Hash of the draft's text as Mail saved it (whitespace folded).
    #[serde(default)]
    pub body_hash: Option<u64>,
    pub created: i64,
    #[serde(default)]
    pub replaces: Option<i64>,
    #[serde(default)]
    pub replaced_by: Option<i64>,
    /// The ID it has now, after being saved again in Mail.
    #[serde(default)]
    pub current: Option<i64>,
    /// What termpost itself did with it ("deleted", "sent").
    #[serde(default)]
    pub done: Option<String>,
}

fn path() -> PathBuf {
    crate::config::data_dir().join("mail-drafts.json")
}

pub fn load() -> Vec<Tracked> {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(list: &[Tracked]) {
    if let Ok(s) = serde_json::to_string_pretty(list) {
        let tmp = path().with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(tmp, path());
        }
    }
}

/// Remember a draft just saved; forget ones older than 180 days.
pub fn add(t: Tracked) {
    let mut list = load();
    let cutoff = chrono::Utc::now().timestamp() - 180 * 86400;
    list.retain(|x| x.created >= cutoff && x.id != t.id);
    if let Some(old) = t.replaces {
        for x in list.iter_mut().filter(|x| x.id == old || x.current == Some(old)) {
            x.replaced_by = Some(t.id);
        }
    }
    list.push(t);
    save(&list);
}

/// termpost sent or deleted Mail draft `id` itself.
pub fn mark_done(id: i64, what: &str) {
    let mut list = load();
    let mut hit = false;
    for x in list.iter_mut().filter(|x| x.id == id || x.current == Some(id)) {
        x.done = Some(what.to_string());
        hit = true;
    }
    if hit {
        save(&list);
    }
}

pub fn find(id: i64) -> Option<Tracked> {
    load().into_iter().rev().find(|x| x.id == id || x.current == Some(id))
}

pub fn body_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let folded: Vec<&str> = text.split_whitespace().collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    folded.join(" ").hash(&mut h);
    h.finish()
}

fn norm_subject(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn addrs(v: &[(String, String)]) -> Vec<String> {
    v.iter().map(|x| x.1.to_lowercase()).collect()
}

/// Fill in what Mail knows about a draft it has just indexed.
pub fn describe(conn: &Connection, boxes: &[Mailbox], row: &MsgRow, reply_to: Option<i64>) -> Tracked {
    let mut t = Tracked {
        id: row.id,
        subject: row.subject.clone(),
        created: chrono::Utc::now().timestamp(),
        message_id: db::message_id_header(conn, row.id).unwrap_or_default(),
        reply_to_id: reply_to,
        ..Default::default()
    };
    t.conversations.push(row.conversation);
    if let Some(o) = reply_to.and_then(|r| db::load_row(conn, r).ok()) {
        t.conversations.push(o.conversation);
    }
    t.conversations.retain(|c| *c != 0);
    t.conversations.dedup();
    if let Some(p) = boxes.iter().find(|b| b.id == row.mailbox).and_then(|b| super::msg::load(row.id, b)) {
        t.in_reply_to = p.in_reply_to.clone();
        if t.message_id.is_empty() {
            t.message_id = p.message_id.clone();
        }
        t.from = p.from.first().map(|x| x.1.clone()).unwrap_or_default();
        t.to = addrs(&p.to);
        t.cc = addrs(&p.cc);
        t.bcc = addrs(&p.bcc);
        t.body_hash = p.text.as_deref().map(body_hash);
    }
    t
}

/// What became of a tracked draft.
#[derive(Debug, Default)]
pub struct Fate {
    /// live | edited | sent | replaced | trashed | deleted | unknown
    pub status: &'static str,
    /// The ID it has in Drafts now (if Mail saved it again under a new one).
    pub current_id: Option<i64>,
    pub sent_id: Option<i64>,
    pub sent_at: Option<i64>,
    pub trash_id: Option<i64>,
    pub to_added: Vec<String>,
    pub to_removed: Vec<String>,
    pub cc_added: Vec<String>,
    pub cc_removed: Vec<String>,
    pub body_changed: Option<bool>,
    /// How a sent message was matched: "message-id", or "thread" (same
    /// subject and conversation, a recipient in common: likely, not certain).
    pub matched_by: Option<&'static str>,
    /// The draft's subject / recipients now (or as sent).
    pub subject: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
}

impl Fate {
    fn changed(&self) -> bool {
        !(self.to_added.is_empty() && self.to_removed.is_empty() && self.cc_added.is_empty() && self.cc_removed.is_empty())
            || self.body_changed == Some(true)
    }

    pub fn sentence(&self, t: &Tracked) -> String {
        let at = |ts: i64| crate::util::local(ts).format("%Y-%m-%d %H:%M").to_string();
        let mut s = match self.status {
            "live" => match self.current_id {
                Some(c) if c != t.id => format!("draft {} is still in Mail's Drafts (now ID {c})", t.id),
                _ => format!("draft {} is still in Mail's Drafts", t.id),
            },
            "edited" => format!("draft {} was edited in Mail and is still in Drafts as ID {}", t.id, self.current_id.unwrap_or(t.id)),
            "sent" => format!(
                "draft {} was sent as {}{}{}",
                t.id,
                self.sent_id.map(|x| x.to_string()).unwrap_or_default(),
                self.sent_at.map(|x| format!(" at {}", at(x))).unwrap_or_default(),
                if self.matched_by == Some("thread") { " (matched by subject, thread and recipients)" } else { "" }
            ),
            "replaced" => format!("draft {} was replaced by {} (`--replace`)", t.id, t.replaced_by.unwrap_or_default()),
            "trashed" => format!("draft {} was deleted (it is in Trash{})", t.id, self.trash_id.map(|x| format!(" as {x}")).unwrap_or_default()),
            "deleted" => format!("draft {} was deleted: it is no longer in Drafts and no sent message matches it", t.id),
            _ => format!("draft {}: Mail hasn't indexed it", t.id),
        };
        if let Some(d) = &t.done {
            s.push_str(&format!(" ({d} via termpost)"));
        }
        let mut ch = vec![];
        for (what, v) in [("To added", &self.to_added), ("To dropped", &self.to_removed), ("Cc added", &self.cc_added), ("Cc dropped", &self.cc_removed)] {
            if !v.is_empty() {
                ch.push(format!("{what}: {}", v.join(", ")));
            }
        }
        if self.body_changed == Some(true) {
            ch.push("text changed".into());
        }
        if !ch.is_empty() {
            s.push_str(&format!("; compared with the draft termpost saved: {}", ch.join("; ")));
        }
        s
    }

    pub fn json(&self, t: &Tracked) -> Value {
        let iso = |ts: i64| crate::util::local(ts).format("%Y-%m-%dT%H:%M:%S%:z").to_string();
        let mut v = json!({
            "id": t.id,
            "status": self.status,
            "subject": if self.subject.is_empty() { &t.subject } else { &self.subject },
            "to": if self.to.is_empty() && self.status != "sent" { &t.to } else { &self.to },
            "cc": if self.cc.is_empty() && self.status != "sent" { &t.cc } else { &self.cc },
            "saved": iso(t.created),
            "note": self.sentence(t),
        });
        if let Some(r) = t.reply_to_id {
            v["reply_to"] = json!(r);
        }
        if let Some(c) = self.current_id.filter(|c| *c != t.id) {
            v["current_id"] = json!(c);
        }
        if let Some(x) = self.sent_id {
            v["sent_id"] = json!(x);
        }
        if let Some(x) = self.sent_at {
            v["sent_at"] = json!(iso(x));
        }
        if let Some(x) = self.matched_by {
            v["matched_by"] = json!(x);
        }
        if let Some(x) = self.trash_id {
            v["trash_id"] = json!(x);
        }
        if let Some(x) = t.replaced_by {
            v["replaced_by"] = json!(x);
        }
        if let Some(x) = t.replaces {
            v["replaces"] = json!(x);
        }
        if let Some(d) = &t.done {
            v["done_by_termpost"] = json!(d);
        }
        if self.changed() {
            let mut c = json!({});
            for (k, x) in [("to_added", &self.to_added), ("to_removed", &self.to_removed), ("cc_added", &self.cc_added), ("cc_removed", &self.cc_removed)] {
                if !x.is_empty() {
                    c[k] = json!(x);
                }
            }
            if let Some(b) = self.body_changed {
                c["body_changed"] = json!(b);
            }
            v["changes"] = c;
        }
        v
    }
}

fn role(boxes: &[Mailbox], mb: i64) -> Option<Role> {
    boxes.iter().find(|b| b.id == mb).map(|b| b.role)
}

/// Rows after `after` in mailboxes with this role, oldest first.
fn rows_after(conn: &Connection, boxes: &[Mailbox], r: Role, after: i64) -> Vec<MsgRow> {
    let ids: Vec<i64> = boxes.iter().filter(|b| b.role == r).map(|b| b.id).collect();
    if ids.is_empty() {
        return vec![];
    }
    let list = ids.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
    let sql = format!("SELECT ROWID FROM messages WHERE ROWID > ? AND deleted = 0 AND mailbox IN ({list}) ORDER BY ROWID LIMIT 3000");
    let Ok(mut st) = conn.prepare(&sql) else { return vec![] };
    let found: Vec<i64> = st.query_map([after], |r| r.get(0)).map(|it| it.flatten().collect()).unwrap_or_default();
    found.into_iter().filter_map(|id| db::load_row(conn, id).ok()).collect()
}

/// A message's recipients and text: from its file if Mail has it, else the index.
fn content(conn: &Connection, boxes: &[Mailbox], row: &MsgRow) -> (Vec<String>, Vec<String>, Option<u64>) {
    if let Some(p) = boxes.iter().find(|b| b.id == row.mailbox).and_then(|b| super::msg::load(row.id, b)) {
        if !p.to.is_empty() || !p.cc.is_empty() {
            return (addrs(&p.to), addrs(&p.cc), p.text.as_deref().map(body_hash));
        }
    }
    let rc = db::recipients(conn, row.id).unwrap_or_default();
    (addrs(&rc.to), addrs(&rc.cc), None)
}

fn diff(f: &mut Fate, t: &Tracked, to: Vec<String>, cc: Vec<String>, body: Option<u64>) {
    // Mail's index files a draft's Cc under To, so compare the union first
    // and only call it a To/Cc change when the file told us which is which.
    let was: Vec<&String> = t.to.iter().chain(&t.cc).collect();
    let now: Vec<&String> = to.iter().chain(&cc).collect();
    f.to_added = to.iter().filter(|a| !was.contains(a)).cloned().collect();
    f.cc_added = cc.iter().filter(|a| !was.contains(a)).cloned().collect();
    f.to_removed = t.to.iter().filter(|a| !now.contains(a)).cloned().collect();
    f.cc_removed = t.cc.iter().filter(|a| !now.contains(a)).cloned().collect();
    f.body_changed = match (t.body_hash, body) {
        (Some(a), Some(b)) => Some(a != b),
        _ => None,
    };
    f.to = to;
    f.cc = cc;
}

/// Work out what became of `t`. Returns the fate, and `t` updated with the
/// draft's current ID when Mail saved it again (the caller may store that).
pub fn fate(conn: &Connection, boxes: &[Mailbox], t: &Tracked) -> (Fate, Option<Tracked>) {
    let mut f = Fate { status: "unknown", ..Default::default() };
    if t.id == 0 {
        return (f, None);
    }
    // termpost deleted it itself after saving a newer version
    if t.replaced_by.is_some() {
        f.status = "replaced";
        return (f, None);
    }
    let subj = norm_subject(&t.subject);
    let cur = t.current.unwrap_or(t.id);

    // 1. still there (maybe moved)
    let deleted = conn.query_row("SELECT deleted FROM messages WHERE ROWID = ?", [cur], |r| r.get::<_, i64>(0)).map(|d| d != 0).unwrap_or(true);
    if let Some(row) = db::load_row(conn, cur).ok().filter(|_| !deleted) {
        match role(boxes, row.mailbox) {
            Some(Role::Drafts) => {
                let (to, cc, body) = content(conn, boxes, &row);
                diff(&mut f, t, to, cc, body);
                f.subject = row.subject.clone();
                f.current_id = Some(cur);
                f.status = if f.changed() { "edited" } else { "live" };
                return (f, None);
            }
            Some(Role::Trash) => {
                f.status = "trashed";
                f.trash_id = Some(cur);
                return (f, None);
            }
            Some(Role::Sent) => {
                let (to, cc, body) = content(conn, boxes, &row);
                diff(&mut f, t, to, cc, body);
                f.status = "sent";
                f.sent_id = Some(cur);
                f.sent_at = Some(row.date);
                f.subject = row.subject.clone();
                return (f, None);
            }
            _ => {}
        }
    }
    // Some(how) when `r` is (probably) this draft again
    let ours = |r: &MsgRow| -> Option<&'static str> {
        if !t.message_id.is_empty() && db::message_id_header(conn, r.id).as_deref() == Some(t.message_id.as_str()) {
            return Some("message-id");
        }
        let same_subj = norm_subject(&r.subject) == subj;
        let same_conv = r.conversation != 0 && t.conversations.contains(&r.conversation);
        (same_subj && (same_conv || t.conversations.is_empty())).then_some("thread")
    };
    let overlap = |to: &[String], cc: &[String]| {
        let all: Vec<&String> = t.to.iter().chain(&t.cc).collect();
        all.is_empty() || to.iter().chain(cc).any(|a| all.contains(&a))
    };

    // 2. sent: the first matching message in Sent saved after the draft
    for r in rows_after(conn, boxes, Role::Sent, t.id) {
        if let Some(how) = ours(&r) {
            let (to, cc, body) = content(conn, boxes, &r);
            if how != "message-id" && !overlap(&to, &cc) {
                continue;
            }
            f.matched_by = Some(how);
            diff(&mut f, t, to, cc, body);
            f.status = "sent";
            f.sent_id = Some(r.id);
            f.sent_at = Some(r.date);
            f.subject = r.subject.clone();
            return (f, None);
        }
    }
    // 3. saved again in Mail: a newer draft of the same message
    if let Some(r) = rows_after(conn, boxes, Role::Drafts, cur).into_iter().find(|r| ours(r).is_some()) {
        let (to, cc, body) = content(conn, boxes, &r);
        diff(&mut f, t, to, cc, body);
        f.status = if f.changed() { "edited" } else { "live" };
        f.current_id = Some(r.id);
        f.subject = r.subject.clone();
        let mut u = t.clone();
        u.current = Some(r.id);
        return (f, Some(u));
    }
    // 4. deleted to Trash, or gone
    if let Some(r) = rows_after(conn, boxes, Role::Trash, t.id).into_iter().find(|r| ours(r).is_some()) {
        f.status = "trashed";
        f.trash_id = Some(r.id);
        return (f, None);
    }
    f.status = "deleted";
    (f, None)
}

/// Store a draft's new current ID.
pub fn remember(u: &Tracked) {
    let mut list = load();
    if let Some(x) = list.iter_mut().find(|x| x.id == u.id) {
        x.current = u.current;
        save(&list);
    }
}

/// `fate` for one tracked draft as JSON, storing a new current ID.
pub fn status_json(conn: &Connection, boxes: &[Mailbox], t: &Tracked) -> Value {
    let (f, u) = fate(conn, boxes, t);
    if let Some(u) = &u {
        remember(u);
    }
    f.json(t)
}

/// For "no message with ID": what became of a draft termpost saved.
pub fn explain(conn: &Connection, boxes: &[Mailbox], id: i64) -> Option<String> {
    let t = find(id)?;
    let (f, u) = fate(conn, boxes, &t);
    if let Some(u) = &u {
        remember(u);
    }
    Some(f.sentence(&t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_with_what_was_saved() {
        assert_eq!(body_hash("Noon works.\n\nAlex\n"), body_hash("Noon  works.\r\n\r\nAlex"));
        let t = Tracked { to: vec!["a@x.org".into()], cc: vec!["b@x.org".into(), "c@x.org".into()], body_hash: Some(1), ..Default::default() };
        let mut f = Fate::default();
        // Cc c dropped, d added; b moved from Cc to To isn't a change
        diff(&mut f, &t, vec!["a@x.org".into(), "b@x.org".into()], vec!["d@x.org".into()], Some(1));
        assert_eq!(f.cc_removed, vec!["c@x.org"]);
        assert_eq!(f.cc_added, vec!["d@x.org"]);
        assert!(f.to_added.is_empty() && f.to_removed.is_empty());
        assert_eq!(f.body_changed, Some(false));
        assert!(f.changed());
        f.status = "sent";
        f.sent_id = Some(9);
        assert!(f.sentence(&t).contains("Cc dropped: c@x.org"));
    }
}
