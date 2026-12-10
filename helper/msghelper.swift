// termpost-msghelper: does in Messages.app what its scripting dictionary
// can't (reactions, thread replies, edit, unsend, read / unread), through the
// accessibility actions Messages offers on each chat and message bubble.
// Messages stays hidden throughout if it was hidden.
//
//   termpost-msghelper '<json>'   →   {"ok": true, ...} | {"ok": false, "error": "..."}
//
// json: {"cmd": "react"|"reply"|"edit"|"unsend"|"read"|"unread"|"send"|"actions",
//        "chat": {"handles": [...], "group": bool, "names": [...]},
//        "msg": {"text": "...", "nth": 0},       // nth: same text, counted from the newest
//        "action": "Heart", "text": "..."}

import AppKit
import ApplicationServices
import Foundation

func reply(_ obj: [String: Any]) -> Never {
    let data = (try? JSONSerialization.data(withJSONObject: obj, options: [])) ?? Data("{}".utf8)
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write("\n".data(using: .utf8)!)
    exit(obj["ok"] as? Bool == true ? 0 : 1)
}
func fail(_ s: String) -> Never { reply(["ok": false, "error": s]) }
let debugOn = ProcessInfo.processInfo.environment["TERMPOST_DEBUG"] != nil
func dbg(_ s: @autoclosure () -> String) {
    if debugOn { FileHandle.standardError.write((s() + "\n").data(using: .utf8)!) }
}

guard CommandLine.arguments.count > 1, let data = CommandLine.arguments[1].data(using: .utf8),
      let req = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { fail("usage: termpost-msghelper '<json>'") }
let cmd = req["cmd"] as? String ?? ""
let started = Date()
// one at a time: two helpers would fight over Messages' search field
let lockFd = open(NSTemporaryDirectory() + "termpost-msghelper.lock", O_CREAT | O_RDWR, 0o600)
if lockFd >= 0 { flock(lockFd, LOCK_EX) }
let chat = req["chat"] as? [String: Any] ?? [:]
let target = req["msg"] as? [String: Any] ?? [:]

if !AXIsProcessTrusted() {
    fail("termpost needs Accessibility permission for this: System Settings → Privacy & Security → Accessibility → your terminal")
}

// ---------------------------------------------------------------------------
// Messages.app

let bundle = "com.apple.MobileSMS"
func runningApp() -> NSRunningApplication? { NSRunningApplication.runningApplications(withBundleIdentifier: bundle).first }

var app: NSRunningApplication! = runningApp()
if app == nil {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    p.arguments = ["-g", "-j", "-b", bundle]
    try? p.run(); p.waitUntilExit()
    for _ in 0..<100 { usleep(50_000); app = runningApp(); if app != nil { break } }
    guard app != nil else { fail("Messages didn't start") }
    usleep(1_500_000)
}
let ax = AXUIElementCreateApplication(app.processIdentifier)
AXUIElementSetMessagingTimeout(ax, 3)
/// Messages counts as hidden (and is kept so) unless you are using it: it is
/// in front, or one of its windows is on screen. With no window open, it is
/// hidden before one is made, so the new window never appears (or gets tiled
/// by a window manager such as AeroSpace).
let wasHidden: Bool = {
    if app.isHidden { return true }
    if app.isActive { return false }
    let open = (CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? [])
        .contains { ($0[kCGWindowOwnerPID as String] as? Int32) == app.processIdentifier && ($0[kCGWindowLayer as String] as? Int) == 0 }
    var v: AnyObject?
    AXUIElementCopyAttributeValue(ax, kAXWindowsAttribute as CFString, &v)
    let windows = (v as? [AXUIElement])?.count ?? 0
    if windows == 0 || !open {
        app.hide()
        usleep(200_000)
        return true
    }
    return false
}()

/// NSRunningApplication caches its state (no run loop here to update it), so
/// ask a fresh instance each time — a stale one ignores hide() when it
/// thinks Messages is already hidden.
let pid = app.processIdentifier
func hiddenNow() -> Bool { NSRunningApplication(processIdentifier: pid)?.isHidden ?? true }
func keepHidden() {
    if wasHidden && !hiddenNow() { NSRunningApplication(processIdentifier: pid)?.hide() }
}
func finish(_ obj: [String: Any]) -> Never {
    keepHidden()
    reply(obj)
}
func bail(_ s: String) -> Never { finish(["ok": false, "error": s]) }

