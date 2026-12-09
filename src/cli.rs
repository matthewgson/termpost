//! Non-interactive commands for scripts and AI agents. Everything prints JSON
//! on stdout; errors print `{"error": "..."}` on stderr and exit 1.

use crate::{
    app::AppMsg,
    cal::{self, CalClient, CalMsg, Calendar, Event},
    config::Config,
    mail::{
        actions::{self, Account},
        compose::{self, Template},
        db::{self, Mailbox, MsgRow, Role, Scope},
        msg, outbox,
        reply::Ctx,
    },
    util,
};
use anyhow::{Context, Result, anyhow, bail};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::Read,
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

pub const COMMANDS: &[&str] = &[
    "accounts", "mailboxes", "list", "search", "read", "save", "drafts", "draft", "send", "outbox", "cancel", "mark", "calendars", "events", "event",
    "themes", "agent-guide",
];

pub const HELP: &str = r#"termpost — command line (JSON output, made for scripts and AI agents)

MAIL — READ
  termpost accounts                    accounts and their addresses
  termpost mailboxes                   mailboxes with unread/total counts
  termpost list [where] [--limit N] [--query TEXT]
        where: --inbox (default, all inboxes) | --unread | --flagged | --sent
               | --drafts | --all | --mailbox NAME|ID   (NAME may be "Account/Path")
        --attachments: only messages with attachments
  termpost search TEXT [--limit N]     search every mailbox (sender, subject, preview)
  termpost read ID [--thread]          one message (or its whole conversation) as text
  termpost save ID [--name FILE] [--to DIR]
        save the message's attachments (or just FILE) to DIR, default ~/Downloads
  termpost drafts                      termpost's postponed drafts and Mail.app's Drafts folders

MAIL — WRITE
  termpost draft [compose options] [--save-to-mail | --open]
        Save a termpost draft (resume it in the TUI with <Space>d), or
        --save-to-mail: into Mail's Drafts folder, in the background (prints its id),
        --open: in a Mail.app compose window.
  termpost draft --draft MAIL_ID       copy a Mail.app draft into an editable termpost draft
  termpost send --draft MAIL_ID|PATH   send a Mail.app draft or a termpost draft file
        (a sent Mail.app draft is removed from its Drafts folder)
  termpost send  [compose options] [--delay SECS | --at "YYYY-MM-DD HH:MM"] [--wait]
        Queue for sending. It waits in the outbox for Mail's "Undo send delay"
        (or config send_delay) and can be cancelled until then. --wait blocks
        until it is sent (or fails) and reports the result.
  termpost outbox                      queued, sending and failed messages
  termpost cancel ID                   cancel a queued send; the draft is kept
  termpost mark ID --read|--unread|--flag|--unflag

  Compose options:
    --to ADDR  --cc ADDR  --bcc ADDR   repeat, or comma-separate ("Name <a@b.c>" ok)
    --subject TEXT
    --body TEXT | --body-file PATH | --body -     ("-" reads stdin)
    --attach PATH                      repeat for several files
    --from ADDR                        default: the account the message came to
    --reply ID | --reply-all ID | --forward ID
                                       recipients, subject and quote filled in;
                                       --to/--cc then ADD to those recipients
    --replace-to  --replace-cc         with a reference: replace those lists instead
    --no-quote  --no-signature
    --file PATH                        a complete draft in termpost's format:
                                       From:/To:/Cc:/Bcc:/Subject:/Attach: headers,
                                       blank line, body

CALENDAR
  termpost calendars
  termpost events [--from DATE] [--to DATE | --days N]     default: next 7 days
  termpost event add --title T --start WHEN [--end WHEN] [--all-day]
                     [--calendar NAME] [--location L] [--notes N] [--url U] [--alerts 10m,1h]
  termpost event delete ID [--occurrence TS] [--future]
        DATE/WHEN: today | tomorrow | YYYY-MM-DD [HH:MM | 3pm]

OTHER
  termpost themes                      colour schemes for the TUI
  termpost agent-guide                 how an AI agent should use termpost
"#;

const AGENT_GUIDE: &str = include_str!("../AGENTS.md");

// ---------------------------------------------------------------------------
// tiny argument parser

struct Args {
    pos: Vec<String>,
    opts: Vec<(String, String)>,
    flags: HashSet<String>,
}

