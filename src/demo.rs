//! `termpost demo`: a self-contained sandbox with made-up mail and events.
//!
//! It builds a small copy of Apple Mail's on-disk layout (an "Envelope
//! Index" SQLite database plus `.emlx` files) in a temporary folder and
//! points termpost at it, so every screen runs through the same code as
//! real use. Mail.app and Calendar.app are never touched: actions write to
//! the sandbox database, and a stand-in for the EventKit helper
//! (`termpost __demo-cal`) serves the calendar from a JSON file.
//!
//! Used for screenshots and recordings, and to try termpost without
//! granting it any access.

use crate::mail::actions::{Account, MsgRef, OutKind, Outgoing};
use anyhow::{Context, Result};
use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone, Timelike, Weekday};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
};

const ENV: &str = "TERMPOST_DEMO";

/// The sandbox folder when running in demo mode.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os(ENV).map(PathBuf::from).filter(|p| p.is_dir())
}

pub fn active() -> bool {
    dir().is_some()
}

pub fn mail_root() -> Option<PathBuf> {
    dir().map(|d| d.join("Mail/V10"))
}

/// Build a fresh sandbox and switch this process (and its children) to it.
pub fn enter() -> Result<PathBuf> {
    let d = std::env::temp_dir().join("termpost-demo");
    if d.join(".termpost-demo").exists() {
        std::fs::remove_dir_all(&d).ok();
    }
    std::fs::create_dir_all(&d)?;
    std::fs::write(d.join(".termpost-demo"), "sandbox for `termpost demo`; safe to delete\n")?;
    build(&d).context("building the demo mailbox")?;
    // SAFETY: called at startup, before any other thread exists.
    unsafe { std::env::set_var(ENV, &d) };
    Ok(d)
}

// ---------------------------------------------------------------------------
// People and accounts

const ME: (&str, &str) = ("Alex Kim", "alex.kim@example.edu");
const ME_HOME: (&str, &str) = ("Alex Kim", "alexkim@example.com");
const WORK: &str = "4F9C2A10-7B3E-4D21-9A6C-1E2D3C4B5A60";
const HOME: &str = "8D0E6B52-1C4F-4A39-B7E2-6F5A4B3C2D10";

const PRIYA: (&str, &str) = ("Priya Raman", "priya.raman@example.edu");
const JORDAN: (&str, &str) = ("Jordan Lee", "jordan.lee@example.edu");
const DEPT: (&str, &str) = ("Department Office", "econ-office@example.edu");
const SAM: (&str, &str) = ("Sam Ortiz", "sortiz@students.example.edu");
const LIB: (&str, &str) = ("University Library", "library@example.edu");
const CHAIRS: (&str, &str) = ("CAE 2027 Program Chairs", "chairs@cae2027.example.org");
const CI: (&str, &str) = ("Build Bot", "ci@example.dev");
const MAYA: (&str, &str) = ("Maya Chen", "maya.chen@example.edu");
const EDITOR: (&str, &str) = ("Dr. Elena Rossi", "editor@journal.example.org");
const DANIEL: (&str, &str) = ("Daniel Park", "dpark@example.edu");
const MOM: (&str, &str) = ("Helen Kim", "helen.kim@example.com");
const SHOP: (&str, &str) = ("Corner Bookshop", "orders@cornerbooks.example.com");
const CHRIS: (&str, &str) = ("Chris Novak", "chris.novak@example.com");
const CU: (&str, &str) = ("Lakeside Credit Union", "statements@lakeside-cu.example.com");
const TRAVEL: (&str, &str) = ("Trip Desk", "itinerary@tripdesk.example.com");

pub fn accounts() -> Vec<Account> {
    vec![
        Account { id: WORK.into(), name: "Work".into(), full_name: ME.0.into(), emails: vec![ME.1.into()] },
        Account { id: HOME.into(), name: "Personal".into(), full_name: ME_HOME.0.into(), emails: vec![ME_HOME.1.into()] },
    ]
}

// ---------------------------------------------------------------------------
// Mail

const BOXES: [&str; 6] = ["Inbox", "Drafts", "Sent", "Archive", "Junk", "Trash"];

struct Msg {
    acct: &'static str,
    mbox: &'static str,
    from: (String, String),
    to: Vec<(String, String)>,
    cc: Vec<(String, String)>,
    subject: String,
    body: String,
    at: i64,
    read: bool,
    flagged: bool,
    answered: bool,
    conv: i64,
    msgid: String,
    in_reply_to: Option<String>,
    attach: Vec<(String, usize)>,
    /// An HTML body; `body` then only feeds the list preview.
    html: Option<String>,
}

fn p(x: (&str, &str)) -> (String, String) {
    (x.0.to_string(), x.1.to_string())
}

fn conn(root: &Path) -> Result<Connection> {
    let c = Connection::open(root.join("Mail/V10/MailData/Envelope Index"))?;
    c.busy_timeout(std::time::Duration::from_millis(2000))?;
    Ok(c)
}

fn build(d: &Path) -> Result<()> {
    std::fs::create_dir_all(d.join("Mail/V10/MailData"))?;
    let c = conn(d)?;
    c.execute_batch(
        "CREATE TABLE mailboxes (ROWID INTEGER PRIMARY KEY, url TEXT, total_count INTEGER DEFAULT 0, unread_count INTEGER DEFAULT 0, source INTEGER);
         CREATE TABLE addresses (ROWID INTEGER PRIMARY KEY, address TEXT, comment TEXT, UNIQUE(address, comment));
         CREATE TABLE subjects (ROWID INTEGER PRIMARY KEY, subject TEXT UNIQUE);
         CREATE TABLE summaries (ROWID INTEGER PRIMARY KEY, summary TEXT);
         CREATE TABLE message_global_data (ROWID INTEGER PRIMARY KEY, message_id_header TEXT);
         CREATE TABLE messages (ROWID INTEGER PRIMARY KEY, message_id INTEGER, global_message_id INTEGER, mailbox INTEGER,
             sender INTEGER, subject_prefix TEXT, subject INTEGER, summary INTEGER, date_sent INTEGER, date_received INTEGER,
             read INTEGER DEFAULT 0, flagged INTEGER DEFAULT 0, flags INTEGER DEFAULT 0, deleted INTEGER DEFAULT 0,
             conversation_id INTEGER DEFAULT 0);
         CREATE TABLE recipients (ROWID INTEGER PRIMARY KEY, message INTEGER, address INTEGER, type INTEGER, position INTEGER);
         CREATE TABLE attachments (ROWID INTEGER PRIMARY KEY, message INTEGER, name TEXT);
         CREATE TABLE labels (message_id INTEGER, mailbox_id INTEGER);",
    )?;
    for (acct, scheme) in [(WORK, "ews"), (HOME, "imap")] {
        for b in BOXES {
            c.execute("INSERT INTO mailboxes (url) VALUES (?)", [format!("{scheme}://{acct}/{b}")])?;
        }
    }
    for m in messages() {
        insert(&c, d, &m)?;
    }
    refresh_counts(&c)?;
    std::fs::write(d.join("cal.json"), serde_json::to_vec(&events())?)?;
    // termpost's own folders and settings live in the sandbox too.
    for sub in ["data", "cache", "config"] {
        std::fs::create_dir_all(d.join(sub))?;
    }
    std::fs::write(d.join("cache/accounts.json"), serde_json::to_vec(&accounts())?)?;
    build_messages(d).context("building the demo Messages")?;
    let theme = std::env::var("TERMPOST_DEMO_THEME").unwrap_or_else(|_| "gruvbox".into());
    std::fs::write(
        d.join("config/config.toml"),
        format!("# termpost demo sandbox\ntheme = \"{theme}\"\nsend_delay = 6\nweek_start = \"sunday\"\nday_start_hour = 8\n"),
    )?;
    Ok(())
}