func attr(_ e: AXUIElement, _ a: String) -> AnyObject? {
    var v: AnyObject?
    return AXUIElementCopyAttributeValue(e, a as CFString, &v) == .success ? v : nil
}
func kids(_ e: AXUIElement) -> [AXUIElement] { attr(e, kAXChildrenAttribute) as? [AXUIElement] ?? [] }
func str(_ e: AXUIElement, _ a: String) -> String { attr(e, a) as? String ?? "" }
/// Action names as Messages reports them ("Name:Heart\nTarget:…"), and the readable part.
func actions(_ e: AXUIElement) -> [(full: String, name: String)] {
    var n: CFArray?
    AXUIElementCopyActionNames(e, &n)
    return (n as? [String] ?? []).map { full in
        let first = full.split(separator: "\n").first.map(String.init) ?? full
        return (full, first.hasPrefix("Name:") ? String(first.dropFirst(5)) : first)
    }
}
func perform(_ e: AXUIElement, _ name: String) -> Bool {
    guard let a = actions(e).first(where: { $0.name == name }) else { return false }
    return AXUIElementPerformAction(e, a.full as CFString) == .success
}
func find(_ e: AXUIElement, _ depth: Int = 0, _ pred: (AXUIElement) -> Bool) -> AXUIElement? {
    if pred(e) { return e }
    if depth > 14 || (depth > 0 && str(e, kAXIdentifierAttribute) == "TranscriptCollectionView") { return nil }
    for k in kids(e) { if let f = find(k, depth + 1, pred) { return f } }
    return nil
}
func findAll(_ e: AXUIElement, _ depth: Int = 0, _ pred: (AXUIElement) -> Bool, _ out: inout [AXUIElement]) {
    if pred(e) { out.append(e); return }
    if depth > 14 || (depth > 0 && str(e, kAXIdentifierAttribute) == "TranscriptCollectionView") { return }
    for k in kids(e) { findAll(k, depth + 1, pred, &out) }
}
func byId(_ root: AXUIElement, _ id: String) -> AXUIElement? { find(root) { str($0, kAXIdentifierAttribute) == id } }

let notReady = "Messages' window isn't ready (it hasn't been shown since Messages opened, or shows another list): open Messages once, go to its Messages list, then hide it with ⌘H"

func window() -> AXUIElement? {
    if let w = (attr(ax, kAXWindowsAttribute) as? [AXUIElement])?.first { return w }
    // A window made while Messages is hidden never loads its chats, and
    // making one while it isn't would put it on screen.
    if wasHidden { bail(notReady) }
    // no window: Window ▸ Messages (works while Messages is hidden)
    if let bar = attr(ax, kAXMenuBarAttribute).map({ $0 as! AXUIElement }),
       let wm = kids(bar).first(where: { str($0, kAXTitleAttribute) == "Window" }), let menu = kids(wm).first,
       let item = kids(menu).last(where: { str($0, kAXTitleAttribute) == "Messages" }) {
        AXUIElementPerformAction(item, kAXPressAction as CFString)
    }
    for _ in 0..<30 {
        usleep(100_000)
        if let w = (attr(ax, kAXWindowsAttribute) as? [AXUIElement])?.first { return w }
    }
    return nil
}

func norm(_ s: String) -> String {
    s.replacingOccurrences(of: "\u{FFFC}", with: "").replacingOccurrences(of: "\u{200E}", with: "")
        .components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
}

// ---------------------------------------------------------------------------
// Chats

let handles = chat["handles"] as? [String] ?? []
let names = (chat["names"] as? [String] ?? []).map(norm).filter { !$0.isEmpty }
let isGroup = chat["group"] as? Bool ?? false
let members = (chat["members"] as? [[String]] ?? []).map { $0.map(norm).filter { !$0.isEmpty } }
let preview = norm(chat["preview"] as? String ?? "")
let queries = (chat["queries"] as? [String] ?? []).filter { !$0.isEmpty }
let recent = (chat["recent"] as? [String] ?? []).map(norm).filter { !$0.isEmpty }