impl Args {
    fn parse(raw: &[String], valued: &[&str]) -> Result<Args> {
        let mut a = Args { pos: vec![], opts: vec![], flags: HashSet::new() };
        let mut it = raw.iter();
        while let Some(x) = it.next() {
            if let Some(name) = x.strip_prefix("--") {
                let (name, inline) = match name.split_once('=') {
                    Some((n, v)) => (n.to_string(), Some(v.to_string())),
                    None => (name.to_string(), None),
                };
                if valued.contains(&name.as_str()) {
                    let v = match inline {
                        Some(v) => v,
                        None => it.next().cloned().ok_or_else(|| anyhow!("--{name} needs a value"))?,
                    };
                    a.opts.push((name, v));
                } else {
                    a.flags.insert(name);
                }
            } else {
                a.pos.push(x.clone());
            }
        }
        Ok(a)
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.opts.iter().rev().find(|o| o.0 == k).map(|o| o.1.as_str())
    }
    fn all(&self, k: &str) -> Vec<&str> {
        self.opts.iter().filter(|o| o.0 == k).map(|o| o.1.as_str()).collect()
    }
    fn flag(&self, k: &str) -> bool {
        self.flags.contains(k)
    }
    fn num(&self, k: &str, default: usize) -> Result<usize> {
        self.get(k).map(|v| v.parse().map_err(|_| anyhow!("--{k} wants a number"))).unwrap_or(Ok(default))
    }
}

// ---------------------------------------------------------------------------

pub fn run(cmd: &str, rest: &[String], cfg: Config) -> i32 {
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return 0;
    }
    match dispatch(cmd, rest, &cfg) {
        Ok(v) => {
            if let Value::String(s) = &v {
                println!("{s}");
            } else {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            }
            0
        }
        Err(e) => {
            eprintln!("{}", json!({ "error": format!("{e:#}") }));
            1
        }
    }
}

fn dispatch(cmd: &str, rest: &[String], cfg: &Config) -> Result<Value> {
    // A reboot may have interrupted a queued send; pick it back up.
    outbox::resume();
    match cmd {
        "accounts" => {
            let a = actions::list_accounts().context("asking Mail.app for accounts (is Mail running?)")?;
            actions::save_accounts(&a);
            Ok(json!(a.iter().map(|a| json!({"name": a.name, "full_name": a.full_name, "emails": a.emails})).collect::<Vec<_>>()))
        }
        "mailboxes" => mailboxes(),
        "list" => list(rest),
        "search" => search(rest),
        "read" => read(rest),
        "save" => save(rest),
        "draft" => compose_cmd(rest, cfg, false),
        "send" => compose_cmd(rest, cfg, true),
        "outbox" => Ok(outbox_json()),
        "drafts" => drafts(),
        "cancel" => {
            let a = Args::parse(rest, &[])?;
            let id = a.pos.first().ok_or_else(|| anyhow!("usage: termpost cancel ID"))?;
            let q = outbox::cancel(id)?;
            Ok(json!({"cancelled": q.id, "subject": q.out.subject, "draft": q.draft}))
        }
        "mark" => mark(rest),
        "calendars" => {
            let c = CalSession::open()?;
            Ok(json!(c.calendars.iter().map(|k| json!({
                "id": k.id, "title": k.title, "account": k.source, "color": k.color,
                "writable": k.writable, "default": k.id == c.default,
            })).collect::<Vec<_>>()))
        }
        "events" => events(rest),
        "event" => event_cmd(rest),
        "themes" => Ok(json!(crate::theme::THEMES.iter().map(|(n, d)| json!({"name": n, "description": d})).collect::<Vec<_>>())),
        "agent-guide" => Ok(Value::String(AGENT_GUIDE.to_string())),
        _ => bail!("unknown command {cmd}"),
    }
}

// ---------------------------------------------------------------------------
// mail: read

struct MailDb {
    conn: Connection,
    boxes: Vec<Mailbox>,
    accounts: Vec<Account>,
}

