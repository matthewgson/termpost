//! Shared by the TUI and the CLI: who a reply goes to, which address it comes
//! from, and how the quoted/forwarded text looks.

use super::{
    actions::{Account, MsgRef},
    compose::{self, DraftMeta, Template},
    db::{self, Mailbox, MsgRow, Role},
    msg::{self, Parsed},
};
use crate::{config::Config, util};
use rusqlite::Connection;

pub struct Ctx<'a> {
    pub conn: &'a Connection,
    pub boxes: &'a [Mailbox],
    pub accounts: &'a [Account],
    pub cfg: &'a Config,
}

/// A reply/forward ready to be written as a draft.
pub struct Prepared {
    pub meta: DraftMeta,
    pub from: String,
    pub to: Vec<(String, String)>,
    pub cc: Vec<(String, String)>,
    pub subject: String,
    /// "On …, X wrote:" + quote, or the forwarded message.
    pub quoted: String,
}

impl<'a> Ctx<'a> {
    pub fn mbox(&self, id: i64) -> Option<&'a Mailbox> {
        self.boxes.iter().find(|b| b.id == id)
    }

    pub fn account_name(&self, uuid: &str) -> Option<&'a str> {
        self.accounts.iter().find(|a| a.id == uuid).map(|a| a.name.as_str())
    }

    pub fn my_addresses(&self) -> Vec<String> {
        self.accounts.iter().flat_map(|a| a.emails.iter().map(|e| e.to_lowercase())).collect()
    }

    /// How Mail.app's scripting interface addresses this message.
    pub fn msg_ref(&self, row: &MsgRow, prefer_inbox: bool) -> Option<MsgRef> {
        let mb = self.mbox(row.mailbox)?;
        let account = if mb.scheme == "local" { String::new() } else { self.account_name(&mb.account)?.to_string() };
        let mut path = mb.path.clone();
        if prefer_inbox && mb.role == Role::AllMail {
            // Gmail: the message lives in All Mail; act on it through its Inbox label.
            let inbox = self.boxes.iter().find(|b| b.account == mb.account && b.role == Role::Inbox);
            let in_inbox = inbox
                .map(|ib| {
                    self.conn
                        .query_row("SELECT 1 FROM labels WHERE message_id = ? AND mailbox_id = ?", [row.id, ib.id], |_| Ok(()))
                        .is_ok()
                })
                .unwrap_or(false);
            if let (Some(ib), true) = (inbox, in_inbox) {
                path = ib.path.clone();
            }
        }
        Some(MsgRef { id: row.id, account, mailbox: path })
    }

    /// Default From for an account (or for new mail when `uuid` is None).
    pub fn from_for_account(&self, uuid: Option<&str>) -> String {
        if uuid.is_none() {
            if let Some(df) = &self.cfg.default_from {
                return df.clone();
            }
        }
        let acct = uuid.and_then(|u| self.accounts.iter().find(|a| a.id == u)).or_else(|| self.accounts.first());
        acct.map(|a| compose::fmt_addr(&a.full_name, a.emails.first().map(String::as_str).unwrap_or(""))).unwrap_or_default()
    }

    pub fn signature_for(&self, from: &str) -> Option<String> {
        let addr = compose::parse_list(from).first().map(|x| x.1.to_lowercase()).unwrap_or_default();
        self.cfg.signatures.iter().find(|(k, _)| k.to_lowercase() == addr).map(|(_, v)| v.trim_end().to_string())
    }

    /// kind: "reply" | "replyall" | "forward"
    pub fn prepare(&self, row: &MsgRow, parsed: &Parsed, kind: &str) -> anyhow::Result<Prepared> {
        let mb = self.mbox(row.mailbox).ok_or_else(|| anyhow::anyhow!("unknown mailbox"))?;
        let rf = self
            .msg_ref(row, false)
            .ok_or_else(|| anyhow::anyhow!("can't reference this message in Mail.app (account names not loaded yet?)"))?;
        let mine = self.my_addresses();
        let rc = db::recipients(self.conn, row.id).unwrap_or_default();
        // Reply from whichever of my addresses received it, else the account default.
        let acct = self.accounts.iter().find(|a| a.id == mb.account);
        let received_as = rc.to.iter().chain(rc.cc.iter()).find(|(_, a)| mine.contains(&a.to_lowercase())).map(|(_, a)| a.clone());
        let from = match (acct, received_as) {
            (Some(a), Some(addr)) => compose::fmt_addr(&a.full_name, &addr),
            _ => self.from_for_account(Some(&mb.account)),
        };
        let sender = if parsed.from.is_empty() { vec![(row.sender_name.clone(), row.sender_addr.clone())] } else { parsed.from.clone() };
        let to_list = if !parsed.reply_to.is_empty() { parsed.reply_to.clone() } else { sender.clone() };
        let i_sent_it = sender.iter().any(|(_, a)| mine.contains(&a.to_lowercase()));
        let (mut to, mut cc): (Vec<(String, String)>, Vec<(String, String)>) = match kind {
            "forward" => (vec![], vec![]),
            _ if i_sent_it => (if parsed.to.is_empty() { rc.to.clone() } else { parsed.to.clone() }, vec![]),
            _ => (to_list, vec![]),
        };
        if kind == "replyall" {
            let all_to = if parsed.to.is_empty() { rc.to.clone() } else { parsed.to.clone() };
            let all_cc = if parsed.cc.is_empty() { rc.cc.clone() } else { parsed.cc.clone() };
            for x in all_to.into_iter().chain(all_cc) {
                if !mine.contains(&x.1.to_lowercase()) && !to.iter().chain(cc.iter()).any(|y| y.1.eq_ignore_ascii_case(&x.1)) {
                    cc.push(x);
                }
            }
        }
        to.retain(|x| !x.1.is_empty());
        let subj = if parsed.subject.is_empty() { row.subject.clone() } else { parsed.subject.clone() };
        let date = if parsed.date != 0 { parsed.date } else { row.date };
        let text = msg::body_text(parsed, 76);
        let (subject, quoted) = if kind == "forward" {
            let l = subj.to_lowercase();
            let s = if l.starts_with("fwd:") || l.starts_with("fw:") { subj.clone() } else { format!("Fwd: {subj}") };
            let b = format!(
                "---------- Forwarded message ----------\nFrom: {}\nDate: {}\nSubject: {}\nTo: {}\n\n{}",
                compose::fmt_list(&sender),
                util::long_date(date),
                subj,
                compose::fmt_list(&parsed.to),
                text.trim()
            );
            (s, b)
        } else {
            let s = if subj.to_lowercase().starts_with("re:") { subj.clone() } else { format!("Re: {subj}") };
            let who = sender.first().map(|(n, a)| compose::fmt_addr(n, a)).unwrap_or_default();
            let b = format!("On {}, {} wrote:\n{}", util::local(date).format("%a, %b %-d, %Y at %-I:%M %p"), who, compose::quote(text.trim()));
            (s, b)
        };
        Ok(Prepared {
            meta: DraftMeta {
                ref_id: Some(rf.id),
                ref_account: Some(rf.account),
                ref_mailbox: Some(rf.mailbox),
                quote_start: quoted.lines().next().map(str::to_string),
                ..DraftMeta::new(kind)
            },
            from,
            to,
            cc,
            subject,
            quoted,
        })
    }

    /// Turn a message in a Mail.app Drafts mailbox into a termpost draft.
    /// Replies are linked back to the original (so Mail threads and quotes
    /// it natively); the Mail draft is deleted once the message is sent.
    pub fn import_mail_draft(&self, row: &MsgRow, signatures: &[String]) -> anyhow::Result<Template> {
        let mb = self.mbox(row.mailbox).ok_or_else(|| anyhow::anyhow!("unknown mailbox"))?;
        if mb.role != Role::Drafts {
            anyhow::bail!("message {} is not in a Drafts mailbox", row.id);
        }
        let parsed = msg::load(row.id, mb).ok_or_else(|| anyhow::anyhow!("Mail.app hasn't stored this draft's contents yet"))?;
        let text = msg::editable_text(&parsed).replace('\u{a0}', " ");
        let original = (!parsed.in_reply_to.is_empty()).then(|| db::find_by_message_id(self.conn, &parsed.in_reply_to)).flatten().or_else(|| {
            let subj = if parsed.subject.is_empty() { &row.subject } else { &parsed.subject };
            if !subj.to_lowercase().starts_with("re:") {
                return None;
            }
            let people: Vec<String> = parsed.to.iter().chain(&parsed.cc).map(|x| x.1.clone()).collect();
            let drafts: Vec<i64> = self.boxes.iter().filter(|b| b.role == Role::Drafts).map(|b| b.id).collect();
            db::find_reply_target(self.conn, subj, &people, &drafts)
        });

        let mut t = Template::new("new", compose::fmt_list(&parsed.from));
        if t.from.is_empty() {
            t.from = self.from_for_account(Some(&mb.account));
        }
        let (own, quote) = match (&original, split_quote(&text)) {
            (Some(_), Some(i)) => (text[..i].to_string(), text[i..].trim_matches('\n').to_string()),
            _ => (text.clone(), String::new()),
        };
        t.text = strip_signature(&own, signatures).trim_matches('\n').to_string();
        if let Some(orig) = &original {
            if let Some(rf) = self.msg_ref(orig, false) {
                t.meta = DraftMeta {
                    ref_id: Some(rf.id),
                    ref_account: Some(rf.account),
                    ref_mailbox: Some(rf.mailbox),
                    quote_start: quote.lines().next().map(str::to_string),
                    ..DraftMeta::new("reply")
                };
                t.body = quote;
            }
        }
        t.meta.mail_draft = self.msg_ref(row, false);
        t.to = parsed.to.clone();
        t.cc = parsed.cc.clone();
        t.bcc = parsed.bcc.clone();
        t.subject = if parsed.subject.is_empty() { row.subject.clone() } else { parsed.subject.clone() };
        for a in &parsed.attachments {
            if let Some(p) = msg::materialize_attachment(row.id, mb, a) {
                t.attach.push(p.display().to_string());
            }
        }
        Ok(t)
    }
}

