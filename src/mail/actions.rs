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
    /// termpost's own quote of the original (replies/forwards). Used only by
    /// the scripted fallback; the native path keeps Mail's own quote.
    #[serde(default)]
    pub quoted: String,
    /// A Mail.app draft this message was resumed from: deleted once sent.
    #[serde(default)]
    pub delete_after: Option<MsgRef>,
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
    if crate::demo::active() {
        return Ok(crate::demo::accounts());
    }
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

/// Mail.app's signatures (plain text), cached for a day.
pub fn mail_signatures() -> Vec<String> {
    if crate::demo::active() {
        return vec![];
    }
    let p = crate::config::cache_dir().join("signatures.json");
    let fresh = std::fs::metadata(&p)
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map(|e| e.as_secs() < 86400).unwrap_or(false))
        .unwrap_or(false);
    if fresh {
        if let Some(v) = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str(&s).ok()) {
            return v;
        }
    }
    let v: Vec<String> = run_jxa(r#"JSON.stringify(Application("Mail").signatures().map(s => s.content()))"#)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if let Ok(s) = serde_json::to_string(&v) {
        let _ = std::fs::write(&p, s);
    }
    v
}

pub fn set_read(refs: &[MsgRef], read: bool) -> Result<String> {
    if crate::demo::active() {
        return crate::demo::set_field(refs, "read", read);
    }
    run_jxa(&script(&(refs, read), "String(each(P[0], m => { m.readStatus = P[1]; }));"))
}

pub fn set_flag(refs: &[MsgRef], flagged: bool) -> Result<String> {
    if crate::demo::active() {
        return crate::demo::set_field(refs, "flagged", flagged);
    }
    run_jxa(&script(&(refs, flagged), "String(each(P[0], m => { m.flaggedStatus = P[1]; }));"))
}

pub fn delete(refs: &[MsgRef]) -> Result<String> {
    if crate::demo::active() {
        return crate::demo::delete(refs);
    }
    run_jxa(&script(&refs, "String(each(P, m => M.delete(m)));"))
}

pub fn move_to(refs: &[MsgRef], account: &str, path: &str) -> Result<String> {
    if crate::demo::active() {
        return crate::demo::move_to(refs, account, path);
    }
    run_jxa(&script(&(refs, account, path), "const dest = box(P[1], P[2]); String(each(P[0], m => M.move(m, {to: dest})));"))
}

pub fn check_mail() -> Result<String> {
    if crate::demo::active() {
        return Ok("ok".into());
    }
    run_jxa("Application('Mail').checkForNewMail(); 'ok'")
}

/// Native composing: Mail.app wraps any text a script assigns to a message
/// in a hidden "cite" blockquote (FB11734014), so recipients' apps show it as
/// quoted. Instead we open Mail's real compose window (reply/forward keep
/// Mail's own quote, threading and signature), paste the text at the top, check
/// it landed exactly, and send. Mail is in front for about half a second;
/// the previous app and the clipboard are restored afterwards.
const NATIVE: &str = r#"
ObjC.import('AppKit');
const SE = Application("System Events");
const norm = s => String(s).replace(/\s+/g, "");
function findWebArea(el, d) {
  if (d > 6) return null;
  let kids = []; try { kids = el.uiElements(); } catch (e) { return null; }
  for (const k of kids) {
    let r = ""; try { r = k.role(); } catch (e) {}
    if (r === "AXWebArea") return k;
    if (r === "AXGroup" || r === "AXScrollArea" || r === "AXSplitGroup") { const f = findWebArea(k, d + 1); if (f) return f; }
  }
  return null;
}
function texts(el, limit) {
  let out = "";
  (function walk(e, d) {
    if (out.length >= limit || d > 14) return;
    let kids = []; try { kids = e.uiElements(); } catch (x) { return; }
    for (const k of kids) {
      if (out.length >= limit) return;
      let r = ""; try { r = k.role(); } catch (x) {}
      if (r === "AXStaticText") { try { out += String(k.value()); } catch (x) {} } else walk(k, d + 1);
    }
  })(el, 0);
  return out;
}
function composeWindow(title) {
  const mp = SE.processes.byName("Mail");
  for (let i = 0; i < 80; i++) {
    try {
      const ws = mp.windows.whose({name: title});
      if (ws.length > 0) { const wa = findWebArea(ws[0], 0); if (wa) return [ws[0], wa]; }
    } catch (e) {}
    delay(0.1);
  }
  throw new Error("compose window not found");
}
function savePB(pb) {
  const items = [], its = pb.pasteboardItems;
  if (!its || its.isNil()) return items;
  for (let i = 0; i < its.count; i++) {
    const it = its.objectAtIndex(i), types = it.types, rec = [];
    for (let j = 0; j < types.count; j++) { const t = types.objectAtIndex(j), d = it.dataForType(t); if (d && !d.isNil()) rec.push([t, d]); }
    items.push(rec);
  }
  return items;
}
function restorePB(pb, items) {
  pb.clearContents;
  if (!items.length) return;
  const arr = $.NSMutableArray.alloc.init;
  for (const rec of items) { const it = $.NSPasteboardItem.alloc.init; for (const [t, d] of rec) it.setDataForType(d, t); arr.addObject(it); }
  pb.writeObjects(arr);
}
function discardWindow(win) {
  try { win.buttons.whose({subrole: "AXCloseButton"})[0].click(); } catch (e) {}
  for (let i = 0; i < 20; i++) { try { if (win.sheets.length > 0) { win.sheets[0].buttons[1].click(); return; } } catch (e) {} delay(0.1); }
}
function nativeInsert(o, text, files, stayInMail) {
  // System Events finds windows by title, every time it touches them. Give
  // this window a unique title while we work in it, so a same-titled window
  // (the draft open in Mail, an earlier reply) can never receive the paste.
  const real = o.subject();
  const tag = "termpost-" + Math.random().toString(36).slice(2, 10);
  o.subject = tag;
  try { pasteInto(o, tag, text, files, stayInMail); }
  finally { try { o.subject = real; } catch (e) {} }
  if (o.subject() !== real) throw new Error("NATIVE_FAILED: couldn't restore the subject");
}
function pasteInto(o, tag, text, files, stayInMail) {
  const [win, body] = composeWindow(tag);
  const before = norm(texts(body, 400)).slice(0, 120);
  const pb = $.NSPasteboard.generalPasteboard;
  const saved = savePB(pb);
  let front = null; try { front = SE.processes.whose({frontmost: true})[0].name(); } catch (e) {}
  try {
    M.activate();
    for (let i = 0; i < 40; i++) { try { if (SE.processes.byName("Mail").frontmost()) break; } catch (e) {} delay(0.05); }
    try { win.actions.byName("AXRaise").perform(); } catch (e) {}
    body.focused = true; delay(0.1);
    if (files.length) {
      // attachments first (they end up between the text and the signature)
      const urls = $.NSMutableArray.alloc.init;
      for (const f of files) urls.addObject($.NSURL.fileURLWithPath(f));
      pb.clearContents; pb.writeObjects(urls);
      SE.keyCode(126, {using: "command down"});
      SE.keystroke("v", {using: "command down"});
      delay(0.4 + 0.2 * files.length);
    }
    pb.clearContents; pb.setStringForType($(text), $.NSPasteboardTypeString);
    SE.keyCode(126, {using: "command down"});
    SE.keystroke("v", {using: "command down"});
    delay(0.35);
  } finally {
    if (!stayInMail && front && front !== "Mail") { try { SE.processes.byName(front).frontmost = true; } catch (e) {} }
    delay(0.05);
    restorePB(pb, saved);
  }
  const want = norm(text) + before;
  const got = norm(texts(body, text.length + 600));
  if (!got.startsWith(want)) { discardWindow(win); throw new Error("NATIVE_FAILED: text in the compose window didn't match (typing while it was pasted?) got=" + got.slice(0, 80)); }
}
"#;