impl MailDb {
    fn open() -> Result<MailDb> {
        let conn = db::open()?;
        let boxes = db::load_mailboxes(&conn)?;
        let accounts = actions::cached_accounts();
        Ok(MailDb { conn, boxes, accounts })
    }
    /// Make sure account names are known (needed to act on messages).
    fn with_accounts(mut self) -> Result<MailDb> {
        if self.accounts.is_empty() {
            self.accounts = actions::accounts().context("asking Mail.app for accounts (is Mail running?)")?;
        }
        Ok(self)
    }
    fn ctx<'a>(&'a self, cfg: &'a Config) -> Ctx<'a> {
        Ctx { conn: &self.conn, boxes: &self.boxes, accounts: &self.accounts, cfg }
    }
    fn mbox(&self, id: i64) -> Option<&Mailbox> {
        self.boxes.iter().find(|b| b.id == id)
    }
    fn account_name(&self, uuid: &str, scheme: &str) -> String {
        if scheme == "local" {
            return "On My Mac".into();
        }
        self.accounts.iter().find(|a| a.id == uuid).map(|a| a.name.clone()).unwrap_or_else(|| uuid.to_string())
    }
    /// Mailboxes left out of `read --thread` (Trash, Junk, Drafts).
    fn trash(&self) -> Vec<i64> {
        self.boxes.iter().filter(|b| matches!(b.role, Role::Trash | Role::Junk | Role::Drafts)).map(|b| b.id).collect()
    }
    fn row(&self, id: &str) -> Result<MsgRow> {
        let id: i64 = id.parse().map_err(|_| anyhow!("message ID must be a number"))?;
        db::load_row(&self.conn, id).map_err(|_| anyhow!("no message with ID {id}"))
    }
    fn row_json(&self, r: &MsgRow) -> Value {
        let mb = self.mbox(r.mailbox);
        json!({
            "id": r.id,
            "date": iso(r.date),
            "from": {"name": r.sender_name, "address": r.sender_addr},
            "subject": r.subject,
            "preview": r.summary.split_whitespace().collect::<Vec<_>>().join(" "),
            "account": mb.map(|b| self.account_name(&b.account, &b.scheme)),
            "mailbox": mb.map(|b| b.path.clone()),
            "unread": !r.read,
            "flagged": r.flagged,
            "answered": r.answered(),
            "attachments": r.attachments(),
            "conversation": r.conversation,
        })
    }
}

