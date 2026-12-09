//! Locating and parsing Apple Mail's on-disk `.emlx` files.

use super::db::{Mailbox, mail_root};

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
    pub bcc: Vec<(String, String)>,
    /// Message-ID this one answers (drafts of replies carry it).
    pub in_reply_to: String,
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
        bcc: addrs(msg.bcc()),
        in_reply_to: msg.in_reply_to().and_then(|l| l.first().map(str::to_string)).unwrap_or_default(),
        subject: msg.subject().unwrap_or("").to_string(),
        date: msg.date().map(|d| d.to_timestamp()).unwrap_or(0),
        message_id: msg.message_id().unwrap_or("").to_string(),
        text: msg.body_text(0).map(|c| c.into_owned()).filter(|s| !s.trim().is_empty()),
        // Mail.app splits a body around inline attachments into several HTML parts.
        html: {
            // (only when there is real HTML: mail-parser makes some from plain text)
            let real = msg.html_body().any(|part| part.is_content_type("text", "html"));
            let parts: Vec<String> = if real { msg.html_bodies().map(|c| c.into_owned()).collect() } else { vec![] };
            (!parts.is_empty()).then(|| parts.join("\n"))
        },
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
        // S/MIME and PGP signatures aren't attachments to the reader.
        if matches!(mime.as_str(), "application/pkcs7-signature" | "application/x-pkcs7-signature" | "application/pgp-signature") {
            continue;
        }
        // Skip inline images without a filename (signature logos etc.), and
        // images the HTML shows in place (`cid:`), as Mail does.
        if mime.starts_with("image/") {
            let shown_inline = a.content_id().map(|cid| cid.trim_matches(['<', '>'])).filter(|c| !c.is_empty()).map(|c| p.html.as_deref().unwrap_or("").contains(&format!("cid:{c}"))).unwrap_or(false);
            if a.attachment_name().is_none() || shown_inline {
                continue;
            }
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
    // Mail keeps big attachments beside the message: size them from there.
    if p.attachments.iter().any(|a| a.size == 0) {
        if let Some(dir) = attachments_dir(id, mb) {
            let files = walk(&dir);
            for a in p.attachments.iter_mut().filter(|a| a.size == 0) {
                if let Some(f) = files.iter().find(|f| f.file_name().map(|n| n.to_string_lossy() == a.name).unwrap_or(false)) {
                    a.size = std::fs::metadata(f).map(|m| m.len() as usize).unwrap_or(0);
                }
            }
        }
    }
    Some(p)
}

static ATT_CACHE: Mutex<Option<HashMap<i64, (i64, String)>>> = Mutex::new(None);

/// Mail's attachments table misses some attachments (sent mail, some
/// Exchange mail); its flag count includes inline images. For rows the flags
/// mark but the table doesn't, count from the message itself (cached).
pub fn fix_attachments(rows: &mut [super::db::MsgRow], boxes: &[Mailbox]) {
    for r in rows.iter_mut().filter(|r| r.att == 0 && (1..=62).contains(&r.att_hint)) {
        let cached = ATT_CACHE.lock().ok().and_then(|g| g.as_ref().and_then(|m| m.get(&r.id).cloned()));
        let (n, name) = match cached {
            Some(v) => v,
            None => {
                let Some(mb) = boxes.iter().find(|b| b.id == r.mailbox) else { continue };
                let v = match load(r.id, mb) {
                    Some(p) => (p.attachments.len() as i64, p.attachments.first().map(|a| a.name.clone()).unwrap_or_default()),
                    // not downloaded: trust the flags
                    None => (r.att_hint, String::new()),
                };
                if let Ok(mut g) = ATT_CACHE.lock() {
                    g.get_or_insert_with(HashMap::new).insert(r.id, v.clone());
                }
                v
            }
        };
        r.att = n;
        r.att_name = name;
    }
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

/// Where attachments are saved: `download_dir` from the config, else ~/Downloads.
pub fn downloads_dir(cfg: &crate::config::Config) -> PathBuf {
    if let Some(d) = crate::demo::dir() {
        return d.join("Downloads");
    }
    let home = dirs::home_dir().unwrap_or_default();
    cfg.download_dir
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .map(|d| match d.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(d),
        })
        .or_else(dirs::download_dir)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"))
}