/// Byte offset of the first quote header ("On …, X wrote:", possibly
/// prefixed with ">" or wrapped over two lines).
fn split_quote(text: &str) -> Option<usize> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut off = 0;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim().trim_start_matches(['>', ' ']);
        let next = lines.get(i + 1).map(|n| n.trim().trim_start_matches(['>', ' '])).unwrap_or("");
        if msg::is_quote_header(t) || (t.starts_with("On ") && next.ends_with("wrote:")) {
            return Some(off);
        }
        off += l.len();
    }
    None
}

/// Drop a trailing copy of one of Mail's signatures (Mail adds it again when
/// sending). Only exact matches (ignoring whitespace) are removed.
fn strip_signature(text: &str, signatures: &[String]) -> String {
    let norm = |s: &str| s.chars().filter(|c| !c.is_whitespace() && *c != '*').collect::<String>();
    let lines: Vec<&str> = text.trim_end().lines().collect();
    for sig in signatures {
        let ns = norm(sig);
        if ns.len() < 8 {
            continue;
        }
        for k in (0..lines.len()).rev() {
            let suffix = norm(&lines[k..].join("\n"));
            if suffix == ns {
                let mut keep = &lines[..k];
                while keep.last().map(|l| l.trim().is_empty() || l.trim() == "--").unwrap_or(false) {
                    keep = &keep[..keep.len() - 1];
                }
                return keep.join("\n");
            }
            if suffix.len() > ns.len() {
                break;
            }
        }
    }
    text.to_string()
}