fn iso(ts: i64) -> String {
    util::local(ts).format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

fn mailboxes() -> Result<Value> {
    let m = MailDb::open()?;
    Ok(json!(m
        .boxes
        .iter()
        .map(|b| json!({
            "id": b.id,
            "account": m.account_name(&b.account, &b.scheme),
            "path": b.path,
            "role": format!("{:?}", b.role).to_lowercase(),
            "unread": b.unread,
            "total": b.total,
        }))
        .collect::<Vec<_>>()))
}

fn find_mailbox(m: &MailDb, q: &str) -> Result<i64> {
    if let Ok(id) = q.parse::<i64>() {
        return m.mbox(id).map(|b| b.id).ok_or_else(|| anyhow!("no mailbox {id}"));
    }
    let ql = q.to_lowercase();
    let full = |b: &Mailbox| format!("{}/{}", m.account_name(&b.account, &b.scheme), b.path);
    let hits: Vec<&Mailbox> = m.boxes.iter().filter(|b| full(b).to_lowercase() == ql).collect();
    let hits = if hits.is_empty() {
        m.boxes.iter().filter(|b| b.path.to_lowercase() == ql || b.name.to_lowercase() == ql).collect()
    } else {
        hits
    };
    match hits.len() {
        1 => Ok(hits[0].id),
        0 => bail!("no mailbox '{q}' — see `termpost mailboxes`"),
        _ => bail!(
            "'{q}' is ambiguous: {} — use \"Account/Path\" or the ID",
            hits.iter().map(|b| format!("{} ({})", full(b), b.id)).collect::<Vec<_>>().join(", ")
        ),
    }
}

fn list(rest: &[String]) -> Result<Value> {
    let a = Args::parse(rest, &["mailbox", "limit", "query"])?;
    let m = MailDb::open()?;
    let scope = if let Some(q) = a.get("mailbox") {
        Scope::Mailbox(find_mailbox(&m, q)?)
    } else if a.flag("unread") {
        Scope::Unread
    } else if a.flag("flagged") {
        Scope::Flagged
    } else if a.flag("sent") {
        Scope::AllSent
    } else if a.flag("drafts") {
        Scope::AllDrafts
    } else if a.flag("all") {
        Scope::Everywhere
    } else {
        Scope::AllInboxes
    };
    let only = a.flag("attachments");
    let mut rows = db::load_messages_with(&m.conn, &scope, &m.boxes, a.get("query").unwrap_or(""), a.num("limit", 30)?, only)?;
    msg::fix_attachments(&mut rows, &m.boxes);
    if only {
        rows.retain(|r| r.att > 0);
    }
    Ok(json!(rows.iter().map(|r| m.row_json(r)).collect::<Vec<_>>()))
}

fn search(rest: &[String]) -> Result<Value> {
    let a = Args::parse(rest, &["limit"])?;
    if a.pos.is_empty() {
        bail!("usage: termpost search TEXT");
    }
    let m = MailDb::open()?;
    let mut rows = db::load_messages(&m.conn, &Scope::Everywhere, &m.boxes, &a.pos.join(" "), a.num("limit", 50)?)?;
    msg::fix_attachments(&mut rows, &m.boxes);
    Ok(json!(rows.iter().map(|r| m.row_json(r)).collect::<Vec<_>>()))
}

fn message_json(m: &MailDb, r: &MsgRow) -> Value {
    let mut v = m.row_json(r);
    let parsed = m.mbox(r.mailbox).and_then(|mb| msg::load(r.id, mb));
    let rc = db::recipients(&m.conn, r.id).unwrap_or_default();
    let people = |l: &[(String, String)]| l.iter().map(|(n, a)| json!({"name": n, "address": a})).collect::<Vec<_>>();
    match parsed {
        Some(p) => {
            v["to"] = json!(people(if p.to.is_empty() { &rc.to } else { &p.to }));
            v["cc"] = json!(people(if p.cc.is_empty() { &rc.cc } else { &p.cc }));
            if !p.reply_to.is_empty() {
                v["reply_to"] = json!(people(&p.reply_to));
            }
            v["body"] = json!(msg::body_text(&p, 100));
            v["attachment_files"] = json!(p.attachments.iter().map(|x| json!({"name": x.name, "size": x.size, "type": x.mime})).collect::<Vec<_>>());
            v["message_id"] = json!(p.message_id);
            if p.partial {
                v["partial"] = json!(true);
            }
        }
        None => {
            v["to"] = json!(people(&rc.to));
            v["cc"] = json!(people(&rc.cc));
            v["body"] = Value::Null;
            v["note"] = json!("Mail.app hasn't downloaded this message's body yet");
        }
    }
    v
}

fn read(rest: &[String]) -> Result<Value> {
    let a = Args::parse(rest, &[])?;
    let id = a.pos.first().ok_or_else(|| anyhow!("usage: termpost read ID [--thread]"))?;
    let m = MailDb::open()?;
    let row = m.row(id)?;
    if a.flag("thread") && row.conversation != 0 {
        let mut rows = db::conversation(&m.conn, row.conversation, &m.trash(), row.id)?;
        rows.reverse(); // oldest first, like reading a thread
        return Ok(json!(rows.iter().map(|r| message_json(&m, r)).collect::<Vec<_>>()));
    }
    Ok(message_json(&m, &row))
}

fn save(rest: &[String]) -> Result<Value> {
    let a = Args::parse(rest, &["name", "to"])?;
    let id = a.pos.first().ok_or_else(|| anyhow!("usage: termpost save ID [--name FILE] [--to DIR]"))?;
    let m = MailDb::open()?;
    let row = m.row(id)?;
    let mb = m.mbox(row.mailbox).ok_or_else(|| anyhow!("mailbox of message {id} not found"))?.clone();
    let p = msg::load(row.id, &mb).ok_or_else(|| anyhow!("Mail.app hasn't downloaded message {id} yet"))?;
    let dir = match a.get("to") {
        Some(d) => std::path::PathBuf::from(d),
        None => msg::downloads_dir(&Config::load().0),
    };
    let atts: Vec<_> = p.attachments.iter().filter(|x| a.get("name").map(|n| n == x.name).unwrap_or(true)).collect();
    if atts.is_empty() {
        bail!("{}", if a.get("name").is_some() { "no attachment by that name" } else { "message has no attachments" });
    }
    let mut saved = Vec::new();
    for x in atts {
        let path = if msg::materialize_attachment(row.id, &mb, x).is_some() {
            msg::save_attachment(row.id, &mb, x, &dir)?
        } else {
            // not downloaded yet: Mail fetches and saves it
            let m = MailDb::open()?.with_accounts()?;
            let cfg = Config::default();
            let r = m.ctx(&cfg).msg_ref(&row, false).ok_or_else(|| anyhow!("can't reference message {id} in Mail.app"))?;
            std::fs::create_dir_all(&dir)?;
            let dest = msg::free_path(&dir, &x.name, None);
            actions::save_attachment_via_mail(&r, &x.name, &dest)?;
            dest
        };
        let size = std::fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(x.size);
        saved.push(json!({"name": x.name, "path": path.display().to_string(), "size": size}));
    }
    Ok(json!({"saved": saved}))
}

fn mark(rest: &[String]) -> Result<Value> {
    let a = Args::parse(rest, &[])?;
    let id = a.pos.first().ok_or_else(|| anyhow!("usage: termpost mark ID --read|--unread|--flag|--unflag"))?;
    let m = MailDb::open()?.with_accounts()?;
    let cfg = Config::default();
    let row = m.row(id)?;
    let r = m.ctx(&cfg).msg_ref(&row, true).ok_or_else(|| anyhow!("can't reference message {id} in Mail.app"))?;
    let mut done = vec![];
    for (flag, f) in [("read", 0), ("unread", 1), ("flag", 2), ("unflag", 3)] {
        if a.flag(flag) {
            match f {
                0 | 1 => actions::set_read(std::slice::from_ref(&r), f == 0)?,
                _ => actions::set_flag(std::slice::from_ref(&r), f == 2)?,
            };
            done.push(flag);
        }
    }
    if done.is_empty() {
        bail!("say what to do: --read, --unread, --flag or --unflag");
    }
    Ok(json!({"id": row.id, "done": done}))
}

// ---------------------------------------------------------------------------
// mail: write

fn addr_list(a: &Args, k: &str) -> Vec<(String, String)> {
    a.all(k).iter().flat_map(|v| compose::parse_list(v)).collect()
}

/// Add `extra` to `list`, skipping addresses already in `list` or `also`
/// (compared without case).
fn add_addrs(list: &mut Vec<(String, String)>, also: &[(String, String)], extra: Vec<(String, String)>) {
    for (n, a) in extra {
        let seen = |l: &[(String, String)]| l.iter().any(|x| x.1.eq_ignore_ascii_case(&a));
        if !seen(list) && !seen(also) {
            list.push((n, a));
        }
    }
}

fn compose_cmd(rest: &[String], cfg: &Config, send: bool) -> Result<Value> {
    let a = Args::parse(
        rest,
        &["to", "cc", "bcc", "subject", "body", "body-file", "attach", "from", "reply", "reply-all", "forward", "file", "delay", "at", "draft"],
    )?;
    // --draft: a Mail.app draft (numeric ID) or a termpost draft file.
    let existing = match a.get("draft") {
        Some(v) if v.parse::<i64>().is_ok() => {
            let m = MailDb::open()?.with_accounts()?;
            let row = m.row(v)?;
            let t = m.ctx(cfg).import_mail_draft(&row, &actions::mail_signatures())?;
            Some((compose::write_draft(t)?, true))
        }
        Some(path) => Some((compose::load_draft(&compose::expand(path)).with_context(|| format!("reading draft {path}"))?, false)),
        None => None,
    };
    let generated = existing.as_ref().map(|e| e.1).unwrap_or(true);
    let mut draft = match existing {
        Some((d, _)) => d,
        None => build_draft(&a, cfg)?,
    };
    if let Some(f) = a.get("file") {
        // A complete draft from the caller replaces the text (meta kept).
        let text = compose::read_text(&compose::expand(f)).with_context(|| format!("reading {f}"))?;
        std::fs::write(&draft.path, &text)?;
        draft.original = text;
    }
    finish_compose(&a, cfg, send, draft, generated)
}

/// The draft described by the compose options.
fn build_draft(a: &Args, cfg: &Config) -> Result<compose::Draft> {
    let body = match (a.get("body"), a.get("body-file")) {
        (Some("-"), _) | (_, Some("-")) => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            Some(s)
        }
        (Some(b), _) => Some(b.replace("\\n", "\n")),
        (None, Some(p)) => Some(compose::read_text(&compose::expand(p)).with_context(|| format!("reading {p}"))?),
        (None, None) => None,
    };
    let reference = [("reply", "reply"), ("reply-all", "replyall"), ("forward", "forward")]
        .into_iter()
        .find_map(|(opt, kind)| a.get(opt).map(|id| (kind, id.to_string())));

    let m = MailDb::open()?;
    let m = if reference.is_some() || a.get("from").is_none() { m.with_accounts()? } else { m };
    let ctx = m.ctx(cfg);

    let mut t = Template::new("new", String::new());
    if let Some((kind, id)) = &reference {
        let row = m.row(id)?;
        let mb = m.mbox(row.mailbox).ok_or_else(|| anyhow!("unknown mailbox"))?;
        let parsed = msg::load(row.id, mb).unwrap_or_default();
        let p = ctx.prepare(&row, &parsed, kind)?;
        t = Template::new(kind, p.from);
        t.meta = p.meta;
        t.to = p.to;
        t.cc = p.cc;
        t.subject = p.subject;
        if !a.flag("no-quote") {
            t.body = p.quoted;
        }
    } else {
        t.from = ctx.from_for_account(None);
    }
    if let Some(f) = a.get("from") {
        t.from = f.to_string();
    }
    // With --reply/--reply-all/--forward, --to and --cc add to the recipients
    // filled in from the original; --replace-to / --replace-cc set them outright.
    for (k, cc) in [("to", false), ("cc", true)] {
        let extra = addr_list(a, k);
        if extra.is_empty() && !a.flag(&format!("replace-{k}")) {
            continue;
        }
        let (list, other) = if cc { (&mut t.cc, &t.to) } else { (&mut t.to, &t.cc) };
        if reference.is_none() || a.flag(&format!("replace-{k}")) {
            list.clear();
        }
        add_addrs(list, other, extra);
    }
    t.bcc = addr_list(&a, "bcc");
    if let Some(s) = a.get("subject") {
        t.subject = s.to_string();
    }
    for p in a.all("attach") {
        let path = compose::expand(p);
        if !path.exists() {
            bail!("attachment not found: {}", path.display());
        }
        t.attach.push(std::fs::canonicalize(&path)?.display().to_string());
    }
    if !a.flag("no-signature") {
        t.signature = ctx.signature_for(&t.from);
    }
    t.text = body.unwrap_or_default();
    compose::write_draft(t)
}