func rows(_ w: AXUIElement) -> [AXUIElement] {
    var out: [AXUIElement] = []
    findAll(w, 0, { e in actions(e).contains { $0.name.hasPrefix("Mark as") } }, &out)
    return out
}
/// "Maybe: Ada" (a number not in Contacts, with a name Messages guessed) → "Ada"
func unmaybe(_ s: String) -> String { s.hasPrefix("Maybe: ") ? String(s.dropFirst(7)) : s }
func rowName(_ r: AXUIElement) -> String {
    for a in actions(r) {
        for p in ["Pin ", "Unpin "] where a.name.hasPrefix(p) && a.name.count > p.count { return unmaybe(norm(String(a.name.dropFirst(p.count)))) }
    }
    return unmaybe(norm(str(r, kAXDescriptionAttribute)))
}
func rowMatches(_ r: AXUIElement) -> Bool {
    let n = rowName(r)
    let desc = unmaybe(norm(str(r, kAXDescriptionAttribute)))
    if names.contains(where: { n == $0 || desc.hasPrefix($0 + ",") }) { return true }
    // a group named after its members: every member's name appears in it
    if isGroup && members.count > 1 {
        let parts = n.components(separatedBy: CharacterSet(charactersIn: ",&")).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if parts.count == members.count && members.allSatisfy({ forms in parts.contains { p in forms.contains(p) } }) { return true }
    }
    return false
}
/// Weaker: the row shows the chat's last message.
func previewMatches(_ r: AXUIElement) -> Bool {
    guard preview.count >= 6 else { return false }
    let desc = norm(str(r, kAXDescriptionAttribute))
    return desc.contains(String(preview.prefix(24)))
}
func selectedRow(_ w: AXUIElement) -> AXUIElement? { rows(w).first { (attr($0, kAXSelectedAttribute) as? Bool) == true } }
func title(_ w: AXUIElement) -> String { byId(w, "ConversationTitle").map { norm(str($0, kAXDescriptionAttribute)) } ?? "" }

/// Show the chat in Messages' (hidden) window. Returns the window.
///
/// Messages only switches conversations from its list while it is the
/// active app, and an sms: link makes it unhide itself (and AeroSpace and
/// other tilers then lay it out on screen). Its search field does work while
/// it is hidden: type a query, then Down and Return open the first result.
func openChat() -> AXUIElement {
    guard let w = window() else { bail("Messages has no window") }
    if showsChat(w, wait: false) { return w }
    guard let sf = searchField(w) else { bail(notReady) }
    // a window that was never shown has an empty chat list, and finds nothing
    if rows(w).isEmpty { bail(notReady) }
    // into search mode first: the first keys after it opens can get lost
    AXUIElementSetAttributeValue(sf, kAXFocusedAttribute as CFString, kCFBooleanTrue)
    usleep(300_000)
    var picks = 0
    var tried: [String: Int] = [:]
    for q in queries {
        var found = search(w, sf, q)
        dbg("search [\(q)] → \(found)")
        // only results that look like the chat (or the only one): opening the
        // wrong chat in Messages could mark it read
        let order = found.indices.filter { score(found[$0]) >= 2 || found.count == 1 }.sorted { score(found[$0]) > score(found[$1]) }
        // each candidate gets a second try: a key can get lost while the
        // results are still loading
        for i in order + order where (tried[found[i]] ?? 0) < 2 {
            if picks >= 5 || Date().timeIntervalSince(started) > 25 { break }
            if picks > 0 { found = search(w, sf, q) }
            guard i < found.count else { break }
            tried[found[i], default: 0] += 1
            picks += 1
            let before = title(w)
            let ok = pick(w, sf, i)
            // nothing happened: try again straight away
            var changed = false
            for _ in 0..<12 where ok {
                usleep(100_000)
                if title(w) != before || searchResults(w) == nil { changed = true; break }
            }
            dbg("pick \(i) \(found[i]) → \(ok), changed \(changed)")
            if ok, changed, showsChat(w, wait: true) {
                endSearch(sf)
                return w
            }
        }
    }
    endSearch(sf)
    bail(tried.isEmpty ? "Messages' search didn't find “\(names.first ?? "the chat")”" : "couldn't open “\(names.first ?? "the chat")” in Messages")
}

