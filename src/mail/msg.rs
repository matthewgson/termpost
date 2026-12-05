//! Locating and parsing Apple Mail's on-disk `.emlx` files.

use super::db::{Mailbox, mail_root};
use crate::util::wrap;
use mail_parser::{MessageParser, PartKind};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Clone, Debug)]
pub struct Attachment {
    pub name: String,
    pub size: usize,
    pub mime: String,
    pub index: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Parsed {
    pub from: Vec<(String, String)>,
    pub to: Vec<(String, String)>,
    pub cc: Vec<(String, String)>,
    pub reply_to: Vec<(String, String)>,
    pub subject: String,
    pub date: i64,
    pub message_id: String,
    pub text: Option<String>,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
    pub path: Option<PathBuf>,
    pub partial: bool,
}

static STORE_CACHE: Mutex<Option<HashMap<i64, PathBuf>>> = Mutex::new(None);

/// `<V10>/<account>/<a>.mbox/<b>.mbox` for mailbox path "a/b".
fn mbox_dir(mb: &Mailbox) -> PathBuf {
    let mut p = mail_root().join(&mb.account);
    for seg in mb.path.split('/') {
        p.push(format!("{seg}.mbox"));
    }
    p
}

/// The store directory inside an .mbox (a UUID-named folder that holds `Data`).
fn store_dir(mb: &Mailbox) -> Option<PathBuf> {
    if let Some(p) = STORE_CACHE.lock().ok()?.as_ref().and_then(|m| m.get(&mb.id).cloned()) {
        return Some(p);
    }
    let dir = mbox_dir(mb);
    let found = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| p.join("Data").is_dir())?;
    let mut g = STORE_CACHE.lock().ok()?;
    g.get_or_insert_with(HashMap::new).insert(mb.id, found.clone());
    Some(found)
}

/// Mail shards messages by the reversed digits of `id / 1000`:
/// ROWID 103509 lives in `Data/3/0/1/Messages/103509.emlx`.
fn shard(id: i64) -> PathBuf {
    let mut p = PathBuf::from("Data");
    let n = id / 1000;
    if n > 0 {
        for ch in n.to_string().chars().rev() {
            p.push(ch.to_string());
        }
    }
    p.push("Messages");
    p
}

pub fn emlx_path(id: i64, mb: &Mailbox) -> Option<(PathBuf, bool)> {
    let base = store_dir(mb)?.join(shard(id));
    let full = base.join(format!("{id}.emlx"));
    if full.exists() {
        return Some((full, false));
    }
    let partial = base.join(format!("{id}.partial.emlx"));
    if partial.exists() {
        return Some((partial, true));
    }
    None
}

pub fn attachments_dir(id: i64, mb: &Mailbox) -> Option<PathBuf> {
    let p = store_dir(mb)?.join("Data/Attachments").join(id.to_string());
    p.is_dir().then_some(p)
}

/// The RFC 822 payload of an .emlx (first line is the byte count).
fn read_emlx(path: &Path) -> Option<Vec<u8>> {
    let data = std::fs::read(path).ok()?;
    let nl = data.iter().position(|&b| b == b'\n')?;
    let len: usize = std::str::from_utf8(&data[..nl]).ok()?.trim().parse().ok()?;
    let start = nl + 1;
    let end = (start + len).min(data.len());
    Some(data[start..end].to_vec())
}

fn addrs(list: Option<mail_parser::AddressList<'_>>) -> Vec<(String, String)> {
    list.map(|l| l.mailboxes().map(|m| (m.name().unwrap_or("").to_string(), m.address().unwrap_or("").to_string())).collect())
        .unwrap_or_default()
}

pub fn parse_bytes(raw: &[u8]) -> Option<Parsed> {
    let msg = MessageParser::default().parse(raw)?;
    let mut p = Parsed {
        from: addrs(msg.from()),
        to: addrs(msg.to()),
        cc: addrs(msg.cc()),
        reply_to: addrs(msg.reply_to()),
        subject: msg.subject().unwrap_or("").to_string(),
        date: msg.date().map(|d| d.to_timestamp()).unwrap_or(0),
        message_id: msg.message_id().unwrap_or("").to_string(),
        text: msg.body_text(0).map(|c| c.into_owned()).filter(|s| !s.trim().is_empty()),
        html: msg.body_html(0).map(|c| c.into_owned()),
        ..Default::default()
    };
    // mail-parser synthesises text from HTML when there is no text part; prefer
    // our own HTML rendering in that case (better tables/links).
    if p.html.is_some() && msg.text_body().next().map(|part| matches!(part.kind(), PartKind::Html)).unwrap_or(false) {
        p.text = None;
    }
    for (i, a) in msg.attachments().enumerate() {
        let mime = a
            .content_type()
            .map(|ct| format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("")))
            .unwrap_or_default();
        let name = a.attachment_name().map(str::to_string).unwrap_or_else(|| format!("attachment-{}", i + 1));
        // Skip inline images without a filename (signature logos etc.).
        if a.attachment_name().is_none() && mime.starts_with("image/") {
            continue;
        }
        p.attachments.push(Attachment { name, size: a.decoded_len(), mime, index: i });
    }
    Some(p)
}

