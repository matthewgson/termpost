//! Read-only access to Apple Mail's "Envelope Index" SQLite database.
//! Everything here is a local read: no network, typically single-digit ms.

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, params_from_iter};
use std::{collections::HashMap, path::PathBuf};

pub fn mail_root() -> PathBuf {
    if let Some(d) = crate::demo::mail_root() {
        return d;
    }
    dirs::home_dir().unwrap_or_default().join("Library/Mail/V10")
}

pub fn db_path() -> PathBuf {
    mail_root().join("MailData/Envelope Index")
}

pub fn open() -> Result<Connection> {
    let p = db_path();
    let c = Connection::open_with_flags(&p, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .with_context(|| format!("opening {}", p.display()))?;
    c.busy_timeout(std::time::Duration::from_millis(500))?;
    // Fail fast with a clear message if Full Disk Access is missing.
    c.query_row("SELECT count(*) FROM mailboxes", [], |r| r.get::<_, i64>(0))
        .context("cannot read Apple Mail's database — grant Full Disk Access to your terminal")?;
    Ok(c)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Inbox,
    Drafts,
    Sent,
    Junk,
    Trash,
    Archive,
    AllMail,
    Other,
}

#[derive(Clone, Debug)]
pub struct Mailbox {
    pub id: i64,
    pub account: String, // account UUID (= folder name under V10)
    pub scheme: String,  // ews | imap | local
    pub path: String,    // decoded, e.g. "[Gmail]/All Mail"
    pub name: String,    // display name
    pub role: Role,
    pub source: Option<i64>, // Some(all-mail id) for Gmail label mailboxes
    pub total: i64,
    pub unread: i64,
}

impl Mailbox {
    pub fn is_label(&self) -> bool {
        self.source.is_some()
    }
}

#[derive(Clone, Debug)]
pub struct MsgRow {
    pub id: i64,
    pub mailbox: i64,
    pub sender_name: String,
    pub sender_addr: String,
    pub subject: String,
    pub summary: String,
    pub date: i64,
    pub read: bool,
    pub flagged: bool,
    pub flags: i64,
    pub conversation: i64,
    pub message_id: i64,
    /// Attachment count (Mail's `attachments` table; see `msg::fix_attachments`).
    pub att: i64,
    /// The count Mail keeps in the message flags (bits 10-15; 63 = none).
    /// It also counts inline images, so it only marks rows to check.
    pub att_hint: i64,
    /// The first attachment's name, for the list.
    pub att_name: String,
    /// Number of messages folded into this row when threading is on.
    pub thread_count: usize,
    pub thread_unread: bool,
}

impl MsgRow {
    pub fn attachments(&self) -> i64 {
        self.att
    }
    pub fn answered(&self) -> bool {
        self.flags & (1 << 2) != 0
    }
    pub fn forwarded(&self) -> bool {
        self.flags & (1 << 8) != 0
    }
    pub fn from_display(&self) -> &str {
        if self.sender_name.trim().is_empty() { &self.sender_addr } else { &self.sender_name }
    }
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn role_for(path: &str) -> Role {
    let p = path.to_ascii_lowercase();
    let last = p.rsplit('/').next().unwrap_or(&p);
    match last {
        "inbox" => Role::Inbox,
        "drafts" => Role::Drafts,
        "sent" | "sent items" | "sent mail" | "sent messages" => Role::Sent,
        "junk" | "junk email" | "spam" | "junk e-mail" => Role::Junk,
        "trash" | "deleted items" | "deleted messages" | "bin" => Role::Trash,
        "archive" => Role::Archive,
        "all mail" => Role::AllMail,
        _ => Role::Other,
    }
}

fn display_name(path: &str, role: Role) -> String {
    match role {
        Role::Inbox => "Inbox".into(),
        Role::Drafts => "Drafts".into(),
        Role::Sent => "Sent".into(),
        Role::Junk => "Junk".into(),
        Role::Trash => "Trash".into(),
        Role::Archive => "Archive".into(),
        Role::AllMail => "All Mail".into(),
        Role::Other => path.trim_start_matches("[Gmail]/").to_string(),
    }
}

pub fn load_mailboxes(c: &Connection) -> Result<Vec<Mailbox>> {
    let mut st = c.prepare_cached(
        "SELECT ROWID, url, total_count, unread_count, source FROM mailboxes ORDER BY ROWID",
    )?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<i64>>(4)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, url, total, unread, source) = row?;
        let Some((scheme, rest)) = url.split_once("://") else { continue };
        let Some((acct, path)) = rest.split_once('/') else { continue };
        let path = url_decode(path);
        let role = role_for(&path);
        out.push(Mailbox {
            id,
            account: acct.to_string(),
            scheme: scheme.to_string(),
            name: display_name(&path, role),
            path,
            role,
            source,
            total,
            unread,
        });
    }
    Ok(out)
}