fn finish_compose(a: &Args, cfg: &Config, send: bool, draft: compose::Draft, generated: bool) -> Result<Value> {
    if !send {
        if a.flag("open") {
            let mut o = compose::parse_draft(&draft)?;
            o.visible = true;
            actions::send(&o, cfg.native_send())?;
            compose::discard(&draft.path);
            return Ok(json!({"opened_in_mail": true, "subject": o.subject}));
        }
        if a.flag("save-to-mail") {
            let mut o = compose::parse_draft(&draft)?;
            o.save_only = true;
            let m = MailDb::open()?;
            let before: HashSet<i64> = db::load_messages(&m.conn, &Scope::AllDrafts, &m.boxes, "", 500)?.iter().map(|r| r.id).collect();
            actions::send(&o, cfg.native_send())?;
            compose::discard(&draft.path);
            // the new draft's id, once Mail has indexed it
            let mut id = None;
            for _ in 0..50 {
                let m = MailDb::open()?;
                id = db::load_messages(&m.conn, &Scope::AllDrafts, &m.boxes, "", 50)?.into_iter().find(|r| !before.contains(&r.id) && r.subject == o.subject).map(|r| r.id);
                if id.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            return Ok(json!({
                "saved_to_mail": true,
                "id": id,
                "subject": o.subject,
                "to": o.to.iter().map(|x| x.1.clone()).collect::<Vec<_>>(),
                "cc": o.cc.iter().map(|x| x.1.clone()).collect::<Vec<_>>(),
                "bcc": o.bcc.iter().map(|x| x.1.clone()).collect::<Vec<_>>(),
                "note": if id.is_some() { "In Mail's Drafts folder. `termpost send --draft <id>` sends it." } else { "Saved in Mail; it hasn't shown up in the Drafts index yet, see `termpost drafts`." },
            }));
        }
        let o = compose::parse_draft(&draft).ok();
        return Ok(json!({
            "draft": draft.path,
            "subject": o.as_ref().map(|o| o.subject.clone()),
            "to": o.as_ref().map(|o| o.to.iter().map(|x| x.1.clone()).collect::<Vec<_>>()),
            "cc": o.as_ref().map(|o| o.cc.iter().map(|x| x.1.clone()).collect::<Vec<_>>()),
            "bcc": o.as_ref().map(|o| o.bcc.iter().map(|x| x.1.clone()).collect::<Vec<_>>()),
            "note": "Edit the file if needed, then `termpost send --draft <path>` — or resume it in the TUI with <Space>d.",
        }));
    }

    let o = match compose::parse_draft(&draft) {
        Ok(o) => o,
        Err(e) => {
            if generated {
                compose::discard(&draft.path);
            }
            return Err(e);
        }
    };
    let now = chrono::Utc::now().timestamp();
    let due = match (a.get("at"), a.get("delay")) {
        (Some(at), _) => cal::template::parse_when(at, false)?,
        (None, Some(d)) => now + d.parse::<i64>().map_err(|_| anyhow!("--delay wants seconds"))?,
        (None, None) => now + outbox::default_delay(cfg) as i64,
    };
    let q = outbox::enqueue(o, Some(draft.path.clone()), due, "cli")?;
    let mut v = json!({
        "queued": q.id,
        "sends_at": iso(q.due),
        "delay_seconds": (q.due - now).max(0),
        "from": q.out.from,
        "to": q.out.to.iter().chain(&q.out.cc).chain(&q.out.bcc).map(|x| x.1.clone()).collect::<Vec<_>>(),
        "subject": q.out.subject,
        "undo": format!("termpost cancel {}", q.id),
    });
    if a.flag("wait") {
        let deadline = Instant::now() + Duration::from_secs((q.due - now).max(0) as u64 + 120);
        loop {
            match outbox::state(&q.id) {
                outbox::State::Queued | outbox::State::Sending if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(300)),
                outbox::State::Failed(e) => {
                    v["status"] = json!("failed");
                    v["error"] = json!(e);
                    break;
                }
                st => {
                    v["status"] = json!(st.label());
                    break;
                }
            }
        }
    } else {
        v["status"] = json!("queued");
    }
    Ok(v)
}

