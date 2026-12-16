//! Compose drafts as plain files, edited in termpost's own compose pane (or
//! your `$EDITOR` with `inline_editor = false`):
//!
//! ```text
//! From: Ada Lovelace <ada@example.edu>
//! To: Charles Babbage <charles@example.edu>
//! Cc:
//! Bcc:
//! Subject: Re: Analytical engine
//! Attach:
//!
//! body…
//! ```

use super::actions::{MsgRef, OutKind, Outgoing};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DraftMeta {
    pub kind: String, // new | reply | replyall | forward
    pub ref_id: Option<i64>,
    pub ref_account: Option<String>,
    pub ref_mailbox: Option<String>,
    /// First line of the quote termpost added ("On …, X wrote:"). Everything
    /// from there on is for reference: Mail.app adds its own quote when sending.
    #[serde(default)]
    pub quote_start: Option<String>,
    /// The Mail.app draft this was resumed from (deleted after sending).
    #[serde(default)]
    pub mail_draft: Option<MsgRef>,
    /// That Mail draft was replaced by a newer version (`--replace`): its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<i64>,
}

impl DraftMeta {
    pub fn new(kind: &str) -> DraftMeta {
        DraftMeta { kind: kind.into(), ref_id: None, ref_account: None, ref_mailbox: None, quote_start: None, mail_draft: None, replaced_by: None }
    }
}

pub struct Draft {
    pub path: PathBuf,
    pub meta: DraftMeta,
    /// 1-based line to put the cursor on.
    pub cursor_line: usize,
    pub original: String,
    /// Created just now (not resumed): if it is closed untouched, throw it away.
    pub fresh: bool,
    /// Why this copy of a Mail draft is out of date, if it is (checked before sending).
    pub stale: Option<String>,
    /// The user said to send it anyway.
    pub stale_ok: bool,
}

/// Where a termpost copy of a Mail draft stands against Mail.
#[derive(Clone, Debug, PartialEq)]
pub enum CopyState {
    /// A termpost draft of its own (not a copy of a Mail draft).
    Local,
    /// The Mail draft it copies is still in Drafts.
    Live,
    /// The Mail draft was replaced (`draft --replace`) by this newer one.
    Replaced(i64),
    /// The Mail draft is gone and a message with this subject was sent since.
    Sent(i64),
    /// The Mail draft is no longer in Drafts (deleted, or saved again in Mail).
    Gone,
}

impl CopyState {
    pub fn label(&self) -> &'static str {
        match self {
            CopyState::Local => "local",
            CopyState::Live => "live",
            CopyState::Replaced(_) => "replaced",
            CopyState::Sent(_) => "sent",
            CopyState::Gone => "orphaned",
        }
    }
    pub fn stale(&self) -> bool {
        matches!(self, CopyState::Replaced(_) | CopyState::Sent(_) | CopyState::Gone)
    }
    /// For people: why the copy is out of date.
    pub fn why(&self) -> String {
        match self {
            CopyState::Replaced(n) => format!("the Mail draft it was copied from was replaced by a newer version (Mail draft {n})"),
            CopyState::Sent(n) => format!("the Mail draft it was copied from is gone, and a message with this subject was sent since (Sent {n})"),
            CopyState::Gone => "the Mail draft it was copied from is no longer in Drafts (sent, deleted, or saved again in Mail)".into(),
            _ => String::new(),
        }
    }
}

/// What's in Mail's Drafts and Sent, to tell where termpost's copies stand.
pub struct MailDrafts {
    live: std::collections::HashSet<i64>,
    sent: Vec<(String, i64, i64)>, // (subject, date, id)
}

impl MailDrafts {
    pub fn load(conn: &rusqlite::Connection, boxes: &[super::db::Mailbox]) -> MailDrafts {
        use super::db::{self, Scope};
        let live = db::load_messages(conn, &Scope::AllDrafts, boxes, "", 500).unwrap_or_default().iter().map(|r| r.id).collect();
        let sent = db::load_messages(conn, &Scope::AllSent, boxes, "", 300).unwrap_or_default().into_iter().map(|r| (r.subject.trim().to_lowercase(), r.date, r.id)).collect();
        MailDrafts { live, sent }
    }