/// What the message list is showing.
#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    AllInboxes,
    Unread,
    Flagged,
    AllSent,
    AllDrafts,
    Mailbox(i64),
    /// Search across every mailbox (except trash/junk).
    Everywhere,
}

/// Builds the WHERE clause for a scope. Gmail label mailboxes go through the
/// `labels` join table; everything else is a direct `mailbox =` match.
pub fn scope_sql(scope: &Scope, boxes: &[Mailbox]) -> (String, Vec<i64>) {
    let by_role = |r: Role| -> Vec<&Mailbox> { boxes.iter().filter(|b| b.role == r).collect() };
    let excluded: Vec<i64> = boxes.iter().filter(|b| matches!(b.role, Role::Trash | Role::Junk)).map(|b| b.id).collect();
    let union = |set: Vec<&Mailbox>| -> (String, Vec<i64>) {
        let direct: Vec<i64> = set.iter().filter(|b| !b.is_label()).map(|b| b.id).collect();
        let labels: Vec<i64> = set.iter().filter(|b| b.is_label()).map(|b| b.id).collect();
        let mut parts = Vec::new();
        let mut args = Vec::new();
        if !direct.is_empty() {
            parts.push(format!("m.mailbox IN ({})", qmarks(direct.len())));
            args.extend(direct);
        }
        if !labels.is_empty() {
            parts.push(format!("m.ROWID IN (SELECT message_id FROM labels WHERE mailbox_id IN ({}))", qmarks(labels.len())));
            args.extend(labels);
        }
        if parts.is_empty() {
            ("0".into(), args)
        } else {
            (format!("({})", parts.join(" OR ")), args)
        }
    };
    match scope {
        Scope::AllInboxes => union(by_role(Role::Inbox)),
        Scope::Unread => {
            let (s, a) = union(by_role(Role::Inbox));
            (format!("{s} AND m.read = 0"), a)
        }
        Scope::AllSent => union(by_role(Role::Sent)),
        Scope::AllDrafts => union(by_role(Role::Drafts)),
        Scope::Mailbox(id) => union(boxes.iter().filter(|b| b.id == *id).collect()),
        Scope::Flagged | Scope::Everywhere => {
            let flag = if *scope == Scope::Flagged { "m.flagged = 1" } else { "1" };
            if excluded.is_empty() {
                (flag.into(), vec![])
            } else {
                (format!("{flag} AND m.mailbox NOT IN ({})", qmarks(excluded.len())), excluded)
            }
        }
    }
}

fn qmarks(n: usize) -> String {
    vec!["?"; n].join(",")
}

const ROW_SELECT: &str = "SELECT m.ROWID, m.mailbox, COALESCE(a.comment,''), COALESCE(a.address,''),
        COALESCE(m.subject_prefix,'') || COALESCE(s.subject,''), COALESCE(su.summary,''),
        COALESCE(m.date_received, m.date_sent, 0), m.read, m.flagged, m.flags, m.conversation_id, m.message_id,
        (SELECT count(*) FROM attachments x WHERE x.message = m.ROWID),
        (m.flags >> 10) & 63,
        COALESCE((SELECT name FROM attachments x WHERE x.message = m.ROWID ORDER BY x.ROWID LIMIT 1), '')
    FROM messages m
    LEFT JOIN addresses a ON a.ROWID = m.sender
    LEFT JOIN subjects s ON s.ROWID = m.subject
    LEFT JOIN summaries su ON su.ROWID = m.summary";