func searchField(_ w: AXUIElement) -> AXUIElement? {
    find(w) { str($0, kAXSubroleAttribute) == "AXSearchField" }
}
func searchResults(_ w: AXUIElement) -> AXUIElement? { find(w) { str($0, kAXDescriptionAttribute) == "Search results" } }
/// The names in the "Conversations" part of the search results.
func conversationResults(_ w: AXUIElement) -> [String] {
    guard let res = searchResults(w) else { return [] }
    var out: [String] = []
    var inConv = false
    for k in kids(res) {
        let r = str(k, kAXRoleAttribute), d = str(k, kAXDescriptionAttribute)
        if r == "AXStaticText" { inConv = d == "Conversations"; continue }
        if inConv && r == "AXButton" && d != "Show More" { out.append(norm(d)) }
    }
    return out
}
func search(_ w: AXUIElement, _ sf: AXUIElement, _ q: String) -> [String] {
    AXUIElementSetAttributeValue(sf, kAXFocusedAttribute as CFString, kCFBooleanTrue)
    AXUIElementSetAttributeValue(sf, kAXValueAttribute as CFString, "" as CFString)
    for _ in 0..<20 {
        if searchResults(w) == nil { break }
        usleep(60_000)
    }
    AXUIElementSetAttributeValue(sf, kAXValueAttribute as CFString, q as CFString)
    // wait for the results to settle
    var prev: [String] = []
    for _ in 0..<30 {
        usleep(120_000)
        let now = conversationResults(w)
        if !now.isEmpty && now == prev {
            usleep(350_000) // the other sections of the results are still coming in
            return now
        }
        prev = now
    }
    return prev
}
func endSearch(_ sf: AXUIElement) {
    AXUIElementSetAttributeValue(sf, kAXValueAttribute as CFString, "" as CFString)
}
/// Open the i-th conversation result: Down (i+1) times, then Return.
func pick(_ w: AXUIElement, _ sf: AXUIElement, _ i: Int) -> Bool {
    AXUIElementSetAttributeValue(sf, kAXFocusedAttribute as CFString, kCFBooleanTrue)
    usleep(80_000)
    for _ in 0...i {
        postKey(125)
        usleep(120_000)
    }
    usleep(200_000)
    // never Return in the message field: that would send whatever is in it
    if let f = focused(), str(f, kAXIdentifierAttribute) == "messageBodyField" { dbg("focus is in the message field"); return false }
    dbg("focus before Return: \(focused().map { str($0, kAXRoleAttribute) + "/" + str($0, kAXDescriptionAttribute) } ?? "nil")")
    postKey(36)
    return true
}
/// How much a search result looks like the chat.
func score(_ name: String) -> Int {
    let n = unmaybe(name)
    if names.contains(n) { return 3 }
    if isGroup {
        // "Ada, Bo & Cy": Messages may name a member differently than Contacts
        // does here, so one miss is all right
        let parts = n.components(separatedBy: CharacterSet(charactersIn: ",&")).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let hit = members.filter { forms in parts.contains { forms.contains($0) } }.count
        if parts.count == members.count && hit >= max(1, members.count - 1) { return 2 }
        return parts.count > 1 ? 1 : 0
    }
    let digits = { (s: String) in String(s.filter(\.isNumber).suffix(10)) }
    if let forms = members.first, forms.contains(n) || (digits(n).count >= 7 && forms.contains { digits($0) == digits(n) }) { return 2 }
    return 0
}
/// Is Messages showing this chat? Its latest texts are in the transcript.
func showsChat(_ w: AXUIElement, wait: Bool) -> Bool {
    let tries = wait ? 25 : 1
    for t in 0..<tries {
        if t > 0 { usleep(100_000) }
        let bs = bubbles(w).suffix(16).map { $0.text }
        if recent.isEmpty {
            if names.contains(unmaybe(title(w))) || (selectedRow(w).map(rowMatches) ?? false) { return true }
            continue
        }
        let hits = recent.filter { r in bs.contains { $0 == r || (r.count >= 24 && $0.hasPrefix(String(r.prefix(40)))) } }.count
        if t == tries - 1 { dbg("showsChat: \(hits) of \(recent) in \(bs.suffix(6))") }
        if hits >= min(2, recent.count) { return true }
    }
    return false
}