fn drafts() -> Result<Value> {
    let mut out: Vec<Value> = compose::list_drafts()
        .into_iter()
        .map(|(p, subj, to, cc)| json!({"source": "termpost", "draft": p, "subject": subj, "to": to, "cc": cc}))
        .collect();
    let m = MailDb::open()?;
    for r in db::load_messages(&m.conn, &Scope::AllDrafts, &m.boxes, "", 100)? {
        let mb = m.mbox(r.mailbox);
        // the draft's own headers: Mail's index files a draft's Cc under To
        let (to, cc) = match mb.and_then(|b| msg::load(r.id, b)).filter(|p| !p.to.is_empty() || !p.cc.is_empty()) {
            Some(p) => (p.to, p.cc),
            None => {
                let rc = db::recipients(&m.conn, r.id).unwrap_or_default();
                (rc.to, rc.cc)
            }
        };
        let (to, cc): (Vec<String>, Vec<String>) = (to.into_iter().map(|x| x.1).collect(), cc.into_iter().map(|x| x.1).collect());
        out.push(json!({
            "source": "mail",
            "id": r.id,
            "date": iso(r.date),
            "account": mb.map(|b| m.account_name(&b.account, &b.scheme)),
            "subject": r.subject,
            "to": to,
            "cc": cc,
        }));
    }
    Ok(json!(out))
}