fn map_row(r: &rusqlite::Row) -> rusqlite::Result<MsgRow> {
    Ok(MsgRow {
        id: r.get(0)?,
        mailbox: r.get(1)?,
        sender_name: r.get(2)?,
        sender_addr: r.get(3)?,
        subject: r.get(4)?,
        summary: r.get::<_, String>(5)?.split_whitespace().collect::<Vec<_>>().join(" "),
        date: r.get(6)?,
        read: r.get::<_, i64>(7)? != 0,
        flagged: r.get::<_, i64>(8)? != 0,
        flags: r.get(9)?,
        conversation: r.get(10)?,
        message_id: r.get(11)?,
        att: r.get(12)?,
        att_hint: r.get(13)?,
        att_name: r.get(14)?,
        thread_count: 1,
        thread_unread: r.get::<_, i64>(7)? == 0,
    })
}

/// Load a page of messages, newest first. `filter` is a case-insensitive
/// substring matched against sender, subject and preview.
pub fn load_messages(c: &Connection, scope: &Scope, boxes: &[Mailbox], filter: &str, limit: usize) -> Result<Vec<MsgRow>> {
    load_messages_with(c, scope, boxes, filter, limit, false)
}

/// `load_messages`, optionally only messages that may have attachments
/// (confirm with `msg::fix_attachments`).
pub fn load_messages_with(c: &Connection, scope: &Scope, boxes: &[Mailbox], filter: &str, limit: usize, att_only: bool) -> Result<Vec<MsgRow>> {
    let (w, args) = scope_sql(scope, boxes);
    let mut sql = format!("{ROW_SELECT} WHERE m.deleted = 0 AND {w}");
    if att_only {
        sql.push_str(" AND (EXISTS (SELECT 1 FROM attachments x WHERE x.message = m.ROWID) OR ((m.flags >> 10) & 63) BETWEEN 1 AND 62)");
    }
    let mut vals: Vec<rusqlite::types::Value> = args.into_iter().map(rusqlite::types::Value::from).collect();
    let terms: Vec<String> = filter.split_whitespace().map(|t| format!("%{}%", t.replace('%', ""))).collect();
    for t in &terms {
        sql.push_str(" AND (s.subject LIKE ? OR a.address LIKE ? OR a.comment LIKE ? OR su.summary LIKE ?)");
        for _ in 0..4 {
            vals.push(t.clone().into());
        }
    }
    sql.push_str(" ORDER BY m.date_received DESC LIMIT ?");
    vals.push((limit as i64).into());
    let mut st = c.prepare_cached(&sql)?;
    let rows = st.query_map(params_from_iter(vals.iter()), map_row)?;
    let mut out = Vec::with_capacity(limit.min(4096));
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Collapse rows into conversations (newest message represents the thread).
pub fn thread(rows: Vec<MsgRow>) -> Vec<MsgRow> {
    let mut idx: HashMap<i64, usize> = HashMap::new();
    let mut out: Vec<MsgRow> = Vec::new();
    for r in rows {
        if r.conversation != 0 {
            if let Some(&i) = idx.get(&r.conversation) {
                let t = &mut out[i];
                t.thread_count += 1;
                t.thread_unread |= !r.read;
                t.flagged |= r.flagged;
                // a conversation shows a paperclip if any message has one
                t.att += r.att;
                if t.att_name.is_empty() {
                    t.att_name = r.att_name;
                }
                continue;
            }
            idx.insert(r.conversation, out.len());
        }
        out.push(r);
    }
    out
}

/// All messages in a conversation, newest first, de-duplicated. Messages in
/// the `hide` mailboxes (Trash, Junk, Drafts) are left out, except `keep`
/// (the message that was opened), so a thread shows what was actually sent.
pub fn conversation(c: &Connection, conv: i64, hide: &[i64], keep: i64) -> Result<Vec<MsgRow>> {
    let mut sql = format!("{ROW_SELECT} WHERE m.deleted = 0 AND m.conversation_id = ?");
    let mut vals: Vec<rusqlite::types::Value> = vec![conv.into()];
    if !hide.is_empty() {
        sql.push_str(&format!(" AND (m.mailbox NOT IN ({}) OR m.ROWID = ?)", qmarks(hide.len())));
        vals.extend(hide.iter().map(|x| rusqlite::types::Value::from(*x)));
        vals.push(keep.into());
    }
    sql.push_str(" ORDER BY m.date_received DESC LIMIT 200");
    let mut st = c.prepare_cached(&sql)?;
    let rows = st.query_map(params_from_iter(vals.iter()), map_row)?;
    // One card per message: Mail keeps several rows for the same Message-ID
    // (Gmail Inbox + All Mail, Sent + Inbox for mail to yourself). The card
    // is unread if any copy is.
    let mut seen: HashMap<i64, usize> = HashMap::new();
    let mut out: Vec<MsgRow> = Vec::new();
    for r in rows {
        let r = r?;
        if r.message_id != 0 {
            if let Some(&i) = seen.get(&r.message_id) {
                out[i].read &= r.read;
                out[i].thread_unread = !out[i].read;
                continue;
            }
            seen.insert(r.message_id, out.len());
        }
        out.push(r);
    }
    Ok(out)
}

/// Every unread message of a conversation, duplicates included.
pub fn unread_in_conversation(c: &Connection, conv: i64) -> Vec<MsgRow> {
    let sql = format!("{ROW_SELECT} WHERE m.deleted = 0 AND m.read = 0 AND m.conversation_id = ? LIMIT 500");
    let Ok(mut st) = c.prepare_cached(&sql) else { return vec![] };
    st.query_map([conv], map_row).map(|it| it.flatten().collect()).unwrap_or_default()
}

/// Unread copies of the same message (same Message-ID) in other mailboxes.
pub fn unread_copies(c: &Connection, message_id: i64) -> Vec<MsgRow> {
    copies(c, message_id).into_iter().filter(|r| !r.read).collect()
}

/// Every copy of a message (same Message-ID), in any mailbox.
pub fn copies(c: &Connection, message_id: i64) -> Vec<MsgRow> {
    if message_id == 0 {
        return vec![];
    }
    let sql = format!("{ROW_SELECT} WHERE m.deleted = 0 AND m.message_id = ? LIMIT 50");
    let Ok(mut st) = c.prepare_cached(&sql) else { return vec![] };
    st.query_map([message_id], map_row).map(|it| it.flatten().collect()).unwrap_or_default()
}

/// Where a moved message ended up: its row in `mailbox` (the same ROWID when
/// Mail moved it in place, a new one when it copied it there).
pub fn moved_copy(c: &Connection, message_id: i64, old_id: i64, mailbox: i64) -> Option<i64> {
    c.query_row(
        "SELECT ROWID FROM messages WHERE ((message_id = ?1 AND ?1 != 0) OR ROWID = ?2) AND mailbox = ?3 AND deleted = 0
         ORDER BY ROWID DESC LIMIT 1",
        [message_id, old_id, mailbox],
        |r| r.get(0),
    )
    .ok()
}

pub fn load_row(c: &Connection, id: i64) -> Result<MsgRow> {
    let sql = format!("{ROW_SELECT} WHERE m.ROWID = ?");
    Ok(c.query_row(&sql, [id], map_row)?)
}

#[derive(Clone, Debug, Default)]
pub struct Recipients {
    pub to: Vec<(String, String)>,
    pub cc: Vec<(String, String)>,
}

pub fn recipients(c: &Connection, id: i64) -> Result<Recipients> {
    let mut st = c.prepare_cached(
        "SELECT r.type, a.address, a.comment FROM recipients r JOIN addresses a ON a.ROWID = r.address
         WHERE r.message = ? ORDER BY r.type, r.position",
    )?;
    let mut rc = Recipients::default();
    for row in st.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
        let (t, addr, name) = row?;
        if t == 0 { rc.to.push((name, addr)) } else { rc.cc.push((name, addr)) }
    }
    Ok(rc)
}

