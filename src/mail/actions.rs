//! Write operations go through Mail.app itself (JavaScript for Automation),
//! so authentication, sync and server-side semantics stay Apple's problem.
//! Every call here blocks for ~100–500 ms and must run off the UI thread.

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::{io::Write, path::PathBuf, process::Command};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub full_name: String,
    pub emails: Vec<String>,
}

/// A message reference Mail.app understands: account name + mailbox path + id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MsgRef {
    pub id: i64,
    pub account: String, // "" for "On My Mac"
    pub mailbox: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutKind {
    New,
    Reply,
    ReplyAll,
    Forward,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outgoing {
    pub kind: OutKind,
    #[serde(rename = "ref")]
    pub reference: Option<MsgRef>,
    pub from: String,
    pub to: Vec<(String, String)>,
    pub cc: Vec<(String, String)>,
    pub bcc: Vec<(String, String)>,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<PathBuf>,
    /// Open the message in Mail.app instead of sending it.
    pub visible: bool,
}

pub fn run_jxa(script: &str) -> Result<String> {
    let mut child = Command::new("osascript")
        .args(["-l", "JavaScript", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(script.as_bytes())?;
    let out = child.wait_with_output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(anyhow!(err.trim_start_matches("execution error: ").to_string()))
    }
}

const PRELUDE: &str = r#"
const M = Application("Mail");
function box(account, path) {
  return account === "" ? M.mailboxes.byName(path) : M.accounts.byName(account).mailboxes.byName(path);
}
function msg(r) { return box(r.account, r.mailbox).messages.byId(r.id); }
function each(refs, f) {
  let ok = 0, err = "";
  for (const r of refs) { try { f(msg(r)); ok++; } catch (e) { err = String(e); } }
  if (ok === 0 && err) throw new Error(err);
  return ok;
}
"#;

fn script(params: &impl Serialize, body: &str) -> String {
    let json = serde_json::to_string(params).unwrap_or_else(|_| "null".into());
    format!("{PRELUDE}\nconst P = {json};\n{body}")
}

pub fn list_accounts() -> Result<Vec<Account>> {
    let out = run_jxa(
        r#"const M = Application("Mail");
JSON.stringify(M.accounts().map(a => ({id: a.id(), name: a.name(), full_name: a.fullName(), emails: a.emailAddresses()})));"#,
    )?;
    Ok(serde_json::from_str(&out)?)
}

fn accounts_cache() -> PathBuf {
    crate::config::cache_dir().join("accounts.json")
}

/// Accounts as last reported by Mail.app (instant; may be empty on first run).
pub fn cached_accounts() -> Vec<Account> {
    std::fs::read_to_string(accounts_cache()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_accounts(a: &[Account]) {
    if let Ok(s) = serde_json::to_string(a) {
        let _ = std::fs::write(accounts_cache(), s);
    }
}

/// Cached accounts, or ask Mail.app (and cache) when there are none yet.
pub fn accounts() -> Result<Vec<Account>> {
    let c = cached_accounts();
    if !c.is_empty() {
        return Ok(c);
    }
    let a = list_accounts()?;
    save_accounts(&a);
    Ok(a)
}

pub fn set_read(refs: &[MsgRef], read: bool) -> Result<String> {
    run_jxa(&script(&(refs, read), "String(each(P[0], m => { m.readStatus = P[1]; }));"))
}

pub fn set_flag(refs: &[MsgRef], flagged: bool) -> Result<String> {
    run_jxa(&script(&(refs, flagged), "String(each(P[0], m => { m.flaggedStatus = P[1]; }));"))
}

pub fn delete(refs: &[MsgRef]) -> Result<String> {
    run_jxa(&script(&refs, "String(each(P, m => M.delete(m)));"))
}

pub fn move_to(refs: &[MsgRef], account: &str, path: &str) -> Result<String> {
    run_jxa(&script(&(refs, account, path), "const dest = box(P[1], P[2]); String(each(P[0], m => M.move(m, {to: dest})));"))
}

pub fn check_mail() -> Result<String> {
    run_jxa("Application('Mail').checkForNewMail(); 'ok'")
}

pub fn send(o: &Outgoing) -> Result<String> {
    let body = r#"
let o;
if (P.kind === "new") {
  o = M.OutgoingMessage({subject: P.subject, content: P.body, visible: P.visible});
  M.outgoingMessages.push(o);
} else {
  const m = msg(P.ref);
  o = P.kind === "forward"
    ? M.forward(m, {openingWindow: P.visible})
    : M.reply(m, {openingWindow: P.visible, replyToAll: P.kind === "replyall"});
  for (const list of [o.toRecipients, o.ccRecipients, o.bccRecipients]) {
    list().forEach(x => M.delete(x));
  }
  o.subject = P.subject;
  // Mail ignores `content =` on replies/forwards; inserting a paragraph works.
  o.content.paragraphs.push(M.Paragraph({}, P.body));
}
if (P.from) o.sender = P.from;
for (const [n, a] of P.to) o.toRecipients.push(M.ToRecipient({address: a, name: n}));
for (const [n, a] of P.cc) o.ccRecipients.push(M.CcRecipient({address: a, name: n}));
for (const [n, a] of P.bcc) o.bccRecipients.push(M.BccRecipient({address: a, name: n}));
for (const f of P.attachments) o.content.attachments.push(M.Attachment({fileName: Path(f)}));
if (P.visible) { M.activate(); "opened" } else { o.send(); "sent" }
"#;
    run_jxa(&script(o, body))
}

/// Open a message in Mail.app via its message: URL.
pub fn open_in_mail(message_id_header: &str) -> Result<()> {
    let id = message_id_header.trim().trim_start_matches('<').trim_end_matches('>');
    let enc: String = id
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'@' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    Command::new("open").arg(format!("message:%3C{enc}%3E")).status()?;
    Ok(())
}

pub fn open_path(p: &std::path::Path) -> Result<()> {
    Command::new("open").arg(p).status()?;
    Ok(())
}