fn refresh_counts(c: &Connection) -> Result<()> {
    c.execute_batch(
        "UPDATE mailboxes SET
           total_count = (SELECT count(*) FROM messages m WHERE m.mailbox = mailboxes.ROWID AND m.deleted = 0),
           unread_count = (SELECT count(*) FROM messages m WHERE m.mailbox = mailboxes.ROWID AND m.deleted = 0 AND m.read = 0);",
    )?;
    Ok(())
}

fn mailbox_id(c: &Connection, acct: &str, name: &str) -> Result<i64> {
    Ok(c.query_row("SELECT ROWID FROM mailboxes WHERE url LIKE ?", [format!("%://{acct}/{name}")], |r| r.get(0))?)
}

fn address(c: &Connection, a: &(String, String)) -> Result<i64> {
    c.execute("INSERT OR IGNORE INTO addresses (address, comment) VALUES (?, ?)", params![a.1, a.0])?;
    Ok(c.query_row("SELECT ROWID FROM addresses WHERE address = ? AND comment = ?", params![a.1, a.0], |r| r.get(0))?)
}

fn hash(s: &str) -> i64 {
    (s.bytes().fold(1469598103934665603u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211)) >> 2) as i64
}

fn preview(body: &str) -> String {
    body.lines()
        .take_while(|l| !(l.starts_with("On ") && l.trim_end().ends_with("wrote:")) && !l.starts_with('>') && l.trim() != "--")
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(220)
        .collect()
}

fn fmt_addr(a: &(String, String)) -> String {
    if a.0.is_empty() { a.1.clone() } else { format!("{} <{}>", a.0, a.1) }
}

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for (i, ch) in data.chunks(3).enumerate() {
        if i > 0 && i % 19 == 0 {
            out.push_str("\n");
        }
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= ch.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A small, valid PDF padded to roughly `size` bytes.
fn pdf(title: &str, size: usize) -> Vec<u8> {
    let stream = format!("BT /F1 18 Tf 72 720 Td ({title}) Tj ET");
    let mut s = format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
         3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n\
         4 0 obj<</Length {}>>stream\n{stream}\nendstream endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n",
        stream.len()
    );
    while s.len() < size {
        s.push_str("% termpost demo attachment ........................................................\n");
    }
    s.push_str("trailer<</Root 1 0 R>>\n%%EOF\n");
    s.into_bytes()
}

fn rfc822(m: &Msg) -> Vec<u8> {
    let date = Local.timestamp_opt(m.at, 0).single().unwrap_or_else(Local::now).to_rfc2822();
    let list = |v: &[(String, String)]| v.iter().map(fmt_addr).collect::<Vec<_>>().join(", ");
    let mut h = format!("From: {}\nTo: {}\n", fmt_addr(&m.from), list(&m.to));
    if !m.cc.is_empty() {
        h.push_str(&format!("Cc: {}\n", list(&m.cc)));
    }
    h.push_str(&format!("Subject: {}\nDate: {date}\nMessage-ID: {}\n", m.subject, m.msgid));
    if let Some(r) = &m.in_reply_to {
        h.push_str(&format!("In-Reply-To: {r}\nReferences: {r}\n"));
    }
    h.push_str("MIME-Version: 1.0\n");
    let body = &m.body;
    if let Some(html) = &m.html {
        // HTML only, like most notification mail (`body` is just the preview)
        h.push_str(&format!("Content-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n{html}\n"));
    } else if m.attach.is_empty() {
        h.push_str(&format!("Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n{body}\n"));
    } else {
        let b = "termpost-demo-boundary";
        h.push_str(&format!("Content-Type: multipart/mixed; boundary=\"{b}\"\n\n"));
        h.push_str(&format!("--{b}\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n{body}\n"));
        for (name, size) in &m.attach {
            let title = name.trim_end_matches(".pdf");
            h.push_str(&format!(
                "--{b}\nContent-Type: application/pdf; name=\"{name}\"\nContent-Disposition: attachment; filename=\"{name}\"\n\
                 Content-Transfer-Encoding: base64\n\n{}\n",
                b64(&pdf(title, *size))
            ));
        }
        h.push_str(&format!("--{b}--\n"));
    }
    h.into_bytes()
}

fn insert(c: &Connection, root: &Path, m: &Msg) -> Result<i64> {
    let mbox = mailbox_id(c, m.acct, m.mbox)?;
    let sender = address(c, &m.from)?;
    c.execute("INSERT OR IGNORE INTO subjects (subject) VALUES (?)", [&m.subject])?;
    let subject: i64 = c.query_row("SELECT ROWID FROM subjects WHERE subject = ?", [&m.subject], |r| r.get(0))?;
    c.execute("INSERT INTO summaries (summary) VALUES (?)", [preview(&m.body)])?;
    let summary = c.last_insert_rowid();
    c.execute("INSERT INTO message_global_data (message_id_header) VALUES (?)", [&m.msgid])?;
    let global = c.last_insert_rowid();
    let flags = if m.answered { 1 << 2 } else { 0 };
    c.execute(
        "INSERT INTO messages (message_id, global_message_id, mailbox, sender, subject_prefix, subject, summary, date_sent,
            date_received, read, flagged, flags, deleted, conversation_id) VALUES (?, ?, ?, ?, '', ?, ?, ?, ?, ?, ?, ?, 0, ?)",
        params![hash(&m.msgid), global, mbox, sender, subject, summary, m.at, m.at, m.read as i64, m.flagged as i64, flags, m.conv],
    )?;
    let id = c.last_insert_rowid();
    for (ty, list) in [(0, &m.to), (1, &m.cc)] {
        for (pos, a) in list.iter().enumerate() {
            let aid = address(c, a)?;
            c.execute("INSERT INTO recipients (message, address, type, position) VALUES (?, ?, ?, ?)", params![id, aid, ty, pos as i64])?;
        }
    }
    for (name, _) in &m.attach {
        c.execute("INSERT INTO attachments (message, name) VALUES (?, ?)", params![id, name])?;
    }
    // <V10>/<account>/<box>.mbox/<store>/Data/Messages/<id>.emlx (ids < 1000)
    let dir = root.join("Mail/V10").join(m.acct).join(format!("{}.mbox", m.mbox)).join("DEMO-STORE/Data/Messages");
    std::fs::create_dir_all(&dir)?;
    let raw = rfc822(m);
    let mut f = std::fs::File::create(dir.join(format!("{id}.emlx")))?;
    write!(f, "{}\n", raw.len())?;
    f.write_all(&raw)?;
    f.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict/></plist>\n")?;
    Ok(id)
}

/// Unix time `days` ago at hh:mm local time (today: clamped to the past).
fn at(days: i64, hh: u32, mm: u32) -> i64 {
    let now = Local::now();
    let d = now.date_naive() - Duration::days(days);
    if days == 0 && now.hour() < 11 {
        // Too early for "this morning" times: keep the order, end 10 min ago.
        return now.timestamp() - 60 * (660 - (hh * 60 + mm) as i64 + 10);
    }
    Local.from_local_datetime(&d.and_hms_opt(hh, mm, 0).unwrap()).single().map(|x| x.timestamp()).unwrap_or(0)
}

/// The Monday the (made-up) conference trip starts: the week after next.
fn trip_monday() -> NaiveDate {
    let today = Local::now().date_naive();
    today - Duration::days(today.weekday().num_days_from_sunday() as i64) + Duration::days(15)
}