/// Copy an attachment into `dir` without overwriting: `a.pdf`, `a (1).pdf`, …
pub fn save_attachment(id: i64, mb: &Mailbox, att: &Attachment, dir: &Path) -> anyhow::Result<PathBuf> {
    let src = materialize_attachment(id, mb, att).ok_or_else(|| anyhow::anyhow!("{} isn't downloaded yet; O opens the message in Mail", att.name))?;
    std::fs::create_dir_all(dir)?;
    let out = free_path(dir, &att.name, Some(&src));
    if !out.exists() {
        std::fs::copy(&src, &out)?;
    }
    Ok(out)
}

/// A path in `dir` for `name` that is free (`a (1).pdf`, …), or that already
/// holds the same bytes as `same`.
pub fn free_path(dir: &Path, name: &str, same: Option<&Path>) -> PathBuf {
    let safe: String = name.chars().map(|c| if c == '/' || c == ':' { '_' } else { c }).collect();
    let safe = if safe.trim().is_empty() || safe.starts_with('.') { format!("attachment{safe}") } else { safe };
    let (stem, ext) = match safe.rfind('.') {
        Some(i) if i > 0 => (&safe[..i], &safe[i..]),
        _ => (safe.as_str(), ""),
    };
    let mut out = dir.join(&safe);
    let mut n = 1;
    while out.exists() {
        if let Some(src) = same {
            if std::fs::metadata(&out).map(|m| m.len()).ok() == std::fs::metadata(src).map(|m| m.len()).ok() && std::fs::read(&out).ok() == std::fs::read(src).ok() {
                return out;
            }
        }
        out = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    out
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
    /// Links on this line: byte ranges of `text` and an index into the body's urls.
    pub links: Vec<LinkSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    pub start: usize,
    pub end: usize,
    pub url: usize,
}

/// A message body as lines of text with their links, before wrapping.
#[derive(Clone, Debug, Default)]
pub struct RichBody {
    pub lines: Vec<(String, Vec<LinkSpan>)>,
    pub urls: Vec<String>,
}

/// The reader's view of a body: wrapped, classified lines and their links.
#[derive(Clone, Debug, Default)]
pub struct Rendered {
    pub lines: Vec<BodyLine>,
    pub urls: Vec<String>,
}

impl RichBody {
    fn url_index(&mut self, url: &str) -> usize {
        match self.urls.iter().position(|u| u == url) {
            Some(i) => i,
            None => {
                self.urls.push(url.to_string());
                self.urls.len() - 1
            }
        }
    }

    /// Add a line of plain text, finding the links in it.
    fn push_plain(&mut self, line: &str) {
        let mut text = String::new();
        let mut links = Vec::new();
        self.add_text(line, &mut text, &mut links);
        self.lines.push((text, links));
    }

    /// Append `piece` to `out`, turning the bare URLs in it into links shown
    /// short (`github.com/foo/bar`, not `https://…`); `<URL>` loses its brackets.
    fn add_text(&mut self, piece: &str, out: &mut String, links: &mut Vec<LinkSpan>) {
        let mut pos = 0;
        for (s, e) in crate::util::find_urls(piece) {
            let u = &piece[s..e];
            let bracketed = piece[..s].ends_with('<') && piece[e..].starts_with('>');
            let (s0, e0) = if bracketed { (s - 1, e + 1) } else { (s, e) };
            if s0 < pos {
                continue;
            }
            out.push_str(&piece[pos..s0]);
            let url = if u.to_ascii_lowercase().starts_with("www.") { format!("http://{u}") } else { u.to_string() };
            let start = out.len();
            out.push_str(&short_url(u));
            links.push(LinkSpan { start, end: out.len(), url: self.url_index(&url) });
            pos = e0;
        }
        out.push_str(&piece[pos..]);
    }
}

/// A URL as link text: the real target without scheme or `www.`, cut short.
pub fn short_url(u: &str) -> String {
    if u.to_ascii_lowercase().starts_with("mailto:") {
        return crate::util::percent_decode(u[7..].split('?').next().unwrap_or(""), false);
    }
    let d = crate::util::link_display(u);
    if d.chars().count() > 48 { format!("{}…", d.chars().take(45).collect::<String>()) } else { d }
}

/// Whole of `s` is one URL (link text that just repeats its address).
fn is_bare_url(s: &str) -> bool {
    let t = s.trim();
    let l = t.to_ascii_lowercase();
    if l.starts_with("https://") || l.starts_with("http://") {
        return true;
    }
    matches!(crate::util::find_urls(t).as_slice(), [(0, e)] if *e == t.len())
}

fn clean_line(l: &str) -> String {
    l.chars()
        .filter(|c| !matches!(c, '\r' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{034f}' | '\u{ad}'))
        .map(|c| if c == '\u{a0}' { ' ' } else { c })
        .collect()
}

/// Links worth following from the reader.
fn followable(url: &str) -> bool {
    let l = url.trim().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
}

/// The body for the reader: text/plain with the links found in it, or the
/// HTML rendered with its real links (link text highlighted, no footnotes,
/// no layout-table borders).
pub fn body_rich(p: &Parsed, width: usize) -> RichBody {
    let mut b = RichBody::default();
    // The HTML part when there is one: the text/plain alternative spells
    // links out as `text <https://…>`.
    let unwrapped = p.html.as_deref().and_then(unwrap_script_quote);
    let html = unwrapped.as_ref().or(p.html.as_ref()).filter(|h| !h.trim().is_empty());
    let Some(h) = html else {
        let text = p.text.clone().unwrap_or_default().replace("\r\n", "\n");
        for l in text.split('\n') {
            b.push_plain(&clean_line(l));
        }
        return b;
    };
    let w = width.clamp(20, 200);
    let Ok(lines) = html2text::config::rich().use_doc_css().no_table_borders().allow_width_overflow().lines_from_read(h.as_bytes(), w) else {
        for l in body_text(p, width).split('\n') {
            b.push_plain(&clean_line(l));
        }
        return b;
    };
    for tl in lines {
        let mut text = String::new();
        let mut links: Vec<LinkSpan> = Vec::new();
        for ts in tl.tagged_strings() {
            let mut piece = clean_line(&ts.s);
            let link = ts.tag.iter().find_map(|a| match a {
                html2text::render::RichAnnotation::Link(u) if followable(u) => Some(u.trim().to_string()),
                _ => None,
            });
            if link.is_some() && is_bare_url(&piece) {
                let lead = &piece[..piece.len() - piece.trim_start().len()];
                let trail = &piece[piece.trim_end().len()..];
                piece = format!("{lead}{}{trail}", short_url(&piece.trim().replace(' ', "")));
            }
            let start = text.len();
            if link.is_some() {
                text.push_str(&piece);
            }
            match link {
                Some(u) => {
                    let idx = b.url_index(&u);
                    // keep leading/trailing spaces of the piece out of the link
                    let s = start + (piece.len() - piece.trim_start().len());
                    let e = start + piece.trim_end().len();
                    if e <= s {
                        continue;
                    }
                    match links.last_mut() {
                        Some(last) if last.url == idx && text[last.end..s].trim().is_empty() => last.end = e,
                        _ => links.push(LinkSpan { start: s, end: e, url: idx }),
                    }
                }
                None => b.add_text(&piece, &mut text, &mut links),
            }
        }
        b.lines.push((text, links));
    }
    b
}

/// Plain-text body: text/plain if present, otherwise HTML rendered to text.
pub fn body_text(p: &Parsed, width: usize) -> String {
    // Text that scripts put into Mail (termpost's own fallback sends, other
    // automation) is wrapped in a "cite" blockquote, so Mail's text/plain part
    // quotes every line. Render the HTML without that wrapper instead.
    let unwrapped = p.html.as_deref().and_then(unwrap_script_quote);
    if let (Some(t), None) = (&p.text, &unwrapped) {
        return t.clone();
    }
    if let Some(h) = unwrapped.as_ref().or(p.html.as_ref()) {
        let w = width.clamp(20, 200);
        return html2text::config::plain()
            .link_footnotes(true)
            .no_link_wrapping()
            .string_from_read(h.as_bytes(), w)
            .unwrap_or_else(|_| h.clone());
    }
    String::new()
}

/// Remove the `Apple-Mail-URLShareWrapperClass` blockquote Mail.app puts
/// around scripted message text. None when the HTML has no such wrapper.
pub fn unwrap_script_quote(h: &str) -> Option<String> {
    let w = h.find("Apple-Mail-URLShareWrapperClass")?;
    let open = h[w..].find("<blockquote")? + w;
    let open_end = h[open..].find('>')? + open + 1;
    let (mut depth, mut pos) = (1usize, open_end);
    while depth > 0 {
        let next_open = h[pos..].find("<blockquote").map(|i| i + pos);
        let next_close = h[pos..].find("</blockquote>").map(|i| i + pos)?;
        match next_open {
            Some(o) if o < next_close => {
                depth += 1;
                pos = o + 11;
            }
            _ => {
                depth -= 1;
                pos = next_close + 13;
            }
        }
    }
    let close = pos - 13;
    // Scripted text arrives as one zero-margin <p> per line; keep it compact.
    let inner = h[open_end..close].replace("<p style=\"margin: 0.0px 0.0px 0.0px 0.0px\">", "<div>").replace("</p>", "</div>");
    Some(format!("{}{}{}", &h[..open], inner, &h[pos..]))
}

/// Unwrapped, undecorated text for editing (resuming a Mail.app draft).
pub fn editable_text(p: &Parsed) -> String {
    let unwrapped = p.html.as_deref().and_then(unwrap_script_quote);
    if let (Some(t), None) = (&p.text, &unwrapped) {
        return t.replace("\r\n", "\n");
    }
    match unwrapped.as_ref().or(p.html.as_ref()) {
        Some(h) => {
            let h = flatten_links(h);
            html2text::config::plain_no_decorate()
                .link_footnotes(false)
                .no_link_wrapping()
                .string_from_read(h.as_bytes(), 10_000)
                .unwrap_or_else(|_| h.clone())
        }
        None => String::new(),
    }
}

/// `<a href="mailto:x@y">x@y</a>` → `x@y`; `<a href="U">text</a>` → `text <U>`,
/// so links survive as plain text you can edit (Mail re-links them on send).
fn flatten_links(h: &str) -> String {
    let lower = h.to_ascii_lowercase();
    let mut out = String::with_capacity(h.len());
    let mut pos = 0;
    while let Some(i) = lower[pos..].find("<a ").map(|i| i + pos) {
        let Some(gt) = lower[i..].find('>').map(|x| x + i) else { break };
        let Some(close) = lower[gt..].find("</a>").map(|x| x + gt) else { break };
        let tag = &h[i..gt];
        let href = tag
            .find("href=")
            .map(|k| {
                let rest = &tag[k + 5..];
                let q = rest.chars().next().unwrap_or('"');
                if q == '"' || q == '\'' { rest[1..].split(q).next().unwrap_or("") } else { rest.split([' ', '>']).next().unwrap_or("") }
            })
            .unwrap_or("")
            .replace("&amp;", "&");
        let inner = &h[gt + 1..close];
        let inner_text: String = {
            let mut t = String::new();
            let mut in_tag = false;
            for c in inner.chars() {
                match c {
                    '<' => in_tag = true,
                    '>' => in_tag = false,
                    c if !in_tag => t.push(c),
                    _ => {}
                }
            }
            t.trim().to_string()
        };
        let target = href.trim_start_matches("mailto:");
        out.push_str(&h[pos..i]);
        out.push_str(inner);
        if !href.is_empty() && !target.eq_ignore_ascii_case(&inner_text) && !inner_text.contains(target) {
            out.push_str(&format!(" &lt;{target}&gt;"));
        }
        pos = close + 4;
    }
    out.push_str(&h[pos..]);
    out
}

pub fn is_quote_header(l: &str) -> bool {
    let t = l.trim();
    (t.starts_with("On ") && t.ends_with("wrote:"))
        || t.starts_with("Begin forwarded message:")
        || t.starts_with("---------- Forwarded message")
        || t.starts_with("-----Original Message-----")
        || t.starts_with("________________________________")
        || (t.starts_with("From: ") && t.contains('@'))
        || (t.starts_with("보낸 사람:"))
        || (t.ends_with("작성:") && t.contains('@'))
}

/// Normalise, wrap and classify a body. When `fold` is set, everything from
/// the first quote header (or trailing run of `>` lines) is collapsed into a
/// single Fold line, like Apple Mail's "See More from …".
pub fn render_body(body: &RichBody, width: usize, fold: bool) -> Rendered {
    let raw: Vec<(&str, &[LinkSpan])> = body.lines.iter().map(|(l, k)| (l.trim_end(), k.as_slice())).collect();

    // Find where quoted history begins.
    let mut fold_at = None;
    if fold {
        for (i, (l, _)) in raw.iter().enumerate() {
            // `> On … wrote:` too: in HTML mail the header sits inside the blockquote.
            let bare = l.trim_start_matches(|c: char| c == '>' || c == ' ');
            // Outlook's HTML header block: `From: Name` then `Sent:`/`Date:`.
            let outlook = l.starts_with("From:") && raw[i + 1..].iter().take(4).any(|(n, _)| n.starts_with("Sent:") || n.starts_with("Date:"));
            // `On … <addr>` / `wrote:` wrapped onto two lines
            let wrapped = bare.starts_with("On ") && raw.get(i + 1).map(|(n, _)| is_quote_header(&format!("{bare} {}", n.trim_start_matches(|c: char| c == '>' || c == ' ')))).unwrap_or(false);
            if i > 0 && (is_quote_header(l) || (l.starts_with('>') && is_quote_header(bare)) || outlook || wrapped) {
                fold_at = Some(i);
                break;
            }
        }
        if fold_at.is_none() {
            // trailing block of >-quoted lines
            let mut j = raw.len();
            while j > 0 && (raw[j - 1].0.starts_with('>') || raw[j - 1].0.is_empty()) {
                j -= 1;
            }
            if j < raw.len() && raw[j..].iter().filter(|(l, _)| l.starts_with('>')).count() > 2 {
                fold_at = Some(j);
            }
        }
    }

    let mut out: Vec<BodyLine> = Vec::new();
    let mut blank_run = 0;
    let mut in_sig = false;
    let end = fold_at.unwrap_or(raw.len());
    for (l, spans) in &raw[..end] {
        let l = *l;
        if l.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        if l == "-- " || l == "--" {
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
        let (indent, ranges) = crate::util::wrap_ranges(l, width);
        for (s, e, ind) in ranges {
            let off = if ind { indent.len() } else { 0 };
            let text = format!("{}{}", if ind { indent.as_str() } else { "" }, &l[s..e]);
            let links = spans
                .iter()
                .filter_map(|k| {
                    let (a, b) = (k.start.max(s), k.end.min(e));
                    (a < b).then(|| LinkSpan { start: a - s + off, end: b - s + off, url: k.url })
                })
                .collect();
            out.push(BodyLine { text, kind, links });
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
        out.push(BodyLine { text: String::new(), kind: LineKind::Text, links: vec![] });
        out.push(BodyLine { text: format!("··· {hidden} quoted lines hidden  (za to expand)"), kind: LineKind::Fold, links: vec![] });
    }
    Rendered { lines: out, urls: body.urls.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rich(text: Option<&str>, html: Option<&str>) -> RichBody {
        let p = Parsed { text: text.map(str::to_string), html: html.map(str::to_string), ..Default::default() };
        body_rich(&p, 80)
    }

    fn shown(b: &RichBody) -> Vec<(String, String)> {
        b.lines.iter().flat_map(|(t, ls)| ls.iter().map(|k| (t[k.start..k.end].to_string(), b.urls[k.url].clone()))).collect()
    }

    #[test]
    fn html_wins_over_text_alternative() {
        let b = rich(Some("Sign in <https://x.example/a?b=1>"), Some("<p><a href=\"https://x.example/a?b=1\">Sign in</a></p>"));
        assert_eq!(shown(&b), vec![("Sign in".into(), "https://x.example/a?b=1".into())]);
    }

    #[test]
    fn bare_urls_are_shortened() {
        let b = rich(Some("Page: <https://www.github.com/nflverse/nfldata/> and https://example.org/x."), None);
        assert_eq!(b.lines[0].0, "Page: github.com/nflverse/nfldata and example.org/x.");
        assert_eq!(shown(&b)[0], ("github.com/nflverse/nfldata".into(), "https://www.github.com/nflverse/nfldata/".into()));
        let b = rich(None, Some("<a href=\"https://forms.gle/abc\">https://forms.gle/abc</a>"));
        assert_eq!(shown(&b), vec![("forms.gle/abc".into(), "https://forms.gle/abc".into())]);
    }

    #[test]
    fn hidden_preheader_is_dropped() {
        let b = rich(None, Some("<div style=\"display:none\">preview &#8204; &#8204;</div><p>Hello</p>"));
        let text: Vec<&str> = b.lines.iter().map(|l| l.0.as_str()).filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(text, vec!["Hello"]);
    }
}