pub fn load(id: i64, mb: &Mailbox) -> Option<Parsed> {
    let (path, partial) = emlx_path(id, mb)?;
    let raw = read_emlx(&path)?;
    let mut p = parse_bytes(&raw)?;
    p.path = Some(path);
    p.partial = partial;
    Some(p)
}

/// Write an attachment to the cache dir (or find Mail's own copy) and return its path.
pub fn materialize_attachment(id: i64, mb: &Mailbox, att: &Attachment) -> Option<PathBuf> {
    // Mail keeps attachments of partially-downloaded messages separately.
    if let Some(dir) = attachments_dir(id, mb) {
        for e in walk(&dir) {
            if e.file_name().map(|f| f.to_string_lossy() == att.name).unwrap_or(false) {
                return Some(e);
            }
        }
    }
    let (path, _) = emlx_path(id, mb)?;
    let raw = read_emlx(&path)?;
    let msg = MessageParser::default().parse(&raw[..])?;
    let part = msg.attachments().nth(att.index)?;
    let data = part.decoded();
    if data.is_empty() {
        return None;
    }
    let dir = crate::config::cache_dir().join("attachments").join(id.to_string());
    std::fs::create_dir_all(&dir).ok()?;
    let safe: String = att.name.chars().map(|c| if c == '/' || c == ':' { '_' } else { c }).collect();
    let out = dir.join(safe);
    std::fs::write(&out, &*data).ok()?;
    Some(out)
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() { stack.push(p) } else { out.push(p) }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Body rendering

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Text,
    Quote,
    QuoteHeader,
    Signature,
    Link,
    Fold,
}

#[derive(Clone, Debug)]
pub struct BodyLine {
    pub text: String,
    pub kind: LineKind,
}

/// Plain-text body: text/plain if present, otherwise HTML rendered to text.
pub fn body_text(p: &Parsed, width: usize) -> String {
    if let Some(t) = &p.text {
        return t.clone();
    }
    if let Some(h) = &p.html {
        let w = width.clamp(20, 200);
        return html2text::config::plain()
            .link_footnotes(true)
            .no_link_wrapping()
            .string_from_read(h.as_bytes(), w)
            .unwrap_or_else(|_| h.clone());
    }
    String::new()
}

fn is_quote_header(l: &str) -> bool {
    let t = l.trim();
    (t.starts_with("On ") && t.ends_with("wrote:"))
        || t.starts_with("-----Original Message-----")
        || t.starts_with("________________________________")
        || (t.starts_with("From: ") && t.contains('@'))
        || (t.starts_with("보낸 사람:"))
        || (t.ends_with("작성:") && t.contains('@'))
}

/// Normalise, wrap and classify a body. When `fold` is set, everything from
/// the first quote header (or trailing run of `>` lines) is collapsed into a
/// single Fold line, like Apple Mail's "See More from …".
pub fn render_body(text: &str, width: usize, fold: bool) -> Vec<BodyLine> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\u{a0}', " ");
    let raw: Vec<&str> = text.lines().map(|l| l.trim_end()).collect();

    // Find where quoted history begins.
    let mut fold_at = None;
    if fold {
        for (i, l) in raw.iter().enumerate() {
            if is_quote_header(l) && i > 0 {
                fold_at = Some(i);
                break;
            }
        }
        if fold_at.is_none() {
            // trailing block of >-quoted lines
            let mut j = raw.len();
            while j > 0 && (raw[j - 1].starts_with('>') || raw[j - 1].is_empty()) {
                j -= 1;
            }
            if j < raw.len() && raw[j..].iter().filter(|l| l.starts_with('>')).count() > 2 {
                fold_at = Some(j);
            }
        }
    }

    let mut out: Vec<BodyLine> = Vec::new();
    let mut blank_run = 0;
    let mut in_sig = false;
    let end = fold_at.unwrap_or(raw.len());
    for l in &raw[..end] {
        if l.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        if *l == "-- " || *l == "--" {
            in_sig = true;
        }
        let kind = if in_sig {
            LineKind::Signature
        } else if l.starts_with('>') {
            LineKind::Quote
        } else if is_quote_header(l) {
            LineKind::QuoteHeader
        } else if l.trim_start().starts_with('[') && l.contains("http") {
            LineKind::Link
        } else {
            LineKind::Text
        };
        for w in wrap(l, width) {
            out.push(BodyLine { text: w, kind });
        }
    }
    while out.last().map(|l| l.text.trim().is_empty()).unwrap_or(false) {
        out.pop();
    }
    while out.first().map(|l| l.text.trim().is_empty()).unwrap_or(false) {
        out.remove(0);
    }
    if let Some(f) = fold_at {
        let hidden = raw.len() - f;
        out.push(BodyLine { text: String::new(), kind: LineKind::Text });
        out.push(BodyLine { text: format!("··· {hidden} quoted lines hidden  (za to expand)"), kind: LineKind::Fold });
    }
    out
}