fn quote(text: &str) -> String {
    text.lines().map(|l| if l.starts_with('>') { format!(">{l}") } else if l.is_empty() { ">".into() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n")
}

fn wrote(ts: i64, who: (&str, &str)) -> String {
    let d = Local.timestamp_opt(ts, 0).single().unwrap_or_else(Local::now);
    format!("On {}, {} <{}> wrote:", d.format("%a, %b %-d, %Y at %-I:%M %p"), who.0, who.1)
}

fn messages() -> Vec<Msg> {
    let mut v: Vec<Msg> = Vec::new();
    let mut n = 0;
    let mut mk = |acct: &'static str, mbox: &'static str, from: (&str, &str), to: Vec<(&str, &str)>, subject: &str, body: String, at: i64| {
        n += 1;
        Msg {
            acct,
            mbox,
            from: p(from),
            to: to.into_iter().map(p).collect(),
            cc: vec![],
            subject: subject.into(),
            body,
            at,
            read: true,
            flagged: false,
            answered: false,
            conv: 1000 + n,
            msgid: format!("<demo-{n}-{}@example.edu>", hash(subject).rem_euclid(1_000_000)),
            in_reply_to: None,
            attach: vec![],
            html: None,
        }
    };

    // --- A conversation with nested quotes (Priya ↔ Alex) -------------------
    let t1 = at(2, 16, 12);
    let b1 = "Hi Alex,\n\nAttached is draft 2 of the methods section. Main changes:\n\n- the sample now starts in 2009, so the panel is balanced\n- standard errors are clustered by county instead of by state\n- I moved the event-study figure up front\n\nThe robustness checks are still in the main text. Happy to move them if you think it reads better.\n\nBest,\nPriya";
    let mut m1 = mk(WORK, "Inbox", PRIYA, vec![ME], "Methods section — draft 2", b1.into(), t1);
    m1.attach = vec![("methods-draft2.pdf".into(), 186_000)];
    m1.answered = true;
    let conv = m1.conv;
    let id1 = m1.msgid.clone();
    let t2 = at(1, 9, 34);
    let b2 = format!(
        "Thanks Priya, this reads much better.\n\nTwo small things:\n\n1. Table 2 still says \"state-clustered\" in the notes.\n2. Could we say in one sentence why 2009 is the right start year?\n\nAnd yes, let's move the robustness checks to the appendix.\n\nAlex\n\n{}\n{}",
        wrote(t1, PRIYA),
        quote(b1)
    );
    let mut m2 = mk(WORK, "Sent", ME, vec![PRIYA], "Re: Methods section — draft 2", b2.clone(), t2);
    m2.conv = conv;
    m2.in_reply_to = Some(id1);
    let id2 = m2.msgid.clone();
    let t3 = at(0, 8, 41);
    let b3 = format!(
        "Good catches, both fixed. The 2009 sentence is now the first line of section 3.1.\n\nRobustness is in Appendix B. Could we go over the identification argument at our Thursday check-in? I'd like a second pair of eyes on the parallel-trends figure.\n\nPriya\n\n{}\n{}",
        wrote(t2, ME),
        quote(&b2)
    );
    let mut m3 = mk(WORK, "Inbox", PRIYA, vec![ME], "Re: Methods section — draft 2", b3, t3);
    m3.conv = conv;
    m3.in_reply_to = Some(id2);
    m3.read = false;
    m3.attach = vec![("methods-draft3.pdf".into(), 191_000), ("appendix-b-robustness.pdf".into(), 74_000)];
    v.extend([m1, m2, m3]);

    // --- Mail with links: an HTML notice and a plain-text long URL ----------
    let html = r#"<html><body><table width="600"><tr><td>
<h2>Your poster session is confirmed</h2>
<p>Hi Alex, your poster <b>County Minimum Wages and Teen Employment</b> is scheduled for Friday at 2 PM.</p>
<table><tr><td style="background:#2563eb;padding:12px"><a href="https://nam04.safelinks.protection.outlook.com/?url=https%3A%2F%2Fcae2027.example.org%2Fposters%2F4821%3Fview%3Dschedule&amp;data=05%7C02%7Calex.kim%40example.edu%7Cdemo&amp;reserved=0">View your schedule</a></td></tr></table>
<p>Need to change something? <a href="https://cae2027.example.org/help/posters">Read the poster guidelines</a> or write to <a href="mailto:chairs@cae2027.example.org">the program chairs</a>.</p>
<p><a href="https://cae2027.example.org/venue">Venue &amp; maps</a> · <a href="https://cae2027.example.org/privacy">Privacy</a></p>
</td></tr></table></body></html>"#;
    let text = "Your poster session is confirmed\n\nView your schedule: https://cae2027.example.org/posters/4821?view=schedule\n";
    let mut m = mk(WORK, "Inbox", CHAIRS, vec![ME], "Poster session confirmed", text.into(), at(0, 7, 55));
    m.html = Some(html.into());
    m.read = false;
    v.push(m);
    let mut m = mk(
        WORK,
        "Inbox",
        LIB,
        vec![ME],
        "Your interlibrary loan is ready",
        "Hello Alex,\n\nThe article you requested is ready to download until December 15:\nhttps://library.example.edu/ill/download?request=ILL-2026-118734&token=9f8a7c6e5d4b3a29180716253443526170819a0b1c2d3e4f5a6b7c8d9e0f1a2b\n\nQuestions? See www.library.example.edu/ill or reply to this message.\n\nUniversity Library".into(),
        at(0, 8, 20),
    );
    m.read = true;
    v.push(m);

    // --- Today ---------------------------------------------------------------
    let mut m = mk(WORK, "Inbox", JORDAN, vec![ME], "Lunch Friday?", "Hey Alex,\n\nAre you free for lunch on Friday? The new place on Elm Street finally opened. Noon works for me, but I can do 12:30 too.\n\nJordan".into(), at(0, 10, 5));
    m.read = false;
    v.push(m);
    let mut m = mk(WORK, "Inbox", DEPT, vec![ME], "Faculty meeting moved to Thursday 3:30", "Dear colleagues,\n\nThis week's faculty meeting is moved to Thursday at 3:30 PM in Room 220. The agenda and the hiring committee's report are attached to the calendar invitation.\n\nThank you,\nDepartment Office".into(), at(0, 7, 52));
    m.flagged = true;
    v.push(m);
    let mut m = mk(HOME, "Inbox", CHRIS, vec![ME_HOME], "Weekend hike?", "Weather looks great on Saturday. Bear Creek trail, leave at 8? I can drive.\n\nChris".into(), at(0, 9, 18));
    m.read = false;
    v.push(m);

    // --- Yesterday -------------------------------------------------------------
    let mut m = mk(WORK, "Inbox", SAM, vec![ME], "Question about problem set 4", "Hi Professor Kim,\n\nFor question 3(b), should we use the robust standard errors from part (a), or the clustered ones? The problem says \"the usual\" and our study group can't agree what that means.\n\nThanks,\nSam".into(), at(1, 21, 47));
    m.read = false;
    v.push(m);
    v.push(mk(WORK, "Inbox", LIB, vec![ME], "Your interlibrary loan is ready", "The following item is ready for pickup at the main circulation desk:\n\n  Mostly Harmless Econometrics (Angrist & Pischke)\n\nIt will be held for 7 days.".into(), at(1, 14, 3)));
    let mut m = mk(WORK, "Inbox", CHAIRS, vec![ME], "Camera-ready deadline: December 15", "Dear author,\n\nCongratulations again on the acceptance of your paper. The camera-ready version is due on December 15. The author kit (attached) has the template and the copyright form.\n\nPlease keep to 12 pages including references.\n\nCAE 2027 Program Chairs".into(), at(1, 11, 20));
    m.flagged = true;
    m.attach = vec![("author-kit.pdf".into(), 412_000)];
    v.push(m);
    v.push(mk(WORK, "Inbox", CI, vec![ME], "Build passed: main #482", "All checks passed on main (4 jobs, 3m 12s).\n\n  ✓ test (ubuntu)\n  ✓ test (macos)\n  ✓ lint\n  ✓ docs".into(), at(1, 10, 2)));
    let (go, back) = (trip_monday(), trip_monday() + Duration::days(3));
    let mut m = mk(HOME, "Inbox", TRAVEL, vec![ME_HOME], &format!("Your itinerary: BOS → SFO, {}", go.format("%b %-d")), format!("Your trip is confirmed.\n\n  {}   BOS 7:05 AM  →  SFO 10:41 AM\n  {}   SFO 1:15 PM  →  BOS 9:58 PM\n\nConfirmation: K7Q2XD. Your boarding passes will be available 24 hours before departure.", go.format("%a, %b %-d"), back.format("%a, %b %-d")), at(1, 8, 15));
    m.attach = vec![("itinerary.pdf".into(), 94_000)];
    v.push(m);

    // --- Referee report thread ----------------------------------------------------
    let t = at(3, 13, 30);
    let b = "Dear Dr. Kim,\n\nThank you for agreeing to review manuscript MS-2026-114, \"Broadband Access and Small-Business Formation\". Could you send your report by December 20?\n\nWith best regards,\nElena Rossi\nCo-editor";
    let mut a = mk(WORK, "Inbox", EDITOR, vec![ME], "Referee report — MS-2026-114", b.into(), t);
    a.answered = true;
    let conv = a.conv;
    let ida = a.msgid.clone();
    let t2 = at(3, 15, 2);
    let b2 = format!("Dear Elena,\n\nHappy to. You'll have the report by the 20th.\n\nBest,\nAlex\n\n{}\n{}", wrote(t, EDITOR), quote(b));
    let mut s = mk(WORK, "Sent", ME, vec![EDITOR], "Re: Referee report — MS-2026-114", b2, t2);
    s.conv = conv;
    s.in_reply_to = Some(ida);
    v.extend([a, s]);

    // --- Earlier this week ------------------------------------------------------------
    v.push(mk(WORK, "Inbox", MAYA, vec![ME], "Seminar Wednesday: causal forests in practice", "Hi all,\n\nThis Wednesday at 4 PM in Room 312, Maya Chen presents \"Causal forests in practice: what the defaults get wrong\". Coffee from 3:45.\n\nMaya".into(), at(2, 9, 0)));
    v.push(mk(WORK, "Inbox", DANIEL, vec![ME], "Reading group: chapter 7", "We're on chapter 7 (synthetic control) next week. I'll bring the replication files; someone else please bring snacks.\n\nDaniel".into(), at(2, 17, 44)));
    let mut m = mk(HOME, "Inbox", MOM, vec![ME_HOME], "Thanksgiving photos", "Hi sweetie,\n\nIt was so good to have everyone home. Aunt June finally figured out how to share the photo album. I'll send the link when she does.\n\nCall me this weekend?\n\nLove,\nMom".into(), at(3, 19, 30));
    m.answered = true;
    v.push(m);
    v.push(mk(HOME, "Inbox", SHOP, vec![ME_HOME], "Your order has shipped", "Good news! Your order #20417 is on its way.\n\n  1 × The Book of Why\n  1 × Thinking in Systems\n\nEstimated delivery: Wednesday.".into(), at(4, 12, 10)));
    v.push(mk(HOME, "Inbox", CU, vec![ME_HOME], "Your November statement is ready", "Your November statement for the account ending 4821 is ready to view in online banking.".into(), at(4, 6, 0)));

    // --- Older filler, so the list scrolls -----------------------------------------------
    let older: [((&str, &str), &str, &str); 14] = [
        (PRIYA, "Data request from the county office", "They sent the 2009–2012 files. I'll merge them tonight."),
        (DEPT, "Spring course schedule — please confirm", "Please confirm your spring teaching times by Friday."),
        (JORDAN, "Slides from Tuesday", "Here are my slides. The last three are new."),
        (MAYA, "Re: Seminar speakers for spring", "I've reached out to two more people; will report back."),
        (SAM, "Office hours this week?", "Will you hold office hours on Thursday this week?"),
        (CI, "Build failed: main #479", "test (macos) failed: 1 test, 0.4s. See the log for details."),
        (DANIEL, "Replication files", "Uploaded to the shared drive, under /reading-group/ch6."),
        (LIB, "Renewal reminder", "Two items are due next week. Renew online to avoid fines."),
        (EDITOR, "Thank you for your review", "Thank you for your thoughtful report on MS-2026-071."),
        (CHAIRS, "Paper acceptance — CAE 2027", "We are pleased to inform you that your paper has been accepted."),
        (PRIYA, "Event-study figure", "Two versions attached in the shared folder. I prefer B."),
        (DEPT, "Holiday party RSVP", "Please RSVP for the department holiday party by Dec 10."),
        (JORDAN, "Grant budget question", "Can travel money cover a conference in Canada?"),
        (MAYA, "Room change", "The seminar moves to Room 312 for the rest of the term."),
    ];
    for (i, (who, subj, body)) in older.iter().enumerate() {
        let mut m = mk(WORK, "Inbox", *who, vec![ME], subj, format!("{body}\n\n{}", who.0.split(' ').next().unwrap_or("")), at(5 + i as i64 * 2, 9 + (i as u32 * 3) % 9, (i as u32 * 17) % 60));
        m.answered = i % 3 == 0;
        v.push(m);
    }
    let older_home: [((&str, &str), &str, &str); 4] = [
        (MOM, "Recipe you asked for", "Grandma's dumpling recipe is below. Don't skip the ginger!"),
        (CHRIS, "Photos from the lake", "Finally uploaded them. The sunset ones came out great."),
        (SHOP, "Your order has been delivered", "Your order #20112 was delivered to your front door."),
        (CU, "Your October statement is ready", "Your October statement is ready to view."),
    ];
    for (i, (who, subj, body)) in older_home.iter().enumerate() {
        v.push(mk(HOME, "Inbox", *who, vec![ME_HOME], subj, body.to_string(), at(6 + i as i64 * 3, 18, 20)));
    }

    // --- Sent and Drafts ------------------------------------------------------------
    v.push(mk(WORK, "Sent", ME, vec![DANIEL], "Re: Reading group: chapter 7", "Count me in. I'll bring the snacks.".into(), at(2, 18, 3)));
    let mut d = mk(WORK, "Drafts", ME, vec![SAM], "Re: Question about problem set 4", "Hi Sam,\n\nGood question. Use the clustered ones from part (a), since".into(), at(0, 8, 2));
    d.read = true;
    v.push(d);
    v
}

/// Mark messages read/unread or flagged in the sandbox.
pub fn set_field(refs: &[MsgRef], field: &str, on: bool) -> Result<String> {
    let d = dir().context("not in demo mode")?;
    let c = conn(&d)?;
    for r in refs {
        c.execute(&format!("UPDATE messages SET {field} = ? WHERE ROWID = ?"), params![on as i64, r.id])?;
    }
    refresh_counts(&c)?;
    Ok(refs.len().to_string())
}

/// Move messages to another mailbox of the sandbox ("Trash" for delete).
pub fn move_to(refs: &[MsgRef], account: &str, path: &str) -> Result<String> {
    let d = dir().context("not in demo mode")?;
    let c = conn(&d)?;
    for r in refs {
        let acct = if account.is_empty() {
            accounts().into_iter().find(|a| a.name == r.account).map(|a| a.id).unwrap_or_else(|| WORK.into())
        } else {
            accounts().into_iter().find(|a| a.name == account).map(|a| a.id).unwrap_or_else(|| WORK.into())
        };
        let target = mailbox_id(&c, &acct, path.rsplit('/').next().unwrap_or(path))?;
        c.execute("UPDATE messages SET mailbox = ? WHERE ROWID = ?", params![target, r.id])?;
    }
    refresh_counts(&c)?;
    Ok(refs.len().to_string())
}

pub fn delete(refs: &[MsgRef]) -> Result<String> {
    let mut n = 0;
    for r in refs {
        let acct = accounts().into_iter().find(|a| a.name == r.account).map(|a| a.name).unwrap_or_else(|| "Work".into());
        n += move_to(std::slice::from_ref(r), &acct, "Trash")?.parse::<usize>().unwrap_or(0);
    }
    Ok(n.to_string())
}

/// "Send": file the message under Sent, in the original's conversation.
pub fn send(o: &Outgoing) -> Result<String> {
    let d = dir().context("not in demo mode")?;
    let c = conn(&d)?;
    let from = crate::mail::compose::parse_list(&o.from).into_iter().next().unwrap_or_else(|| p(ME));
    let acct = if from.1.eq_ignore_ascii_case(ME_HOME.1) { HOME } else { WORK };
    let mut conv = 0;
    let mut in_reply_to = None;
    let mut body = o.body.trim_end().to_string();
    if let (Some(r), OutKind::Reply | OutKind::ReplyAll | OutKind::Forward) = (&o.reference, &o.kind) {
        let (cv, mid): (i64, String) = c.query_row(
            "SELECT m.conversation_id, g.message_id_header FROM messages m JOIN message_global_data g ON g.ROWID = m.global_message_id WHERE m.ROWID = ?",
            [r.id],
            |x| Ok((x.get(0)?, x.get(1)?)),
        )?;
        let bit = if matches!(o.kind, OutKind::Forward) { 1 << 8 } else { 1 << 2 };
        if !o.save_only {
            c.execute("UPDATE messages SET flags = flags | ? WHERE ROWID = ?", params![bit, r.id])?;
        }
        if !matches!(o.kind, OutKind::Forward) {
            conv = cv;
            in_reply_to = Some(mid);
        }
        if !o.quoted.is_empty() {
            body = format!("{body}\n\n{}", o.quoted);
        }
    }
    let now = Local::now().timestamp();
    let msgid = format!("<demo-sent-{now}@example.edu>");
    let m = Msg {
        acct,
        // --save-to-mail: into Drafts, as Mail does
        mbox: if o.save_only { "Drafts" } else { "Sent" },
        from,
        to: o.to.clone(),
        cc: o.cc.clone(),
        subject: o.subject.clone(),
        body,
        at: now,
        read: true,
        flagged: false,
        answered: false,
        conv: if conv == 0 { hash(&msgid).rem_euclid(1 << 40) } else { conv },
        msgid,
        in_reply_to,
        attach: o.attachments.iter().map(|a| (a.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), 50_000)).collect(),
        html: None,
    };
    insert(&c, &d, &m)?;
    if let Some(dr) = o.delete_after.as_ref().filter(|_| !o.save_only) {
        c.execute("UPDATE messages SET deleted = 1 WHERE ROWID = ?", [dr.id])?;
    }
    refresh_counts(&c)?;
    Ok("sent".into())
}

// ---------------------------------------------------------------------------
// Calendar

fn calendars() -> Value {
    json!([
        {"id": "cal-work", "title": "Work", "source": "Exchange", "color": "#1BADF8", "writable": true},
        {"id": "cal-teaching", "title": "Teaching", "source": "Exchange", "color": "#FF9500", "writable": true},
        {"id": "cal-personal", "title": "Personal", "source": "iCloud", "color": "#63DA38", "writable": true},
        {"id": "cal-holidays", "title": "US Holidays", "source": "Subscribed", "color": "#FF2968", "writable": false, "subscribed": true}
    ])
}

fn ts(d: NaiveDate, h: u32, m: u32) -> f64 {
    Local.from_local_datetime(&d.and_hms_opt(h, m, 0).unwrap()).single().map(|x| x.timestamp()).unwrap_or(0) as f64
}

fn events() -> Vec<Value> {
    let today = Local::now().date_naive();
    let sunday = today - Duration::days(today.weekday().num_days_from_sunday() as i64);
    let me = json!({"name": ME.0, "email": ME.1, "status": "accepted", "me": true});
    let person = |x: (&str, &str), st: &str| json!({"name": x.0, "email": x.1, "status": st, "me": false});
    let mut v = Vec::new();
    let mut ev = |id: String, cal: &str, title: &str, d: NaiveDate, (h1, m1): (u32, u32), (h2, m2): (u32, u32), loc: &str, recurring: bool| {
        let start = ts(d, h1, m1);
        v.push(json!({"id": id, "cal": cal, "title": title, "start": start, "end": ts(d, h2, m2), "all_day": false,
            "location": loc, "notes": "", "url": "", "recurring": recurring, "occurrence": start, "alarms": [10]}));
    };
    for w in -8i64..=8 {
        let wk = sunday + Duration::weeks(w);
        let day = |wd: Weekday| wk + Duration::days(wd.num_days_from_sunday() as i64);
        ev("lab".into(), "cal-work", "Lab meeting", day(Weekday::Mon), (10, 0), (11, 0), "Room 312", true);
        for wd in [Weekday::Mon, Weekday::Wed] {
            ev("lecture".into(), "cal-teaching", "Econometrics II — lecture", day(wd), (13, 0), (14, 15), "Hall B 104", true);
        }
        for wd in [Weekday::Tue, Weekday::Thu] {
            ev("oh".into(), "cal-teaching", "Office hours", day(wd), (14, 0), (15, 30), "Office 418", true);
            ev("gym".into(), "cal-personal", "Gym", day(wd), (7, 0), (8, 0), "", true);
        }
        ev("seminar".into(), "cal-work", "Applied micro seminar", day(Weekday::Wed), (16, 0), (17, 15), "Room 312", true);
    }
    let day = |wd: Weekday| sunday + Duration::days(wd.num_days_from_sunday() as i64);
    ev("faculty".into(), "cal-work", "Faculty meeting", day(Weekday::Thu), (15, 30), (16, 30), "Room 220", false);
    ev("lunch".into(), "cal-personal", "Lunch with Jordan", day(Weekday::Fri), (12, 0), (13, 0), "Elm Street Kitchen", false);
    ev("hike".into(), "cal-personal", "Hike — Bear Creek trail", day(Weekday::Sat), (8, 0), (12, 30), "Bear Creek trailhead", false);
    ev("dentist".into(), "cal-personal", "Dentist", day(Weekday::Tue) + Duration::weeks(1), (9, 0), (10, 0), "", false);
    ev("rg".into(), "cal-work", "Reading group: synthetic control", day(Weekday::Fri), (10, 0), (11, 30), "Library 2nd floor", false);
    let start = ts(day(Weekday::Thu), 11, 0);
    v.push(json!({"id": "checkin", "cal": "cal-work", "title": "Methods check-in with Priya", "start": start, "end": ts(day(Weekday::Thu), 11, 45),
        "all_day": false, "location": "Zoom", "notes": "Identification argument; parallel-trends figure.", "url": "https://zoom.us/j/5550101?pwd=demo",
        "recurring": false, "occurrence": start, "alarms": [10],
        "organizer": {"name": PRIYA.0, "email": PRIYA.1}, "attendees": [person(PRIYA, "accepted"), me.clone()]}));
    // a Teams call happening now, its link inside Outlook's Safe Links (as invites arrive)
    let now = Local::now();
    let start = ts(today, now.hour(), 0);
    v.push(json!({"id": "teams", "cal": "cal-work", "title": "Committee sync", "start": start, "end": start + 3600.0,
        "all_day": false, "location": "Microsoft Teams Meeting",
        "notes": "________________\nMicrosoft Teams Need help? <https://aka.ms/JoinTeamsMeeting?omkt=en-US>\nJoin the meeting now <https://nam12.safelinks.protection.outlook.com/?url=https%3A%2F%2Fteams.microsoft.com%2Fl%2Fmeetup-join%2F19%253ameeting_demo%2540thread.v2%2F0%3Fcontext%3D%257b%2522Tid%2522%253a%2522demo%2522%257d&data=05%7C02>\nMeeting ID: 245 555 010 2\n________________",
        "url": "", "recurring": false, "occurrence": start, "alarms": [10],
        "organizer": {"name": PRIYA.0, "email": PRIYA.1}, "attendees": [person(PRIYA, "accepted"), me.clone()]}));
    let all_day = |id: &str, cal: &str, title: &str, d: NaiveDate, days: i64| {
        let s = ts(d, 0, 0);
        json!({"id": id, "cal": cal, "title": title, "start": s, "end": ts(d + Duration::days(days), 0, 0) - 1.0, "all_day": true,
            "location": "", "notes": "", "url": "", "recurring": false, "occurrence": s, "alarms": []})
    };
    v.push(all_day("grant", "cal-work", "Grant report due", day(Weekday::Wed), 1));
    let trip = trip_monday();
    v.push(all_day("trip", "cal-work", "CAE 2027 — San Francisco", trip, 4));
    let y = today.year();
    for (id, title, m, d) in [("h-xmas", "Christmas Day", 12, 25), ("h-eve", "New Year's Eve", 12, 31), ("h-ny", "New Year's Day", 1, 1)] {
        let yr = if m == 1 { y + 1 } else { y };
        if let Some(dd) = NaiveDate::from_ymd_opt(yr, m, d) {
            v.push(all_day(id, "cal-holidays", title, dd, 1));
        }
    }
    v
}

/// `termpost __demo-cal`: speaks the calendar helper's line protocol
/// (see helper/calhelper.swift) over the sandbox's cal.json.
pub fn cal_helper() -> Result<()> {
    let d = dir().context("not in demo mode")?;
    let file = d.join("cal.json");
    let load = || -> Vec<Value> { std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
    let save = |v: &Vec<Value>| {
        let _ = std::fs::write(&file, serde_json::to_vec(v).unwrap_or_default());
    };
    let out = std::io::stdout();
    let emit = |v: Value| {
        let mut o = out.lock();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    };
    emit(json!({"event": "ready", "granted": true, "error": ""}));
    let apply = |e: &mut Value, f: &Value| {
        for k in ["title", "cal", "all_day", "start", "end", "location", "notes", "url", "alarms"] {
            if let Some(x) = f.get(k) {
                e[k] = x.clone();
            }
        }
    };
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
        let id = req["id"].clone();
        let cmd = req["cmd"].as_str().unwrap_or("").to_string();
        let ok = |extra: Value| {
            let mut r = json!({"id": id, "ok": true, "cmd": cmd});
            if let Value::Object(m) = extra {
                for (k, v) in m {
                    r[k] = v;
                }
            }
            r
        };
        let matches = |e: &Value| e["id"] == req["event_id"] && (req["occurrence"].is_null() || e["occurrence"].as_f64() == req["occurrence"].as_f64());
        match cmd.as_str() {
            "ping" => emit(ok(json!({}))),
            "calendars" => emit(ok(json!({"calendars": calendars(), "default": "cal-work"}))),
            "events" => {
                let (s, e) = (req["start"].as_f64().unwrap_or(0.0), req["end"].as_f64().unwrap_or(0.0));
                let evs: Vec<Value> = load()
                    .into_iter()
                    .filter(|x| x["start"].as_f64().unwrap_or(0.0) < e && x["end"].as_f64().unwrap_or(0.0) > s)
                    .collect();
                emit(ok(json!({"start": s, "end": e, "events": evs})));
            }
            "create" => {
                let mut all = load();
                let new_id = format!("new-{}", Local::now().timestamp_millis());
                let mut e = json!({"id": new_id, "cal": "cal-work", "title": "New Event", "start": 0.0, "end": 0.0, "all_day": false,
                    "location": "", "notes": "", "url": "", "recurring": false, "alarms": []});
                apply(&mut e, &req["event"]);
                e["occurrence"] = e["start"].clone();
                all.push(e);
                save(&all);
                emit(ok(json!({"event_id": new_id})));
                emit(json!({"event": "changed"}));
            }
            "update" => {
                let mut all = load();
                match all.iter_mut().find(|e| matches(e)) {
                    Some(e) => {
                        apply(e, &req["event"]);
                        e["occurrence"] = e["start"].clone();
                        save(&all);
                        emit(ok(json!({"event_id": req["event_id"]})));
                        emit(json!({"event": "changed"}));
                    }
                    None => emit(json!({"id": id, "ok": false, "cmd": cmd, "error": "event not found"})),
                }
            }
            "delete" => {
                let mut all = load();
                let future = req["span"] == "future";
                let occ = req["occurrence"].as_f64().unwrap_or(0.0);
                let before = all.len();
                all.retain(|e| {
                    if future { !(e["id"] == req["event_id"] && e["start"].as_f64().unwrap_or(0.0) >= occ) } else { !matches(e) }
                });
                if all.len() == before {
                    emit(json!({"id": id, "ok": false, "cmd": cmd, "error": "event not found"}));
                } else {
                    save(&all);
                    emit(ok(json!({})));
                    emit(json!({"event": "changed"}));
                }
            }
            _ => emit(json!({"id": id, "ok": false, "cmd": cmd, "error": format!("unknown command {cmd}")})),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Messages: a small chat.db (the columns termpost reads) and an address book

const PH_PRIYA: &str = "+13525550141";
const PH_MOM: &str = "+18135550172";
const PH_JORDAN: &str = "+13525550118";
const PH_MAYA: &str = "+13525550163";
const PH_CHRIS: &str = "+17275550190";
const SHORTCODE: &str = "72975";
const PH_SHOP: &str = "+13525550104";

fn chat_conn() -> Result<Connection> {
    let d = dir().context("not in demo mode")?;
    let c = Connection::open(d.join("Messages/chat.db"))?;
    c.busy_timeout(std::time::Duration::from_millis(2000))?;
    Ok(c)
}

/// Apple's time: nanoseconds since 2001.
fn apple_ns(unix: i64) -> i64 {
    (unix - 978_307_200) * 1_000_000_000
}

fn build_messages(d: &Path) -> Result<()> {
    // contacts
    std::fs::create_dir_all(d.join("AddressBook"))?;
    let ab = Connection::open(d.join("AddressBook/AddressBook-v22.abcddb"))?;
    ab.execute_batch(
        "CREATE TABLE ZABCDRECORD (Z_PK INTEGER PRIMARY KEY, ZFIRSTNAME TEXT, ZLASTNAME TEXT, ZORGANIZATION TEXT, ZNICKNAME TEXT);
         CREATE TABLE ZABCDPHONENUMBER (Z_PK INTEGER PRIMARY KEY, ZOWNER INTEGER, ZFULLNUMBER TEXT);
         CREATE TABLE ZABCDEMAILADDRESS (Z_PK INTEGER PRIMARY KEY, ZOWNER INTEGER, ZADDRESS TEXT);",
    )?;
    let people: [(&str, &str, &str, &str, &str); 6] = [
        ("Priya", "Raman", "", PH_PRIYA, PRIYA.1),
        ("Helen", "Kim", "Mom", PH_MOM, MOM.1),
        ("Jordan", "Lee", "", PH_JORDAN, JORDAN.1),
        ("Maya", "Chen", "", PH_MAYA, MAYA.1),
        ("Chris", "Novak", "", PH_CHRIS, CHRIS.1),
        ("", "", "", PH_SHOP, ""),
    ];
    for (i, (first, last, nick, phone, email)) in people.iter().enumerate() {
        let pk = i as i64 + 1;
        let org = if first.is_empty() { "Corner Bookshop" } else { "" };
        ab.execute("INSERT INTO ZABCDRECORD VALUES (?, ?, ?, ?, ?)", rusqlite::params![pk, first, last, org, nick])?;
        ab.execute("INSERT INTO ZABCDPHONENUMBER (ZOWNER, ZFULLNUMBER) VALUES (?, ?)", rusqlite::params![pk, phone])?;
        if !email.is_empty() {
            ab.execute("INSERT INTO ZABCDEMAILADDRESS (ZOWNER, ZADDRESS) VALUES (?, ?)", rusqlite::params![pk, email])?;
        }
    }

    std::fs::create_dir_all(d.join("Messages/Attachments"))?;
    let c = Connection::open(d.join("Messages/chat.db"))?;
    c.execute_batch(
        "CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT, service TEXT);
         CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, guid TEXT, style INTEGER, chat_identifier TEXT, service_name TEXT, display_name TEXT);
         CREATE TABLE chat_handle_join (chat_id INTEGER, handle_id INTEGER);
         CREATE TABLE message (ROWID INTEGER PRIMARY KEY, guid TEXT, text TEXT, attributedBody BLOB, handle_id INTEGER DEFAULT 0,
             service TEXT, date INTEGER, date_read INTEGER DEFAULT 0, date_delivered INTEGER DEFAULT 0, is_delivered INTEGER DEFAULT 1,
             is_from_me INTEGER DEFAULT 0, is_read INTEGER DEFAULT 1, is_spam INTEGER DEFAULT 0, error INTEGER DEFAULT 0,
             cache_has_attachments INTEGER DEFAULT 0, item_type INTEGER DEFAULT 0, group_action_type INTEGER DEFAULT 0,
             group_title TEXT, other_handle INTEGER DEFAULT 0, associated_message_guid TEXT, associated_message_type INTEGER DEFAULT 0,
             associated_message_emoji TEXT, balloon_bundle_id TEXT, thread_originator_guid TEXT, date_edited INTEGER DEFAULT 0,
             date_retracted INTEGER DEFAULT 0);
         CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER, message_date INTEGER);
         CREATE TABLE attachment (ROWID INTEGER PRIMARY KEY, filename TEXT, transfer_name TEXT, mime_type TEXT, total_bytes INTEGER,
             is_sticker INTEGER DEFAULT 0, hide_attachment INTEGER DEFAULT 0);
         CREATE TABLE message_attachment_join (message_id INTEGER, attachment_id INTEGER);",
    )?;
    let mut handle_ids = std::collections::HashMap::new();
    for h in [PH_PRIYA, PH_MOM, PH_JORDAN, PH_MAYA, PH_CHRIS, SHORTCODE, PH_SHOP] {
        c.execute("INSERT INTO handle (id, service) VALUES (?, 'iMessage')", [h])?;
        handle_ids.insert(h, c.last_insert_rowid());
    }
    let chat = |c: &Connection, guid: &str, group: bool, ident: &str, service: &str, name: &str, members: &[&str]| -> Result<i64> {
        c.execute(
            "INSERT INTO chat (guid, style, chat_identifier, service_name, display_name) VALUES (?, ?, ?, ?, ?)",
            rusqlite::params![guid, if group { 43 } else { 45 }, ident, service, name],
        )?;
        let id = c.last_insert_rowid();
        for m in members {
            c.execute("INSERT INTO chat_handle_join VALUES (?, ?)", rusqlite::params![id, handle_ids[m]])?;
        }
        Ok(id)
    };
    let priya = chat(&c, &format!("any;-;{PH_PRIYA}"), false, PH_PRIYA, "iMessage", "", &[PH_PRIYA])?;
    let mom = chat(&c, &format!("any;-;{PH_MOM}"), false, PH_MOM, "iMessage", "", &[PH_MOM])?;
    let lab = chat(&c, "any;+;chat418302", true, "chat418302", "iMessage", "Thesis Lab", &[PH_PRIYA, PH_JORDAN, PH_MAYA])?;
    let chris = chat(&c, &format!("any;-;{PH_CHRIS}"), false, PH_CHRIS, "iMessage", "", &[PH_CHRIS])?;
    let code = chat(&c, &format!("any;-;{SHORTCODE}"), false, SHORTCODE, "SMS", "", &[SHORTCODE])?;
    let shop = chat(&c, &format!("any;-;{PH_SHOP}"), false, PH_SHOP, "SMS", "", &[PH_SHOP])?;

    let mut n = 0;
    // (chat, from: "" = me, minutes ago, text, read)
    let mut put = |c: &Connection, chat: i64, from: &str, ago_min: i64, text: &str, read: bool| -> Result<String> {
        n += 1;
        let guid = format!("DEMO-{n:04}");
        let ts = Local::now().timestamp() - ago_min * 60;
        let me = from.is_empty();
        let h = if me { 0 } else { handle_ids[from] };
        c.execute(
            "INSERT INTO message (guid, text, handle_id, service, date, date_read, is_from_me, is_read) VALUES (?, ?, ?, 'iMessage', ?, ?, ?, ?)",
            rusqlite::params![guid, text, h, apple_ns(ts), if me { apple_ns(ts + 90) } else { 0 }, me, read || me],
        )?;
        let id = c.last_insert_rowid();
        c.execute("INSERT INTO chat_message_join VALUES (?, ?, ?)", rusqlite::params![chat, id, apple_ns(ts)])?;
        Ok(guid)
    };
    let react = |c: &Connection, chat: i64, from: &str, target: &str, kind: i64, ago_min: i64| -> Result<()> {
        let ts = Local::now().timestamp() - ago_min * 60;
        let h = if from.is_empty() { 0 } else { handle_ids[from] };
        c.execute(
            "INSERT INTO message (guid, handle_id, service, date, is_from_me, associated_message_guid, associated_message_type) VALUES (?, ?, 'iMessage', ?, ?, ?, ?)",
            rusqlite::params![format!("R-{target}-{from}-{kind}"), h, apple_ns(ts), from.is_empty(), format!("p:0/{target}"), kind],
        )?;
        let id = c.last_insert_rowid();
        c.execute("INSERT INTO chat_message_join VALUES (?, ?, ?)", rusqlite::params![chat, id, apple_ns(ts)])?;
        Ok(())
    };

    // Priya: the paper
    let d0 = 60 * 26;
    put(&c, priya, PH_PRIYA, d0 + 40, "Did you see the referee report came back?", true)?;
    put(&c, priya, "", d0 + 35, "Just read it. Mostly minor! Reviewer 2 wants the robustness table moved up", true)?;
    let g = put(&c, priya, PH_PRIYA, d0 + 33, "Ha, as always. I can take that one tonight", true)?;
    react(&c, priya, "", &g, 2001, d0 + 32)?;
    put(&c, priya, PH_PRIYA, 95, "Coffee before the seminar? ☕️", true)?;
    let g = put(&c, priya, "", 92, "Yes! 2:30 at the usual place?", true)?;
    react(&c, priya, PH_PRIYA, &g, 2000, 91)?;
    let g = put(&c, priya, PH_PRIYA, 18, "Running 5 min late, save me a seat", true)?;
    let _ = g;

    // Mom
    put(&c, mom, PH_MOM, 60 * 50, "Are you coming home for the holidays?", true)?;
    put(&c, mom, "", 60 * 49, "Planning on it! Flights look better on the 20th", true)?;
    let g = put(&c, mom, PH_MOM, 60 * 49 - 5, "Wonderful. Dad says he will pick you up", true)?;
    react(&c, mom, "", &g, 2000, 60 * 49 - 6)?;
    let photo = d.join("Messages/Attachments/IMG_2041.jpg");
    std::fs::write(&photo, pdf("photo", 2400))?;
    let g = put(&c, mom, PH_MOM, 41, "", false)?;
    c.execute("UPDATE message SET cache_has_attachments = 1 WHERE guid = ?", [&g])?;
    c.execute(
        "INSERT INTO attachment (filename, transfer_name, mime_type, total_bytes) VALUES (?, 'IMG_2041.jpg', 'image/jpeg', 2457600)",
        [photo.to_string_lossy()],
    )?;
    let a = c.last_insert_rowid();
    c.execute("INSERT INTO message_attachment_join SELECT ROWID, ? FROM message WHERE guid = ?", rusqlite::params![a, g])?;
    put(&c, mom, PH_MOM, 40, "The tree is up! 🎄", false)?;

    // Thesis Lab (group)
    let g0 = put(&c, lab, PH_JORDAN, 60 * 3 + 20, "Practice talk moved to Thursday 4pm, room 220", true)?;
    react(&c, lab, PH_MAYA, &g0, 2001, 60 * 3 + 18)?;
    react(&c, lab, "", &g0, 2001, 60 * 3 + 15)?;
    put(&c, lab, PH_MAYA, 60 * 3 + 10, "Can someone share the slides template?", true)?;
    let g = put(&c, lab, "", 60 * 3, "Sent it to your email, Maya", true)?;
    react(&c, lab, PH_MAYA, &g, 2000, 60 * 2 + 58)?;
    let g = put(&c, lab, PH_PRIYA, 30, "Who's bringing snacks Thursday?", true)?;
    let g2 = put(&c, lab, PH_JORDAN, 12, "Not it 😂", false)?;
    c.execute("UPDATE message SET thread_originator_guid = ? WHERE guid = ?", [&g, &g2])?;
    react(&c, lab, PH_PRIYA, &g2, 2003, 11)?;

    // Chris, SMS
    put(&c, chris, PH_CHRIS, 60 * 74, "Tennis Saturday?", true)?;
    put(&c, chris, "", 60 * 73, "I'm in. 9am court 3", true)?;
    let g = put(&c, chris, PH_CHRIS, 60 * 73 - 2, "Perfect, see you there", true)?;
    c.execute("UPDATE message SET date_edited = date WHERE guid = ?", [&g])?;
    put(&c, code, SHORTCODE, 60 * 30, "Your verification code is 481 203. Don't share it with anyone.", true)?;
    put(&c, shop, PH_SHOP, 60 * 98, "Corner Bookshop: your order #5521 is ready for pickup.", true)?;
    c.execute("UPDATE message SET service = 'SMS' WHERE ROWID IN (SELECT message_id FROM chat_message_join WHERE chat_id IN (?, ?))", rusqlite::params![code, shop])?;
    Ok(())
}

fn chat_target(c: &Connection, chat: &crate::chat::db::Chat, text: &str, nth: usize) -> Result<(i64, String, bool)> {
    let ids = chat.ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let ids = if ids.is_empty() { "0".into() } else { ids };
    let mut st = c.prepare(&format!(
        "SELECT m.ROWID, m.guid, m.is_from_me FROM message m JOIN chat_message_join j ON j.message_id = m.ROWID
         WHERE j.chat_id IN ({ids}) AND coalesce(m.text, '') = ? AND m.associated_message_type = 0 ORDER BY m.date DESC"
    ))?;
    let rows: Vec<(i64, String, bool)> = st.query_map([text], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.flatten().collect();
    rows.into_iter().nth(nth).context("couldn't find that message")
}

pub fn chat_set_read(chat: &crate::chat::db::Chat, read: bool) -> Result<()> {
    let c = chat_conn()?;
    for id in &chat.ids {
        if read {
            c.execute("UPDATE message SET is_read = 1 WHERE ROWID IN (SELECT message_id FROM chat_message_join WHERE chat_id = ?)", [id])?;
        } else {
            c.execute(
                "UPDATE message SET is_read = 0 WHERE ROWID = (SELECT max(m.ROWID) FROM message m JOIN chat_message_join j ON j.message_id = m.ROWID
                 WHERE j.chat_id = ? AND m.is_from_me = 0 AND m.associated_message_type = 0)",
                [id],
            )?;
        }
    }
    Ok(())
}

pub fn chat_send(chat: &crate::chat::db::Chat, payload: &str, file: bool) -> Result<()> {
    let c = chat_conn()?;
    let chat_id = match chat.ids.first() {
        Some(&id) => id,
        None => {
            let h = chat.handles.first().cloned().unwrap_or_default();
            c.execute("INSERT INTO handle (id, service) VALUES (?, 'iMessage')", [&h])?;
            let hid = c.last_insert_rowid();
            c.execute("INSERT INTO chat (guid, style, chat_identifier, service_name, display_name) VALUES (?, 45, ?, 'iMessage', '')", rusqlite::params![format!("any;-;{h}"), h])?;
            let id = c.last_insert_rowid();
            c.execute("INSERT INTO chat_handle_join VALUES (?, ?)", rusqlite::params![id, hid])?;
            id
        }
    };
    let now = Local::now().timestamp();
    let guid = format!("DEMO-S{}", now % 1_000_000 + c.query_row("SELECT count(*) FROM message", [], |r| r.get::<_, i64>(0))?);
    let text = if file { String::new() } else { payload.to_string() };
    c.execute(
        "INSERT INTO message (guid, text, service, date, is_from_me, is_delivered, cache_has_attachments) VALUES (?, ?, 'iMessage', ?, 1, 1, ?)",
        rusqlite::params![guid, text, apple_ns(now), file],
    )?;
    let mid = c.last_insert_rowid();
    c.execute("INSERT INTO chat_message_join VALUES (?, ?, ?)", rusqlite::params![chat_id, mid, apple_ns(now)])?;
    if file {
        let p = PathBuf::from(payload);
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) as i64;
        c.execute("INSERT INTO attachment (filename, transfer_name, mime_type, total_bytes) VALUES (?, ?, '', ?)", rusqlite::params![payload, name, size])?;
        c.execute("INSERT INTO message_attachment_join VALUES (?, ?)", rusqlite::params![mid, c.last_insert_rowid()])?;
    }
    Ok(())
}

pub fn chat_delete(chat: &crate::chat::db::Chat) -> Result<()> {
    let c = chat_conn()?;
    for id in &chat.ids {
        c.execute("DELETE FROM chat_message_join WHERE chat_id = ?", [id])?;
    }
    Ok(())
}

pub fn chat_react(chat: &crate::chat::db::Chat, text: &str, nth: usize, action: &str) -> Result<()> {
    let c = chat_conn()?;
    let (_, guid, _) = chat_target(&c, chat, text, nth)?;
    let kind = crate::chat::TAPBACKS.iter().find(|t| t.2 == action).map(|t| t.0).unwrap_or(2006);
    let emoji = if kind == 2006 { action } else { "" };
    let target = format!("p:0/{guid}");
    // like Messages: one reaction each; the same one again takes it back
    let current: Option<(i64, String)> = c
        .query_row(
            "SELECT associated_message_type, coalesce(associated_message_emoji, '') FROM message WHERE is_from_me = 1 AND associated_message_guid = ? ORDER BY date DESC LIMIT 1",
            [&target],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let kind = match current {
        Some((k, e)) if k == kind && e == emoji => kind + 1000,
        _ => kind,
    };
    let now = Local::now().timestamp();
    c.execute(
        "INSERT INTO message (guid, service, date, is_from_me, associated_message_guid, associated_message_type, associated_message_emoji) VALUES (?, 'iMessage', ?, 1, ?, ?, ?)",
        rusqlite::params![format!("R-{now}-{guid}"), apple_ns(now), target, kind, emoji],
    )?;
    let mid = c.last_insert_rowid();
    c.execute("INSERT INTO chat_message_join VALUES (?, ?, ?)", rusqlite::params![chat.ids.first().copied().unwrap_or(0), mid, apple_ns(now)])?;
    Ok(())
}

pub fn chat_edit(chat: &crate::chat::db::Chat, text: &str, nth: usize, new: &str, unsend: bool) -> Result<()> {
    let c = chat_conn()?;
    let (id, _, mine) = chat_target(&c, chat, text, nth)?;
    if !mine {
        anyhow::bail!("you can only change your own messages");
    }
    let now = apple_ns(Local::now().timestamp());
    if unsend {
        c.execute("UPDATE message SET text = NULL, date_edited = ? WHERE ROWID = ?", rusqlite::params![now, id])?;
    } else {
        c.execute("UPDATE message SET text = ?, date_edited = ? WHERE ROWID = ?", rusqlite::params![new, now, id])?;
    }
    Ok(())
}