impl Outgoing {
    /// Nothing written above the quote and nothing attached.
    pub fn is_blank(&self) -> bool {
        self.body.trim().is_empty() && self.attachments.is_empty() && !matches!(self.kind, OutKind::Forward)
    }
}

pub fn send(o: &Outgoing, native: bool) -> Result<String> {
    if o.is_blank() && !o.visible {
        anyhow::bail!("the message has no text (nothing above the quote) — not sent");
    }
    if crate::demo::active() {
        return if o.visible { Ok("opened".into()) } else { crate::demo::send(o) };
    }
    let body = r#"
const full = P.quoted ? P.body + "\n\n" + P.quoted : P.body;
const win = P.native || P.visible;
let o;
if (P.kind === "new") {
  o = M.OutgoingMessage(P.native ? {subject: P.subject, visible: true} : {subject: P.subject, content: full, visible: true});
  M.outgoingMessages.push(o);
} else {
  const m = msg(P.ref);
  o = P.kind === "forward"
    ? M.forward(m, {openingWindow: win})
    : M.reply(m, {openingWindow: win, replyToAll: P.kind === "replyall"});
  for (const list of [o.toRecipients, o.ccRecipients, o.bccRecipients]) list().forEach(x => M.delete(x));
  o.subject = P.subject;
  // Mail ignores `content =` on replies/forwards; inserting a paragraph works.
  if (!P.native) o.content.paragraphs.push(M.Paragraph({}, full));
}
if (P.from) o.sender = P.from;
for (const [n, a] of P.to) o.toRecipients.push(M.ToRecipient({address: a, name: n}));
for (const [n, a] of P.cc) o.ccRecipients.push(M.CcRecipient({address: a, name: n}));
for (const [n, a] of P.bcc) o.bccRecipients.push(M.BccRecipient({address: a, name: n}));
if (!P.native) for (const f of P.attachments) o.content.attachments.push(M.Attachment({fileName: Path(f)}));
if (P.native) {
  try { nativeInsert(o, P.body.replace(/\s+$/, "") + "\n", P.attachments, P.visible); }
  catch (e) { const s = String(e); throw new Error(s.indexOf("NATIVE_FAILED") >= 0 ? s : "NATIVE_FAILED: " + s); }
}
let result;
if (P.visible) { M.activate(); result = "opened"; }
else {
  if (o.send() === false) throw new Error("Mail.app refused to send the message");
  result = P.native ? "sent" : "sent (scripted)";
}
if (P.delete_after && !P.visible) { try { M.delete(msg(P.delete_after)); } catch (e) {} }
result
"#;
    #[derive(Serialize)]
    struct Params<'a> {
        #[serde(flatten)]
        o: &'a Outgoing,
        native: bool,
    }
    if native {
        match run_jxa(&format!("{NATIVE}\n{}", script(&Params { o, native: true }, body))) {
            Ok(r) => return Ok(r),
            // Couldn't paste/verify (no Accessibility, screen locked, typing):
            // the half-made window is gone, so fall back to scripted text.
            Err(e) if e.to_string().contains("NATIVE_FAILED") => {}
            Err(e) => return Err(e),
        }
    }
    run_jxa(&format!("{NATIVE}\n{}", script(&Params { o, native: false }, body)))
}

/// Open a message in Mail.app via its message: URL.
pub fn open_in_mail(message_id_header: &str) -> Result<()> {
    if crate::demo::active() {
        return Ok(());
    }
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