fn outbox_json() -> Value {
    json!(outbox::list()
        .into_iter()
        .map(|(q, st)| {
            let mut v = json!({
                "id": q.id,
                "status": st.label(),
                "sends_at": iso(q.due),
                "subject": q.out.subject,
                "to": q.out.to.iter().map(|x| x.1.clone()).collect::<Vec<_>>(),
                "source": q.source,
            });
            if let outbox::State::Failed(e) = st {
                v["error"] = json!(e);
            }
            v
        })
        .collect::<Vec<_>>())
}

// ---------------------------------------------------------------------------
// calendar

struct CalSession {
    client: CalClient,
    rx: Receiver<AppMsg>,
    calendars: Vec<Calendar>,
    default: String,
}

impl CalSession {
    fn open() -> Result<CalSession> {
        let (tx, rx) = channel();
        let client = CalClient::spawn(tx)?;
        let mut s = CalSession { client, rx, calendars: vec![], default: String::new() };
        s.wait(Duration::from_secs(60), |m| match m {
            CalMsg::Ready { granted: true, .. } => Some(Ok(())),
            CalMsg::Ready { granted: false, error } => Some(Err(anyhow!("no calendar access {error} — allow it in System Settings → Privacy & Security → Calendars"))),
            _ => None,
        })??;
        s.client.calendars();
        let (cals, def) = s.wait(Duration::from_secs(10), |m| match m {
            CalMsg::Calendars { calendars, default } => Some((calendars, default)),
            _ => None,
        })?;
        s.calendars = cals;
        s.default = def;
        Ok(s)
    }

    fn wait<T>(&mut self, timeout: Duration, mut f: impl FnMut(CalMsg) -> Option<T>) -> Result<T> {
        let end = Instant::now() + timeout;
        loop {
            let left = end.checked_duration_since(Instant::now()).ok_or_else(|| anyhow!("calendar helper timed out"))?;
            match self.rx.recv_timeout(left) {
                Ok(AppMsg::Cal(CalMsg::Died(e))) => bail!("calendar helper: {e}"),
                Ok(AppMsg::Cal(m)) => {
                    if let Some(v) = f(m) {
                        return Ok(v);
                    }
                }
                Ok(_) => {}
                Err(_) => bail!("calendar helper timed out"),
            }
        }
    }