    pub fn state(&self, meta: &DraftMeta, path: &Path, subject: &str) -> CopyState {
        let Some(md) = &meta.mail_draft else { return CopyState::Local };
        if self.live.contains(&md.id) {
            return CopyState::Live;
        }
        if let Some(n) = meta.replaced_by {
            return CopyState::Replaced(n);
        }
        let since = std::fs::metadata(path).and_then(|m| m.created()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        let subj = subject.trim().to_lowercase();
        match self.sent.iter().filter(|s| s.0 == subj && s.1 >= since - 60).max_by_key(|s| s.1) {
            Some(s) => CopyState::Sent(s.2),
            None => CopyState::Gone,
        }
    }
}

/// A draft file's meta (the .json beside it).
pub fn load_meta(path: &Path) -> Option<DraftMeta> {
    serde_json::from_str(&std::fs::read_to_string(path.with_extension("json")).ok()?).ok()
}

/// `--replace OLD` saved NEW: copies of OLD are out of date.
pub fn mark_replaced(old: i64, new: i64) -> usize {
    let mut n = 0;
    for (p, ..) in list_drafts() {
        if let Some(mut m) = load_meta(&p).filter(|m| m.mail_draft.as_ref().is_some_and(|d| d.id == old)) {
            m.replaced_by = Some(new);
            if serde_json::to_string(&m).ok().and_then(|s| std::fs::write(p.with_extension("json"), s).ok()).is_some() {
                n += 1;
            }
        }
    }
    n
}

/// The pid of the termpost that has this draft open in its compose pane.
pub fn open_by(path: &Path) -> Option<u32> {
    let pid: u32 = std::fs::read_to_string(path.with_extension("lock")).ok()?.trim().parse().ok()?;
    let alive = std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).contains("termpost")).unwrap_or(false);
    alive.then_some(pid)
}

/// Mark the draft as open in this process's compose pane (or not).
pub fn set_open(path: &Path, open: bool) {
    let lock = path.with_extension("lock");
    if open {
        let _ = std::fs::write(lock, std::process::id().to_string());
    } else if std::fs::read_to_string(&lock).ok().map(|s| s.trim() == std::process::id().to_string()).unwrap_or(false) {
        let _ = std::fs::remove_file(lock);
    }
}

pub fn fmt_addr(name: &str, addr: &str) -> String {
    if name.trim().is_empty() || name == addr {
        addr.to_string()
    } else if name.contains(',') || name.contains('"') {
        format!("\"{}\" <{addr}>", name.replace('"', ""))
    } else {
        format!("{name} <{addr}>")
    }
}

pub fn fmt_list(v: &[(String, String)]) -> String {
    v.iter().map(|(n, a)| fmt_addr(n, a)).collect::<Vec<_>>().join(", ")
}

/// Split "A <a@x>, \"B, C\" <b@x>, c@x" into (name, address) pairs.
pub fn parse_list(s: &str) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let (mut cur, mut q, mut angle) = (String::new(), false, false);
    for ch in s.chars() {
        match ch {
            '"' => q = !q,
            '<' => angle = true,
            '>' => angle = false,
            ',' | ';' if !q && !angle => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    parts.push(cur);
    parts
        .into_iter()
        .filter_map(|p| {
            let p = p.trim();
            if p.is_empty() {
                return None;
            }
            if let (Some(l), Some(r)) = (p.find('<'), p.rfind('>')) {
                let name = p[..l].trim().trim_matches('"').trim().to_string();
                Some((name, p[l + 1..r].trim().to_string()))
            } else {
                Some((String::new(), p.to_string()))
            }
        })
        .collect()
}

pub fn quote(text: &str) -> String {
    text.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n")
}

pub fn drafts_dir() -> PathBuf {
    let d = crate::config::data_dir().join("drafts");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub struct Template {
    pub meta: DraftMeta,
    pub from: String,
    pub to: Vec<(String, String)>,
    pub cc: Vec<(String, String)>,
    pub bcc: Vec<(String, String)>,
    pub subject: String,
    pub attach: Vec<String>,
    /// Your own message (empty when the editor opens for you to write it).
    pub text: String,
    /// Quoted original / forwarded message, below the signature.
    pub body: String,
    pub signature: Option<String>,
}

impl Template {
    pub fn new(kind: &str, from: String) -> Template {
        Template {
            meta: DraftMeta::new(kind),
            from,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: String::new(),
            attach: vec![],
            text: String::new(),
            body: String::new(),
            signature: None,
        }
    }
}

pub fn write_draft(t: Template) -> Result<Draft> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    let path = drafts_dir().join(format!("{stamp}-{}.eml", t.meta.kind));
    let mut s = String::new();
    s.push_str(&format!("From: {}\n", t.from));
    s.push_str(&format!("To: {}\n", fmt_list(&t.to)));
    s.push_str(&format!("Cc: {}\n", fmt_list(&t.cc)));
    s.push_str(&format!("Bcc: {}\n", fmt_list(&t.bcc)));
    s.push_str(&format!("Subject: {}\n", t.subject));
    s.push_str(&format!("Attach: {}\n", t.attach.join(", ")));
    s.push('\n');
    let body_line = 8;
    s.push_str(t.text.trim_end());
    s.push('\n');
    if let Some(sig) = &t.signature {
        s.push_str(&format!("\n-- \n{sig}\n"));
    }
    if !t.body.is_empty() {
        s.push('\n');
        s.push_str(&t.body);
        s.push('\n');
    }
    // quoted mail often carries CRLF; keep the file in plain newlines so the
    // editor and the "was it changed?" check see the same text
    if s.contains('\r') {
        s = s.replace("\r\n", "\n").replace('\r', "\n");
    }
    std::fs::write(&path, &s)?;
    std::fs::write(path.with_extension("json"), serde_json::to_string(&t.meta)?)?;
    let cursor_line = if t.to.is_empty() { 2 } else { body_line };
    Ok(Draft { path, meta: t.meta, cursor_line, original: s, fresh: true, stale: None, stale_ok: false })
}

/// A draft file's text with plain `\n` line ends. Neovim's mail ftplugin
/// saves `.eml` files with CRLF (RFC 5322), which would otherwise hide the
/// blank line between the headers and the body.
pub fn read_text(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path).map(|s| if s.contains('\r') { s.replace("\r\n", "\n") } else { s })
}