// ---------------------------------------------------------------------------
// Message bubbles

struct Bubble { let el: AXUIElement; let text: String; let mine: Bool }

func bubbles(_ w: AXUIElement) -> [Bubble] {
    guard let t = byId(w, "TranscriptCollectionView") else { return [] }
    var out: [Bubble] = []
    for item in kids(t) {
        // the balloon carries the actions; its text view the text
        guard let b = find(item, 0, { e in actions(e).contains { $0.name == "Reply…" || $0.name == "Heart" } }) else { continue }
        var texts: [AXUIElement] = []
        findAll(item, 0, { str($0, kAXRoleAttribute) == "AXTextArea" }, &texts)
        let text = norm(texts.map { str($0, kAXValueAttribute) }.joined(separator: " "))
        let acts = actions(b).map { $0.name }
        out.append(Bubble(el: b, text: text, mine: acts.contains("Undo Send") || acts.contains("Edit")))
    }
    return out
}

func findBubble(_ w: AXUIElement) -> Bubble {
    let want = norm(target["text"] as? String ?? "")
    let nth = target["nth"] as? Int ?? 0
    let short = String(want.prefix(60))
    for attempt in 0..<10 {
        let bs = bubbles(w)
        var hits = bs.filter { $0.text == want }
        if hits.isEmpty && !want.isEmpty { hits = bs.filter { !$0.text.isEmpty && ($0.text.hasPrefix(short) || short.hasPrefix($0.text)) } }
        if hits.count > nth { return hits[hits.count - 1 - nth] }
        if bs.isEmpty && attempt < 4 { usleep(300_000); continue } // still loading
        // older: scroll the transcript up a page
        guard let first = bs.first?.el, actions(first).contains(where: { $0.name == "AXScrollUpByPage" }) else { break }
        AXUIElementPerformAction(first, "AXScrollUpByPage" as CFString)
        usleep(350_000)
    }
    bail(want.isEmpty ? "couldn't find that message in Messages" : "couldn't find “\(String(want.prefix(30)))” in Messages")
}

// ---------------------------------------------------------------------------
// Text entry: the field's value is set directly; Return is a key event posted
// to Messages from a private event source (the only kind Messages takes while
// it is in the background).

func postKey(_ code: CGKeyCode, flags: CGEventFlags = []) {
    let src = CGEventSource(stateID: .privateState)
    for down in [true, false] {
        guard let e = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: down) else { continue }
        e.flags = flags
        e.postToPid(app.processIdentifier)
        usleep(20_000)
    }
}
func focused() -> AXUIElement? { attr(ax, kAXFocusedUIElementAttribute).map { $0 as! AXUIElement } }
func fieldText(_ e: AXUIElement) -> String { norm(str(e, kAXValueAttribute)) }

func fill(_ field: AXUIElement, _ text: String) -> Bool {
    AXUIElementSetAttributeValue(field, kAXFocusedAttribute as CFString, kCFBooleanTrue)
    AXUIElementSetAttributeValue(field, kAXValueAttribute as CFString, text as CFString)
    for _ in 0..<20 {
        if fieldText(field) == norm(text) { return true }
        usleep(50_000)
    }
    return false
}

/// Put `text` in `field` and send it with Return; true once the field empties.
func fillAndSend(_ field: AXUIElement, _ text: String) -> Bool {
    guard fill(field, text) else { return false }
    usleep(150_000)
    postKey(36) // Return
    for _ in 0..<40 {
        usleep(50_000)
        if fieldText(field).isEmpty { return true }
    }
    return false
}