    fn done(&mut self, cmd: &str) -> Result<()> {
        let cmd = cmd.to_string();
        self.wait(Duration::from_secs(15), |m| match m {
            CalMsg::Done { cmd: c, ok, error } if c == cmd => Some(if ok { Ok(()) } else { Err(anyhow!(error)) }),
            _ => None,
        })?
    }

    fn cal_title(&self, id: &str) -> String {
        self.calendars.iter().find(|c| c.id == id).map(cal::template::cal_label).unwrap_or_default()
    }

    fn event_json(&self, e: &Event) -> Value {
        let (start, end) = if e.all_day {
            (util::local(e.start_ts()).format("%Y-%m-%d").to_string(), util::local(e.end_ts()).format("%Y-%m-%d").to_string())
        } else {
            (iso(e.start_ts()), iso(e.end_ts()))
        };
        let mut v = json!({
            "id": e.id,
            "title": e.title,
            "calendar": self.cal_title(&e.cal),
            "start": start,
            "end": end,
            "all_day": e.all_day,
            "location": e.location,
            "notes": e.notes,
            "url": e.url,
            "recurring": e.recurring,
            "occurrence": e.occurrence,
        });
        if let Some(o) = &e.organizer {
            v["organizer"] = json!(o);
        }
        if !e.attendees.is_empty() {
            v["attendees"] = json!(e.attendees);
            v["my_status"] = json!(e.my_status());
        }
        v
    }
}

fn events(rest: &[String]) -> Result<Value> {
    let a = Args::parse(rest, &["from", "to", "days"])?;
    let from = cal::template::parse_when(a.get("from").unwrap_or("today"), true)?;
    let to = match (a.get("to"), a.get("days")) {
        (Some(t), _) => cal::template::parse_when(t, true)? + 86400,
        (None, Some(d)) => from + 86400 * d.parse::<i64>().map_err(|_| anyhow!("--days wants a number"))?,
        (None, None) => from + 86400 * 7,
    };
    let mut s = CalSession::open()?;
    s.client.events(from, to);
    let mut evs = s.wait(Duration::from_secs(15), |m| match m {
        CalMsg::Events { events, .. } => Some(events),
        _ => None,
    })?;
    evs.sort_by(|x, y| x.start.partial_cmp(&y.start).unwrap_or(std::cmp::Ordering::Equal));
    Ok(json!(evs.iter().map(|e| s.event_json(e)).collect::<Vec<_>>()))
}

fn event_cmd(rest: &[String]) -> Result<Value> {
    let sub = rest.first().map(String::as_str).unwrap_or("");
    let rest = rest.get(1..).unwrap_or(&[]);
    match sub {
        "add" | "new" | "create" => {
            let a = Args::parse(rest, &["title", "start", "end", "calendar", "location", "notes", "url", "alerts"])?;
            let title = a.get("title").ok_or_else(|| anyhow!("--title is required"))?;
            let start = a.get("start").ok_or_else(|| anyhow!("--start is required"))?;
            let mut s = CalSession::open()?;
            let cal = match a.get("calendar") {
                Some(c) => c.to_string(),
                None => s.calendars.iter().find(|c| c.id == s.default).map(cal::template::cal_label).unwrap_or_default(),
            };
            let text = format!(
                "Title: {title}\nCalendar: {cal}\nStart: {start}\nEnd: {}\nAll-day: {}\nLocation: {}\nURL: {}\nAlerts: {}\n\n{}",
                a.get("end").unwrap_or(""),
                if a.flag("all-day") { "yes" } else { "no" },
                a.get("location").unwrap_or(""),
                a.get("url").unwrap_or(""),
                a.get("alerts").unwrap_or(""),
                a.get("notes").unwrap_or("").replace("\\n", "\n"),
            );
            let fields = cal::template::parse_str(&text, &s.calendars)?;
            s.client.create(fields.clone());
            s.done("create")?;
            let when = |k: &str| fields[k].as_f64().map(|t| iso(t as i64));
            Ok(json!({"created": title, "calendar": cal, "start": when("start"), "end": when("end")}))
        }
        "delete" | "rm" => {
            let a = Args::parse(rest, &["occurrence"])?;
            let id = a.pos.first().ok_or_else(|| anyhow!("usage: termpost event delete ID [--occurrence TS] [--future]"))?;
            let occ: f64 = a.get("occurrence").map(|o| o.parse().unwrap_or(0.0)).unwrap_or(0.0);
            let mut s = CalSession::open()?;
            s.client.delete_id(id, occ, a.flag("future"));
            s.done("delete")?;
            Ok(json!({"deleted": id}))
        }
        _ => bail!("usage: termpost event add|delete … (see termpost --help)"),
    }
}