pub fn load_draft(path: &Path) -> Result<Draft> {
    let original = read_text(path)?;
    let meta = std::fs::read_to_string(path.with_extension("json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| DraftMeta::new("new"));
    Ok(Draft { path: path.to_path_buf(), meta, cursor_line: 8, original, fresh: false, stale: None, stale_ok: false })
}

pub fn discard(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(path.with_extension("json"));
    let _ = std::fs::remove_file(path.with_extension("lock"));
}

/// termpost's drafts: (path, subject, To, Cc).
pub fn list_drafts() -> Vec<(PathBuf, String, String, String)> {
    let mut v: Vec<(PathBuf, String, String, String)> = std::fs::read_dir(drafts_dir())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().map(|x| x == "eml").unwrap_or(false))
                .map(|p| {
                    let s = read_text(&p).unwrap_or_default();
                    let get = |k: &str| {
                        s.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string())).unwrap_or_default()
                    };
                    let subj = get("Subject:");
                    let to = get("To:");
                    let cc = get("Cc:");
                    (p, subj, to, cc)
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

pub fn expand(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        dirs::home_dir().unwrap_or_default().join(rest)
    } else {
        PathBuf::from(p)
    }
}

/// Parse an edited draft into something Mail.app can send.
pub fn parse_draft(d: &Draft) -> Result<Outgoing> {
    let s = read_text(&d.path)?;
    let (head, body) = match s.find("\n\n") {
        Some(i) => (&s[..i], &s[i + 2..]),
        None => (s.as_str(), ""),
    };
    let mut o = Outgoing {
        kind: match d.meta.kind.as_str() {
            "reply" => OutKind::Reply,
            "replyall" => OutKind::ReplyAll,
            "forward" => OutKind::Forward,
            _ => OutKind::New,
        },
        reference: match (&d.meta.ref_id, &d.meta.ref_account, &d.meta.ref_mailbox) {
            (Some(id), Some(a), Some(m)) => Some(MsgRef { id: *id, account: a.clone(), mailbox: m.clone() }),
            _ => None,
        },
        from: String::new(),
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: String::new(),
        body: String::new(),
        attachments: vec![],
        visible: false,
        quoted: String::new(),
        delete_after: d.meta.mail_draft.clone(),
        save_only: false,
    };
    if o.reference.is_none() && !matches!(o.kind, OutKind::New) {
        o.kind = OutKind::New;
    }
    for line in head.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "from" => o.from = v.to_string(),
            "to" => o.to = parse_list(v),
            "cc" => o.cc = parse_list(v),
            "bcc" => o.bcc = parse_list(v),
            "subject" => o.subject = v.to_string(),
            "attach" | "attachment" | "attachments" => {
                for f in v.split(',').map(str::trim).filter(|f| !f.is_empty()) {
                    let p = expand(f);
                    if !p.exists() {
                        bail!("attachment not found: {}", p.display());
                    }
                    o.attachments.push(p);
                }
            }
            _ => {}
        }
    }
    // Split off termpost's reference quote: the native send keeps Mail's own.
    let (own, quoted) = match d.meta.quote_start.as_deref().filter(|q| !q.is_empty()).and_then(|q| find_line(body, q)) {
        Some(i) => (&body[..i], body[i..].trim_matches('\n')),
        None => (body, ""),
    };
    o.body = own.trim_matches('\n').to_string();
    o.quoted = quoted.to_string();
    if o.to.is_empty() && o.cc.is_empty() && o.bcc.is_empty() {
        bail!("no recipients");
    }
    Ok(o)
}

/// Byte offset of the line equal to `line` (ignoring surrounding spaces).
fn find_line(text: &str, line: &str) -> Option<usize> {
    let mut off = 0;
    for l in text.split_inclusive('\n') {
        if l.trim() == line.trim() {
            return Some(off);
        }
        off += l.len();
    }
    None
}

pub fn unchanged(d: &Draft) -> bool {
    read_text(&d.path).map(|s| s == d.original).unwrap_or(false)
}
