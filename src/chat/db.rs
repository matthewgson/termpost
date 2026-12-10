//! Reading Messages' database (`~/Library/Messages/chat.db`), read-only.

use super::contacts::{self, Book};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, params_from_iter};
use std::{collections::HashMap, path::PathBuf};

pub fn db_path() -> PathBuf {
    match crate::demo::dir() {
        Some(d) => d.join("Messages/chat.db"),
        None => dirs::home_dir().unwrap_or_default().join("Library/Messages/chat.db"),
    }
}

pub fn open() -> Result<Connection> {
    let p = db_path();
    let c = Connection::open_with_flags(&p, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .with_context(|| format!("opening {}", p.display()))?;
    c.busy_timeout(std::time::Duration::from_millis(500))?;
    c.query_row("SELECT count(*) FROM chat", [], |r| r.get::<_, i64>(0))
        .context("cannot read the Messages database — grant Full Disk Access to your terminal")?;
    Ok(c)
}

pub fn data_version(c: &Connection) -> i64 {
    c.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap_or(0)
}

/// Messages' timestamps: nanoseconds (older databases: seconds) since 2001.
pub fn unix(apple: i64) -> i64 {
    if apple == 0 {
        return 0;
    }
    let secs = if apple.abs() > 100_000_000_000 { apple / 1_000_000_000 } else { apple };
    secs + 978_307_200
}

fn apple(unix: i64) -> i64 {
    (unix - 978_307_200) * 1_000_000_000
}

/// The text of a message stored only as an archived NSAttributedString
/// (`attributedBody`, a "typedstream"): the bytes after the NSString marker.
pub fn decode_body(b: &[u8]) -> Option<String> {
    let i = find(b, b"NSString")? + 8;
    let k = i + b[i..(i + 12).min(b.len())].iter().position(|&x| x == b'+')? + 1;
    let (len, start) = match *b.get(k)? {
        0x81 => (u16::from_le_bytes([*b.get(k + 1)?, *b.get(k + 2)?]) as usize, k + 3),
        0x82 => (u32::from_le_bytes([*b.get(k + 1)?, *b.get(k + 2)?, *b.get(k + 3)?, *b.get(k + 4)?]) as usize, k + 5),
        n => (n as usize, k + 1),
    };
    let bytes = b.get(start..start + len)?;
    Some(String::from_utf8_lossy(bytes).into_owned())
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// A message's text: the plain column, or the decoded attributed body,
/// without the object-replacement characters that stand in for attachments.
fn text_of(text: Option<String>, body: Option<Vec<u8>>) -> String {
    let t = match text.filter(|t| !t.is_empty()) {
        Some(t) => t,
        None => body.as_deref().and_then(decode_body).unwrap_or_default(),
    };
    t.replace('\u{FFFC}', "").trim().to_string()
}

// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Chat {
    /// All chat rows shown as this one conversation (Messages merges an
    /// iMessage and an SMS chat with the same person).
    pub ids: Vec<i64>,
    /// The guid Messages' scripting knows the chat by ("any;-;+1…").
    pub guid: String,
    pub service: String,
    pub group: bool,
    /// What termpost shows as its name.
    pub name: String,
    /// The group's own name, if it was given one.
    pub title: String,
    pub handles: Vec<String>,
    pub last_ts: i64,
    pub last_text: String,
    pub last_from_me: bool,
    pub unread: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Att {
    pub name: String,
    pub path: PathBuf,
    pub mime: String,
    pub size: u64,
    pub sticker: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Reaction {
    pub emoji: String,
    /// who: "" for me, else a handle
    pub from: String,
}

#[derive(Clone, Debug, Default)]
pub struct Msg {
    pub id: i64,
    pub guid: String,
    pub ts: i64,
    pub from_me: bool,
    pub handle: String,
    pub text: String,
    pub atts: Vec<Att>,
    pub reactions: Vec<Reaction>,
    pub edited: bool,
    pub unsent: bool,
    /// The message this one replies to (a thread), by guid.
    pub reply_to: String,
    pub delivered: bool,
    pub read_ts: i64,
    pub failed: bool,
    pub service: String,
    /// A line like "Ada named the conversation …" instead of a bubble.
    pub system: Option<String>,
    /// A link preview, a game, Apple Pay…: the plug-in's name.
    pub balloon: String,
}

impl Msg {
    pub fn is_system(&self) -> bool {
        self.system.is_some()
    }
}

fn has_column(c: &Connection, table: &str, col: &str) -> bool {
    c.prepare(&format!("SELECT {col} FROM {table} LIMIT 0")).is_ok()
}

/// Every conversation with at least one message, newest first.
pub fn chats(c: &Connection, book: &Book) -> Result<Vec<Chat>> {
    let mut handles: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut st = c.prepare("SELECT j.chat_id, h.id FROM chat_handle_join j JOIN handle h ON h.ROWID = j.handle_id")?;
        for r in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?.flatten() {
            let v = handles.entry(r.0).or_default();
            if !v.iter().any(|h| contacts::key(h) == contacts::key(&r.1)) {
                v.push(r.1);
            }
        }
    }
    let mut unread: HashMap<i64, i64> = HashMap::new();
    {
        let mut st = c.prepare(
            "SELECT j.chat_id, count(*) FROM chat_message_join j JOIN message m ON m.ROWID = j.message_id
             WHERE m.is_from_me = 0 AND m.is_read = 0 AND m.item_type = 0 AND coalesce(m.associated_message_type, 0) = 0
               AND coalesce(m.is_spam, 0) = 0 AND (m.text IS NOT NULL OR m.attributedBody IS NOT NULL OR m.cache_has_attachments = 1)
             GROUP BY j.chat_id",
        )?;
        for r in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?.flatten() {
            unread.insert(r.0, r.1);
        }
    }
    // Messages keeps chats it filed as junk out of its list (they are under
    // Filter ▸ Junk there), and can't mark them read from it: so does termpost
    let junk = if has_column(c, "chat", "is_filtered") { "WHERE coalesce(c.is_filtered, 0) != 2" } else { "" };
    let mut st = c.prepare(&format!(
        "SELECT c.ROWID, c.guid, coalesce(c.chat_identifier, ''), coalesce(c.service_name, ''), c.style, coalesce(c.display_name, ''),
                m.date, m.text, m.attributedBody, m.is_from_me, m.cache_has_attachments, coalesce(m.associated_message_type, 0),
                coalesce(m.associated_message_emoji, ''), m.item_type, coalesce(m.date_retracted, 0), coalesce(m.date_edited, 0)
         FROM chat c
         JOIN (SELECT j.chat_id, max(j.message_date) d FROM chat_message_join j JOIN message m ON m.ROWID = j.message_id
               WHERE m.item_type = 0 AND coalesce(m.associated_message_type, 0) NOT BETWEEN 2000 AND 3999
               GROUP BY j.chat_id) l ON l.chat_id = c.ROWID
         JOIN chat_message_join j ON j.chat_id = c.ROWID AND j.message_date = l.d
         JOIN message m ON m.ROWID = j.message_id
         {junk}
         ORDER BY l.d DESC"
    ))?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, Option<String>>(7)?,
            r.get::<_, Option<Vec<u8>>>(8)?,
            r.get::<_, bool>(9)?,
            r.get::<_, bool>(10)?,
            r.get::<_, i64>(11)?,
            r.get::<_, String>(12)?,
            r.get::<_, i64>(13)?,
            r.get::<_, i64>(14)?,
            r.get::<_, i64>(15)?,
        ))
    })?;
    let mut out: Vec<Chat> = Vec::new();
    // 1:1 chats with the same person (iMessage + SMS) become one
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for r in rows.flatten() {
        let (id, guid, ident, service, style, title, date, text, body, from_me, has_att, assoc, emoji, item_type, retracted, edited) = r;
        let no_body = text.as_deref().map(str::is_empty).unwrap_or(true) && body.is_none();
        let group = style == 43;
        let merge_key = if group { format!("g:{guid}") } else { contacts::key(&ident) };
        if let Some(&i) = by_key.get(&merge_key) {
            let ch = &mut out[i];
            if !ch.ids.contains(&id) {
                ch.ids.push(id);
                ch.unread += unread.get(&id).copied().unwrap_or(0);
            }
            continue;
        }
        let hs = handles.get(&id).cloned().unwrap_or_else(|| if group { vec![] } else { vec![ident.clone()] });
        let mut last = text_of(text, body);
        if (2000..4000).contains(&assoc) {
            last = format!("{} reacted", super::tapback_emoji(assoc % 1000 + 2000, &emoji));
            if assoc >= 3000 {
                last = "removed a reaction".into();
            }
        } else if retracted > 0 || (edited > 0 && no_body && !has_att) {
            last = if from_me { "You unsent a message".into() } else { "Unsent a message".into() };
        } else if item_type != 0 {
            last = "…".into();
        } else if last.is_empty() && has_att {
            last = "Attachment".into();
        }
        let name = chat_name(book, group, &title, &hs, &ident);
        by_key.insert(merge_key, out.len());
        out.push(Chat {
            ids: vec![id],
            guid,
            service,
            group,
            name,
            title,
            handles: hs,
            last_ts: unix(date),
            last_text: last.replace('\n', " "),
            last_from_me: from_me,
            unread: unread.get(&id).copied().unwrap_or(0),
        });
    }
    Ok(out)
}