pub fn message_id_header(c: &Connection, id: i64) -> Option<String> {
    c.query_row(
        "SELECT g.message_id_header FROM messages m JOIN message_global_data g ON g.ROWID = m.global_message_id WHERE m.ROWID = ?",
        [id],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// The message with this Message-ID header (e.g. what a draft replies to).
pub fn find_by_message_id(c: &Connection, header: &str) -> Option<MsgRow> {
    let h = header.trim();
    let h = if h.starts_with('<') { h.to_string() } else { format!("<{h}>") };
    let id: i64 = c
        .query_row(
            "SELECT m.ROWID FROM messages m JOIN message_global_data g ON g.ROWID = m.global_message_id
             WHERE g.message_id_header = ? AND m.deleted = 0 ORDER BY m.ROWID LIMIT 1",
            [h],
            |r| r.get(0),
        )
        .ok()?;
    load_row(c, id).ok()
}

/// For a "Re: X" draft without In-Reply-To: the newest message titled X
/// sent by one of `from` (the draft's recipients), outside Drafts.
pub fn find_reply_target(c: &Connection, subject: &str, from: &[String], drafts: &[i64]) -> Option<MsgRow> {
    let mut subj = subject.trim();
    loop {
        let l = subj.to_ascii_lowercase();
        match ["re:", "aw:", "sv:"].iter().find(|p| l.starts_with(*p)) {
            Some(p) => subj = subj[p.len()..].trim_start(),
            None => break,
        }
    }
    if subj.is_empty() || from.is_empty() {
        return None;
    }
    let sql = format!(
        "SELECT m.ROWID FROM messages m JOIN subjects s ON s.ROWID = m.subject JOIN addresses a ON a.ROWID = m.sender
         WHERE s.subject = ? AND m.deleted = 0 AND lower(a.address) IN ({}) AND m.mailbox NOT IN ({})
         ORDER BY m.date_received DESC LIMIT 1",
        qmarks(from.len()),
        qmarks(drafts.len().max(1))
    );
    let mut vals: Vec<rusqlite::types::Value> = vec![subj.to_string().into()];
    vals.extend(from.iter().map(|f| rusqlite::types::Value::from(f.to_lowercase())));
    vals.extend(drafts.iter().map(|d| rusqlite::types::Value::from(*d)));
    if drafts.is_empty() {
        vals.push((-1i64).into());
    }
    let id: i64 = c.query_row(&sql, params_from_iter(vals.iter()), |r| r.get(0)).ok()?;
    load_row(c, id).ok()
}

/// Addresses for To:/Cc: completion, most frequently used first.
pub fn address_book(c: &Connection) -> Vec<(String, String)> {
    // people you've written to or heard from, most frequent first
    let Ok(mut st) = c.prepare(
        "SELECT a.address, max(a.comment), sum(x.n) n FROM (
             SELECT address id, count(*) n FROM recipients GROUP BY address
             UNION ALL
             SELECT sender id, count(*) n FROM messages WHERE sender IS NOT NULL GROUP BY sender
         ) x JOIN addresses a ON a.ROWID = x.id
         WHERE a.address LIKE '%@%' AND a.address NOT LIKE '%noreply%' AND a.address NOT LIKE '%no-reply%'
           AND a.address NOT LIKE '%donotreply%'
         GROUP BY lower(a.address) ORDER BY n DESC LIMIT 5000",
    ) else {
        return vec![];
    };
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())))
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
}

/// Cheap change detection: data_version bumps whenever another connection
/// (i.e. Mail.app) commits.
pub fn data_version(c: &Connection) -> i64 {
    c.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap_or(0)
}
