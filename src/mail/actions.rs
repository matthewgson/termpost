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
    /// Save it to Mail's Drafts folder (in the background) instead of sending.
    #[serde(default)]
    pub save_only: bool,
}

/// Start Mail hidden and in the background if it isn't running, so that a
/// script talking to it doesn't bring up its window (`Application("Mail")`
/// would launch it in front).
fn ensure_mail_running() {
    let running = || Command::new("pgrep").args(["-xq", "Mail"]).status().map(|s| s.success()).unwrap_or(true);
    if running() {
        return;
    }
    let _ = Command::new("open").args(["-g", "-j", "-b", "com.apple.mail"]).status();
    for _ in 0..100 {
        if running() {
            std::thread::sleep(std::time::Duration::from_millis(500));
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

pub fn run_jxa(script: &str) -> Result<String> {
    if script.contains("Application(\"Mail\")") || script.contains("Application('Mail')") {
        ensure_mail_running();
    }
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
/// Mail's own quote, threading and signature), type the text at the top by
/// posting key events straight to Mail's process, check it landed exactly,
/// and send. Mail is never activated and the clipboard is never touched: Mail
/// is hidden while the window is open (so it is never drawn, even under a
/// tiling window manager), the window is titled "termpost-…" from the moment
/// it opens and is moved off screen.
const NATIVE: &str = r#"
ObjC.import('AppKit'); ObjC.import('CoreGraphics');
ObjC.bindFunction('CGEventKeyboardSetUnicodeString', ['void', ['void *', 'unsigned long', 'void *']]);
const SE = Application("System Events");
// Compare text ignoring whitespace and what Mail's Smart Quotes / Smart
// Dashes substitutions change while typing (the same as typing it in Mail).
const norm = s => String(s).replace(/\s+/g, "").replace(/[\u2018\u2019\u201A\u201B]/g, "'").replace(/[\u201C\u201D\u201E\u201F]/g, '"').replace(/[\u2013\u2014]/g, "--");
const CMD = 0x100000;
// Hiding Mail (as ⌘H does) keeps its compose window from being drawn, so a
// tiling window manager has nothing to show; key events and accessibility
// still reach it. Opening a window un-hides Mail, so it is hidden again the
// moment that happens, and at the end it is put back as it was.
const mailApp = () => $.NSRunningApplication.runningApplicationsWithBundleIdentifier("com.apple.mail").firstObject;
let mailWasHidden = null;
function hideMail() {
  const a = mailApp(); if (!a || a.isNil()) return;
  if (mailWasHidden === null) mailWasHidden = !!a.hidden;
  if (!a.hidden) a.hide;
}
// after a call that opens a window: catch the un-hide and undo it at once
function keepMailHidden(ms) {
  const a = mailApp(); if (!a || a.isNil()) return;
  for (let t = 0; t < ms; t += 5) { if (!a.hidden) { a.hide; } delay(0.005); }
}
function restoreMail(subject) {
  if (mailWasHidden !== false) return;
  // never show a termpost window that is still open
  try {
    const ws = SE.processes.byName("Mail").windows;
    if (ws.whose({name: {_beginsWith: "termpost-"}}).length > 0) return;
    if (subject && ws.whose({name: subject}).length > 0) return;
  } catch (e) { return; }
  try { mailApp().unhide; } catch (e) {}
}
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
// attachment buttons in the top lines of the body: [line index, quote level]
function attachmentLines(body) {
  const out = [];
  let lines = []; try { lines = body.uiElements(); } catch (e) { return out; }
  for (let i = 0; i < Math.min(lines.length, 12); i++) {
    let kids = []; try { kids = lines[i].uiElements(); } catch (e) { continue; }
    for (const k of kids) {
      let r = ""; try { r = k.role(); } catch (e) {}
      if (r === "AXButton") { let q = 0; try { q = k.attributes.byName("AXBlockQuoteLevel").value(); } catch (e) {} out.push([i, q]); }
    }
  }
  return out;
}
function lineBlank(body, i) {
  let lines = []; try { lines = body.uiElements(); } catch (e) { return false; }
  if (i >= lines.length) return false;
  let kids = []; try { kids = lines[i].uiElements(); } catch (e) { return true; }
  return kids.length === 0;
}
function composeWindow(title, hide) {
  const mp = SE.processes.byName("Mail");
  let moved = false;
  for (let i = 0; i < 150; i++) {
    try {
      const ws = mp.windows.whose({name: title});
      if (hide) hideMail();
      if (ws.length > 0) {
        if (hide && !moved) { try { ws[0].position = [30000, 30000]; } catch (e) {} moved = true; }
        const wa = findWebArea(ws[0], 0); if (wa) return [ws[0], wa, mp.unixId()];
      }
    } catch (e) {}
    delay(0.03);
  }
  throw new Error("compose window not found");
}
function discardWindow(win) {
  try { win.buttons.whose({subrole: "AXCloseButton"})[0].click(); } catch (e) {}
  for (let i = 0; i < 20; i++) { try { if (win.sheets.length > 0) { win.sheets[0].buttons[1].click(); return; } } catch (e) {} delay(0.1); }
}
// Key events posted to Mail's process reach its compose window while Mail
// stays in the background, and nothing the user types elsewhere can mix in.
function keyboard(pid) {
  const post = ev => $.CGEventPostToPid(pid, ev);
  const key = (code, flags) => {
    for (const down of [true, false]) { const ev = $.CGEventCreateKeyboardEvent($(), code, down); $.CGEventSetFlags(ev, flags || 0); post(ev); }
    delay(0.02);
  };
  const chunk = s => {
    const d = $(s).dataUsingEncoding($.NSUTF16LittleEndianStringEncoding);
    for (const down of [true, false]) {
      const ev = $.CGEventCreateKeyboardEvent($(), 0, down);
      $.CGEventSetFlags(ev, 0);
      $.CGEventKeyboardSetUnicodeString(ev, d.length / 2, d.bytes);
      post(ev);
    }
  };
  const type = s => {
    s.split("\n").forEach((line, i) => {
      if (i) key(36);
      // whole code points, at most 16 UTF-16 units per event
      let buf = "";
      for (const c of line) { if (buf.length + c.length > 16) { chunk(buf); buf = ""; delay(0.003); } buf += c; }
      if (buf) chunk(buf);
    });
  };
  return {key, type};
}
function nativeInsert(o, real, tag, text, files, visible) {
  let r;
  try { r = typeInto(o, tag, text, files, visible); }
  finally { try { o.subject = real; } catch (e) {} }
  if (o.subject() !== real) throw new Error("NATIVE_FAILED: couldn't restore the subject");
  return r;
}
function typeInto(o, tag, text, files, visible) {
  const [win, body, pid] = composeWindow(tag, !visible);
  const kb = keyboard(pid);
  try { body.focused = true; } catch (e) {}
  delay(0.1);
  if (files.length) {
    for (const f of files) o.content.attachments.push(M.Attachment({fileName: Path(f)}));
    let at = [];
    for (let i = 0; i < 60 && at.length < files.length; i++) { delay(0.05); at = attachmentLines(body); }
    // Scripted attachments land in a quote block; a backspace at the start of
    // their line takes them out of it (into the empty line above).
    if (at.length && at[0][1] > 0) {
      kb.key(126, CMD);
      for (let i = 0; i < at[0][0]; i++) kb.key(125);
      kb.key(51);
      for (let i = 0; i < 40; i++) { delay(0.05); at = attachmentLines(body); if (at.every(a => a[1] === 0)) break; }
    }
    if (at.length < files.length || at.some(a => a[1] > 0)) { discardWindow(win); throw new Error("NATIVE_FAILED: attachments didn't land outside the quote"); }
  }
  const before = norm(texts(body, 400)).slice(0, 120);
  kb.key(126, CMD);
  // the text, then a blank line before whatever follows (signature, quote)
  const blank = lineBlank(body, 0);
  kb.type(text);
  kb.key(36);
  if (!blank && !files.length) kb.key(36);
  const want = norm(text) + before;
  let got = "";
  for (let i = 0; i < 60; i++) { delay(0.05); got = norm(texts(body, text.length + 600)); if (got.startsWith(want)) break; }
  if (!got.startsWith(want)) { discardWindow(win); throw new Error("NATIVE_FAILED: text in the compose window didn't match got=" + got.slice(0, 80)); }
  if (!visible) { try { win.position = [30000, 30000]; } catch (e) {} }
  return {body: texts(body, text.length + 400), attachments: attachmentLines(body)};
}
"#;

impl Outgoing {
    /// Nothing written above the quote and nothing attached.
    pub fn is_blank(&self) -> bool {
        self.body.trim().is_empty() && self.attachments.is_empty() && !matches!(self.kind, OutKind::Forward)
    }
}

pub fn send(o: &Outgoing, native: bool) -> Result<String> {
    if o.is_blank() && !o.visible && !o.save_only {
        anyhow::bail!("the message has no text (nothing above the quote) — not sent");
    }
    if crate::demo::active() {
        return if o.visible || o.save_only { Ok("opened".into()) } else { crate::demo::send(o) };
    }
    let body = r#"
const full = P.quoted ? P.body + "\n\n" + P.quoted : P.body;
// A background send opens its window already titled "termpost-…", so a window
// manager rule can keep it off screen; "open in Mail" opens it as itself.
const tag = "termpost-" + Math.random().toString(36).slice(2, 10);
const quiet = P.native && !P.visible;
if (quiet) hideMail();
let o;
if (P.kind === "new") {
  o = M.OutgoingMessage(P.native ? {subject: quiet ? tag : P.subject, visible: true} : {subject: P.subject, content: full, visible: P.visible});
  M.outgoingMessages.push(o);
  if (quiet) keepMailHidden(150);
} else {
  const m = msg(P.ref);
  const win = P.visible;
  o = P.kind === "forward"
    ? M.forward(m, {openingWindow: win})
    : M.reply(m, {openingWindow: win, replyToAll: P.kind === "replyall"});
  for (const list of [o.toRecipients, o.ccRecipients, o.bccRecipients]) list().forEach(x => M.delete(x));
  o.subject = quiet ? tag : P.subject;
  // Mail ignores `content =` on replies/forwards; inserting a paragraph works.
  if (!P.native) o.content.paragraphs.push(M.Paragraph({}, full));
}
if (P.from) o.sender = P.from;
for (const [n, a] of P.to) o.toRecipients.push(M.ToRecipient({address: a, name: n}));
for (const [n, a] of P.cc) o.ccRecipients.push(M.CcRecipient({address: a, name: n}));
for (const [n, a] of P.bcc) o.bccRecipients.push(M.BccRecipient({address: a, name: n}));
if (!P.native) for (const f of P.attachments) o.content.attachments.push(M.Attachment({fileName: Path(f)}));
if (quiet && P.kind !== "new") { o.visible = true; keepMailHidden(150); }
if (P.native && !quiet) o.subject = tag;
let typed = null;
if (P.native) {
  try { typed = nativeInsert(o, P.subject, tag, P.body.replace(/\s+$/, ""), P.attachments, P.visible); }
  catch (e) { const s = String(e); if (quiet) { delay(0.3); restoreMail(P.subject); } throw new Error(s.indexOf("NATIVE_FAILED") >= 0 ? s : "NATIVE_FAILED: " + s); }
}
let result;
if (P.visible) { M.activate(); result = "opened"; }
else if (P.save_only) {
  // into Mail's Drafts folder; the (off-screen) window then closes
  o.save();
  delay(0.5);
  try { o.close({saving: "yes"}); } catch (e) {}
  result = "saved";
}
else if (P.dry) {
  // TERMPOST_DRY_SEND: everything but the send, for testing
  result = JSON.stringify({dry: true, native: P.native, subject: o.subject(), to: o.toRecipients().map(r => r.address()),
    cc: o.ccRecipients().map(r => r.address()), typed, front: SE.processes.whose({frontmost: true})[0].name(),
    mailHidden: !!mailApp().hidden});
  // `close` leaves a scripted window open; its close button doesn't
  try { const ws = SE.processes.byName("Mail").windows.whose({name: o.subject()}); if (ws.length) discardWindow(ws[0]); else o.close({saving: "no"}); } catch (e) {}
}
else {
  if (o.send() === false) throw new Error("Mail.app refused to send the message");
  result = P.native ? "sent" : "sent (scripted)";
}
if (P.delete_after && !P.visible && !P.dry && !P.save_only) { try { M.delete(msg(P.delete_after)); } catch (e) {} }
if (quiet) { delay(0.3); restoreMail(P.subject); }
result
"#;
    #[derive(Serialize)]
    struct Params<'a> {
        #[serde(flatten)]
        o: &'a Outgoing,
        native: bool,
        dry: bool,
    }
    let dry = std::env::var_os("TERMPOST_DRY_SEND").is_some();
    if native {
        match run_jxa(&format!("{NATIVE}\n{}", script(&Params { o, native: true, dry }, body))) {
            Ok(r) => return Ok(r),
            // Couldn't type/verify (no Accessibility, text changed by Mail):
            // the half-made window is gone, so fall back to scripted text.
            Err(e) if e.to_string().contains("NATIVE_FAILED") => {
                if dry {
                    eprintln!("native send failed: {e}");
                }
            }
            Err(e) => return Err(e),
        }
    }
    run_jxa(&format!("{NATIVE}\n{}", script(&Params { o, native: false, dry }, body)))
}

/// Open a message in Mail.app via its message: URL.
/// Have Mail save an attachment it hasn't downloaded yet (it fetches it
/// from the server first), in the background, to `dest`.
pub fn save_attachment_via_mail(r: &MsgRef, name: &str, dest: &std::path::Path) -> Result<String> {
    let body = r#"
const m = msg(P[0]);
const a = m.mailAttachments().find(x => x.name() === P[1]);
if (!a) throw new Error("Mail can't find " + P[1] + " in that message");
M.save(a, {in: Path(P[2])});
"ok";"#;
    run_jxa(&script(&(r, name, dest.display().to_string()), body))?;
    // Mail may return before the file is written
    for _ in 0..600 {
        if dest.exists() && std::fs::metadata(dest).map(|m| m.len() > 0).unwrap_or(false) {
            return Ok(dest.display().to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(anyhow!("Mail didn't download {name} (no connection?)"))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Drives Mail.app for real but never sends (TERMPOST_DRY_SEND): run with
    /// `TP_KIND=reply TP_REF=<id> TP_ACCOUNT=<account> TP_MAILBOX=Inbox
    ///  cargo test native_dry -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn native_dry() {
        unsafe { std::env::set_var("TERMPOST_DRY_SEND", "1") };
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let kind = match env("TP_KIND").as_str() {
            "reply" => OutKind::Reply,
            "replyall" => OutKind::ReplyAll,
            "forward" => OutKind::Forward,
            _ => OutKind::New,
        };
        let reference = env("TP_REF").parse().ok().map(|id| MsgRef { id, account: env("TP_ACCOUNT"), mailbox: env("TP_MAILBOX") });
        let o = Outgoing {
            kind,
            reference,
            from: String::new(),
            to: vec![("Test".into(), env("TP_TO"))].into_iter().filter(|(_, a)| !a.is_empty()).collect(),
            cc: vec![],
            bcc: vec![],
            subject: env("TP_SUBJECT"),
            body: env("TP_BODY").replace("\\n", "\n"),
            attachments: env("TP_ATTACH").split(',').filter(|s| !s.is_empty()).map(PathBuf::from).collect(),
            visible: false,
            quoted: String::new(),
            delete_after: None,
            save_only: false,
        };
        println!("{}", send(&o, true).unwrap());
    }
}