pub fn chat_name(book: &Book, group: bool, title: &str, handles: &[String], ident: &str) -> String {
    if !title.trim().is_empty() {
        return title.trim().to_string();
    }
    if !group {
        return contacts::name_for(book, handles.first().map(String::as_str).unwrap_or(ident));
    }
    let names: Vec<String> = handles.iter().map(|h| contacts::short_for(book, h)).collect();
    match names.len() {
        0 => "Group".into(),
        1 => names[0].clone(),
        n => format!("{} & {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

/// The latest `limit` messages of a chat, oldest first, with their
/// reactions and attachments.
pub fn messages(c: &Connection, chat: &Chat, limit: usize, book: &Book) -> Result<Vec<Msg>> {
    let ids = chat.ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT m.ROWID, m.guid, m.date, m.text, m.attributedBody, m.is_from_me, coalesce(h.id, ''), m.cache_has_attachments,
                m.item_type, coalesce(m.group_action_type, 0), coalesce(m.group_title, ''), coalesce(m.date_edited, 0),
                coalesce(m.date_retracted, 0), coalesce(m.thread_originator_guid, ''), m.is_delivered, coalesce(m.date_read, 0),
                m.error, coalesce(m.service, ''), coalesce(m.balloon_bundle_id, ''), coalesce(oh.id, '')
         FROM chat_message_join j
         JOIN message m ON m.ROWID = j.message_id
         LEFT JOIN handle h ON h.ROWID = m.handle_id
         LEFT JOIN handle oh ON oh.ROWID = m.other_handle
         WHERE j.chat_id IN ({ids}) AND coalesce(m.associated_message_type, 0) NOT BETWEEN 2000 AND 3999
         ORDER BY j.message_date DESC LIMIT {limit}"
    );
    let mut st = c.prepare(&sql)?;
    let mut msgs: Vec<Msg> = st
        .query_map([], |r| {
            let from_me: bool = r.get(5)?;
            let handle: String = r.get(6)?;
            let item_type: i64 = r.get(8)?;
            let action: i64 = r.get(9)?;
            let gtitle: String = r.get(10)?;
            let other: String = r.get(19)?;
            let (raw_text, raw_body): (Option<String>, Option<Vec<u8>>) = (r.get(3)?, r.get(4)?);
            // an unsent message keeps its row, with the text gone and an edit date
            let no_body = raw_text.as_deref().map(str::is_empty).unwrap_or(true) && raw_body.is_none();
            let edited = r.get::<_, i64>(11)? > 0;
            let unsent = r.get::<_, i64>(12)? > 0 || (edited && no_body);
            let text = text_of(raw_text, raw_body);
            let balloon: String = r.get(18)?;
            let system = (item_type != 0).then(|| {
                let who = if from_me { "You".to_string() } else { contacts::short_for(book, &handle) };
                let them = contacts::short_for(book, &other);
                match (item_type, action) {
                    (1, 0) => format!("{who} added {them} to the conversation"),
                    (1, 1) => format!("{who} removed {them} from the conversation"),
                    (2, _) if !gtitle.is_empty() => format!("{who} named the conversation “{gtitle}”"),
                    (2, _) => format!("{who} removed the conversation name"),
                    (3, 0) => format!("{who} left the conversation"),
                    (3, 1) => format!("{who} changed the group photo"),
                    (4, _) => format!("{who} shared their location"),
                    _ if !text.is_empty() => text.clone(),
                    _ => format!("{who} updated the conversation"),
                }
            });
            Ok(Msg {
                id: r.get(0)?,
                guid: r.get(1)?,
                ts: unix(r.get(2)?),
                from_me,
                handle,
                text,
                atts: vec![],
                reactions: vec![],
                edited: edited && !unsent,
                unsent,
                reply_to: r.get(13)?,
                delivered: r.get(14)?,
                read_ts: unix(r.get(15)?),
                failed: r.get::<_, i64>(16)? != 0,
                service: r.get(17)?,
                system,
                balloon: match balloon.as_str() {
                    "" | "com.apple.messages.URLBalloonProvider" => String::new(),
                    b if b.contains("PeerPayment") => "Apple Cash".into(),
                    b if b.contains("gamepigeon") => "Game".into(),
                    b if b.contains("Handwriting") => "Handwriting".into(),
                    b if b.contains("DigitalTouch") => "Digital Touch".into(),
                    b if b.contains("Polls") => "Poll".into(),
                    _ => "Message app item".into(),
                },
            })
        })?
        .flatten()
        .collect();
    msgs.reverse();
    if msgs.is_empty() {
        return Ok(msgs);
    }
    let first_ts = msgs[0].ts;
    let index: HashMap<String, usize> = msgs.iter().enumerate().map(|(i, m)| (m.guid.clone(), i)).collect();

    // reactions, applied in order (a later "removed" cancels an earlier one)
    let sql = format!(
        "SELECT m.is_from_me, coalesce(h.id, ''), m.associated_message_guid, m.associated_message_type, coalesce(m.associated_message_emoji, '')
         FROM chat_message_join j JOIN message m ON m.ROWID = j.message_id LEFT JOIN handle h ON h.ROWID = m.handle_id
         WHERE j.chat_id IN ({ids}) AND m.associated_message_type BETWEEN 2000 AND 3999 AND j.message_date >= ?
         ORDER BY j.message_date"
    );
    let mut st = c.prepare(&sql)?;
    let mut state: Vec<((usize, String), String)> = Vec::new();
    let rows = st.query_map([apple(first_ts - 1)], |r| {
        Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?))
    })?;
    for (me, h, target, kind, emoji) in rows.flatten() {
        let Some(t) = target else { continue };
        let tg = t.rsplit(['/', ':']).next().unwrap_or(&t).to_string();
        let Some(&i) = index.get(&tg) else { continue };
        let who = if me { String::new() } else { h };
        let k = (i, who);
        state.retain(|(kk, _)| *kk != k);
        if kind < 3000 {
            state.push((k, super::tapback_emoji(kind, &emoji)));
        }
    }
    for ((i, from), emoji) in state {
        msgs[i].reactions.push(Reaction { emoji, from });
    }

    // attachments
    let with_att: Vec<i64> = msgs.iter().map(|m| m.id).collect();
    let marks = vec!["?"; with_att.len()].join(",");
    let sql = format!(
        "SELECT j.message_id, a.ROWID, coalesce(a.transfer_name, ''), coalesce(a.filename, ''), coalesce(a.mime_type, ''),
                coalesce(a.total_bytes, 0), coalesce(a.is_sticker, 0), coalesce(a.hide_attachment, 0)
         FROM message_attachment_join j JOIN attachment a ON a.ROWID = j.attachment_id WHERE j.message_id IN ({marks})"
    );
    let by_id: HashMap<i64, usize> = msgs.iter().enumerate().map(|(i, m)| (m.id, i)).collect();
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map(params_from_iter(with_att.iter()), |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, bool>(6)?,
            r.get::<_, bool>(7)?,
        ))
    })?;
    for (mid, _aid, name, file, mime, size, sticker, hide) in rows.flatten() {
        if hide {
            continue;
        }
        let path = match file.strip_prefix("~/") {
            Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
            None => PathBuf::from(&file),
        };
        let name = if name.is_empty() { path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { name };
        if let Some(&i) = by_id.get(&mid) {
            msgs[i].atts.push(Att { name, path, mime, size: size.max(0) as u64, sticker });
        }
    }
    Ok(msgs)
}