// ---------------------------------------------------------------------------

switch cmd {
case "read", "unread":
    let w = openChat()
    guard let r = selectedRow(w) ?? rows(w).first(where: rowMatches) else { bail("couldn't find the chat in Messages' list") }
    let name = cmd == "read" ? "Mark as Read" : "Mark as Unread"
    if actions(r).contains(where: { $0.name == name }) { _ = perform(r, name) }
    finish(["ok": true])

case "delete":
    let w = openChat()
    guard let r = selectedRow(w) ?? rows(w).first(where: rowMatches) else { bail("couldn't find the chat in Messages' list") }
    guard perform(r, "Delete…") || perform(r, "Delete") else { bail("Messages doesn't offer Delete on that chat") }
    // Messages asks first: press its Delete button
    var pressed = false
    for _ in 0..<30 where !pressed {
        usleep(100_000)
        var buttons: [AXUIElement] = []
        for x in (attr(ax, kAXWindowsAttribute) as? [AXUIElement] ?? []) {
            findAll(x, 0, { str($0, kAXRoleAttribute) == "AXButton" && str($0, kAXTitleAttribute) == "Delete" }, &buttons)
        }
        if let b = buttons.first { pressed = AXUIElementPerformAction(b, kAXPressAction as CFString) == .success }
    }
    guard pressed else { postKey(53); bail("Messages didn't ask to confirm the delete") }
    finish(["ok": true])

case "actions":
    let w = openChat()
    let b = findBubble(w)
    finish(["ok": true, "actions": actions(b.el).map { $0.name }.filter { !$0.hasPrefix("AX") }])

case "react":
    let w = openChat()
    let b = findBubble(w)
    let name = req["action"] as? String ?? "Heart"
    guard perform(b.el, name) else { bail("Messages doesn't offer “\(name)” on that message") }
    finish(["ok": true])

case "unsend":
    let w = openChat()
    let b = findBubble(w)
    guard perform(b.el, "Undo Send") else { bail("Messages only lets you unsend within 2 minutes of sending") }
    finish(["ok": true])

case "edit":
    let text = req["text"] as? String ?? ""
    let w = openChat()
    let b = findBubble(w)
    guard perform(b.el, "Edit") else { bail("Messages only lets you edit an iMessage within 15 minutes of sending") }
    // the bubble turns into a field (focused); Return saves, Escape cancels
    var field: AXUIElement?
    for _ in 0..<20 {
        usleep(100_000)
        if let f = focused(), str(f, kAXIdentifierAttribute) != "messageBodyField", str(f, kAXRoleAttribute) == "AXTextField" { field = f; break }
    }
    guard let f = field, fill(f, text) else { postKey(53); bail("the edit field didn't open") }
    usleep(150_000)
    postKey(36)
    var saved = false
    for _ in 0..<30 {
        usleep(80_000)
        if let g = focused(), str(g, kAXIdentifierAttribute) == "messageBodyField" { saved = true; break }
    }
    guard saved else { postKey(53); bail("Messages didn't take the edit") }
    finish(["ok": true])

case "reply":
    let text = req["text"] as? String ?? ""
    let w = openChat()
    let b = findBubble(w)
    guard perform(b.el, "Reply…") else { bail("Messages doesn't offer a reply on that message") }
    var field: AXUIElement?
    for _ in 0..<20 {
        usleep(100_000)
        if let f = focused(), str(f, kAXIdentifierAttribute) == "messageBodyField" { field = f; break }
    }
    guard let f = field else { postKey(53); bail("the reply field didn't open") }
    let ok = fillAndSend(f, text)
    usleep(300_000)
    postKey(53) // Esc: close the reply view
    guard ok else { _ = fill(f, ""); bail("Messages didn't send the reply") }
    finish(["ok": true])

case "send":
    let text = req["text"] as? String ?? ""
    let w = openChat()
    guard let f = byId(w, "messageBodyField") else { bail("couldn't find the message field") }
    guard fillAndSend(f, text) else { _ = fill(f, ""); bail("Messages didn't send it") }
    finish(["ok": true])

default:
    fail("unknown command \(cmd)")
}