/// The text of one message by guid (for "replying to …" lines outside the
/// loaded window).
pub fn text_by_guid(c: &Connection, guid: &str) -> Option<(String, bool, String)> {
    c.query_row(
        "SELECT m.text, m.attributedBody, m.is_from_me, coalesce(h.id, '') FROM message m LEFT JOIN handle h ON h.ROWID = m.handle_id WHERE m.guid = ?",
        [guid],
        |r| Ok((text_of(r.get(0)?, r.get(1)?), r.get::<_, bool>(2)?, r.get::<_, String>(3)?)),
    )
    .ok()
}

/// Everyone the user has texted, for "new message" completion: (handle, last used).
pub fn known_handles(c: &Connection) -> Vec<(String, i64)> {
    let Ok(mut st) = c.prepare(
        "SELECT h.id, max(m.date) FROM handle h JOIN message m ON m.handle_id = h.ROWID GROUP BY h.id ORDER BY 2 DESC",
    ) else {
        return vec![];
    };
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, unix(r.get::<_, i64>(1)?)))).map(|r| r.flatten().collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_typedstream_text() {
        let mut b = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\x85\x92\x84\x84\x84\x08NSString\x01\x94\x84\x01+".to_vec();
        b.push(5);
        b.extend_from_slice("héllo".as_bytes().get(..5).unwrap());
        // "héllo" is six bytes; the length byte says five, so we take "héll"
        assert_eq!(decode_body(&b).unwrap(), "héll");
        let mut long = b"xxNSString\x01\x94\x84\x01+\x81".to_vec();
        let s = "a".repeat(300);
        long.extend_from_slice(&(300u16).to_le_bytes());
        long.extend_from_slice(s.as_bytes());
        assert_eq!(decode_body(&long).unwrap().len(), 300);
    }

    #[test]
    fn apple_dates() {
        assert_eq!(unix(0), 0);
        assert_eq!(unix(1_000_000_000), 1_000_000_000 + 978_307_200);
        assert_eq!(unix(818_522_605_477_607_552), 818_522_605 + 978_307_200);
    }
}
