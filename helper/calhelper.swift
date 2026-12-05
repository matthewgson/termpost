// termpost-calhelper: a tiny long-lived EventKit bridge.
//
// Protocol: newline-delimited JSON on stdin/stdout.
//   request : {"id": 7, "cmd": "events", "start": <unix>, "end": <unix>}
//   response: {"id": 7, "ok": true, ...}   or {"id": 7, "ok": false, "error": "..."}
//   push    : {"event": "ready", "granted": true}  |  {"event": "changed"}
//
// Commands: calendars, events, create, update, delete, ping
// The helper exits when stdin closes, so it never outlives the TUI.

import AppKit
import EventKit
import Foundation

let store = EKEventStore()
let out = FileHandle.standardOutput
let outLock = NSLock()

func emit(_ obj: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: obj, options: []) else { return }
    outLock.lock()
    out.write(data)
    out.write("\n".data(using: .utf8)!)
    outLock.unlock()
}

func hex(_ c: NSColor?) -> String {
    guard let c = c?.usingColorSpace(.sRGB) else { return "#888888" }
    let r = Int(round(c.redComponent * 255)), g = Int(round(c.greenComponent * 255)), b = Int(round(c.blueComponent * 255))
    return String(format: "#%02X%02X%02X", r, g, b)
}

func ts(_ d: Date?) -> Double { d?.timeIntervalSince1970 ?? 0 }

func participantStatus(_ s: EKParticipantStatus) -> String {
    switch s {
    case .accepted: return "accepted"
    case .declined: return "declined"
    case .tentative: return "tentative"
    case .pending: return "pending"
    case .delegated: return "delegated"
    case .completed: return "completed"
    case .inProcess: return "in-process"
    default: return "unknown"
    }
}

func participantEmail(_ p: EKParticipant) -> String {
    let s = p.url.absoluteString
    if s.lowercased().hasPrefix("mailto:") { return String(s.dropFirst(7)) }
    return s
}

func encodeCalendar(_ c: EKCalendar) -> [String: Any] {
    return [
        "id": c.calendarIdentifier,
        "title": c.title,
        "source": c.source?.title ?? "",
        "color": hex(c.color),
        "writable": c.allowsContentModifications,
        "subscribed": c.isSubscribed,
    ]
}

func encodeEvent(_ e: EKEvent) -> [String: Any] {
    var d: [String: Any] = [
        "id": e.eventIdentifier ?? "",
        "cal": e.calendar?.calendarIdentifier ?? "",
        "title": e.title ?? "(No title)",
        "start": ts(e.startDate),
        "end": ts(e.endDate),
        "all_day": e.isAllDay,
        "location": e.location ?? "",
        "notes": e.notes ?? "",
        "url": e.url?.absoluteString ?? "",
        "recurring": e.hasRecurrenceRules || e.isDetached,
        "occurrence": ts(e.occurrenceDate ?? e.startDate),
        "availability": e.availability.rawValue,
        "status": e.status.rawValue,
        "tz": e.timeZone?.identifier ?? "",
    ]
    if let org = e.organizer {
        d["organizer"] = ["name": org.name ?? "", "email": participantEmail(org)]
    }
    if let atts = e.attendees {
        d["attendees"] = atts.map { a in
            [
                "name": a.name ?? "",
                "email": participantEmail(a),
                "status": participantStatus(a.participantStatus),
                "me": a.isCurrentUser,
            ] as [String: Any]
        }
    }
    if let alarms = e.alarms {
        d["alarms"] = alarms.map { Int(-$0.relativeOffset / 60) }
    }
    return d
}

/// Find a specific occurrence of an (optionally recurring) event.
func findEvent(_ id: String, occurrence: Double?) -> EKEvent? {
    guard let base = store.event(withIdentifier: id) else { return nil }
    guard let occ = occurrence, occ > 0, base.hasRecurrenceRules else { return base }
    let d = Date(timeIntervalSince1970: occ)
    let pred = store.predicateForEvents(withStart: d.addingTimeInterval(-60), end: d.addingTimeInterval(86400 * 2), calendars: [base.calendar])
    let hits = store.events(matching: pred).filter { $0.eventIdentifier == id }
    return hits.first { abs(ts($0.occurrenceDate ?? $0.startDate) - occ) < 1 } ?? hits.first ?? base
}

func apply(_ fields: [String: Any], to e: EKEvent) throws {
    if let t = fields["title"] as? String { e.title = t }
    if let c = fields["cal"] as? String, !c.isEmpty {
        guard let cal = store.calendar(withIdentifier: c) else { throw NSError(domain: "termpost", code: 2, userInfo: [NSLocalizedDescriptionKey: "unknown calendar"]) }
        e.calendar = cal
    }
    if let a = fields["all_day"] as? Bool { e.isAllDay = a }
    if let s = fields["start"] as? Double { e.startDate = Date(timeIntervalSince1970: s) }
    if let en = fields["end"] as? Double { e.endDate = Date(timeIntervalSince1970: en) }
    if let l = fields["location"] as? String { e.location = l.isEmpty ? nil : l }
    if let n = fields["notes"] as? String { e.notes = n.isEmpty ? nil : n }
    if let u = fields["url"] as? String { e.url = u.isEmpty ? nil : URL(string: u) }
    if let al = fields["alarms"] as? [Int] {
        e.alarms = al.map { EKAlarm(relativeOffset: TimeInterval(-$0 * 60)) }
    }
}

func handle(_ req: [String: Any]) {
    let id = req["id"] ?? 0
    let cmd = req["cmd"] as? String ?? ""
    func ok(_ extra: [String: Any] = [:]) {
        var r: [String: Any] = ["id": id, "ok": true, "cmd": cmd]
        for (k, v) in extra { r[k] = v }
        emit(r)
    }
    func fail(_ msg: String) { emit(["id": id, "ok": false, "cmd": cmd, "error": msg]) }

    switch cmd {
    case "ping":
        ok()
    case "calendars":
        ok(["calendars": store.calendars(for: .event).map(encodeCalendar),
            "default": store.defaultCalendarForNewEvents?.calendarIdentifier ?? ""])
    case "events":
        let s = Date(timeIntervalSince1970: req["start"] as? Double ?? 0)
        let e = Date(timeIntervalSince1970: req["end"] as? Double ?? 0)
        let evs = store.events(matching: store.predicateForEvents(withStart: s, end: e, calendars: nil))
        ok(["start": ts(s), "end": ts(e), "events": evs.map(encodeEvent)])
    case "create":
        guard let fields = req["event"] as? [String: Any] else { return fail("missing event") }
        let ev = EKEvent(eventStore: store)
        ev.calendar = store.defaultCalendarForNewEvents
        do {
            try apply(fields, to: ev)
            try store.save(ev, span: .thisEvent, commit: true)
            ok(["event_id": ev.eventIdentifier ?? ""])
        } catch { fail(error.localizedDescription) }
    case "update":
        guard let eid = req["event_id"] as? String, let fields = req["event"] as? [String: Any] else { return fail("missing args") }
        guard let ev = findEvent(eid, occurrence: req["occurrence"] as? Double) else { return fail("event not found") }
        let span: EKSpan = (req["span"] as? String) == "future" ? .futureEvents : .thisEvent
        do {
            try apply(fields, to: ev)
            try store.save(ev, span: span, commit: true)
            ok(["event_id": ev.eventIdentifier ?? ""])
        } catch { fail(error.localizedDescription) }
    case "delete":
        guard let eid = req["event_id"] as? String else { return fail("missing event_id") }
        guard let ev = findEvent(eid, occurrence: req["occurrence"] as? Double) else { return fail("event not found") }
        let span: EKSpan = (req["span"] as? String) == "future" ? .futureEvents : .thisEvent
        do {
            try store.remove(ev, span: span, commit: true)
            ok()
        } catch { fail(error.localizedDescription) }
    default:
        fail("unknown command \(cmd)")
    }
}

// ---- main -----------------------------------------------------------------

store.requestFullAccessToEvents { granted, err in
    DispatchQueue.main.async {
        emit(["event": "ready", "granted": granted, "error": err?.localizedDescription ?? ""])
    }
}

NotificationCenter.default.addObserver(forName: .EKEventStoreChanged, object: store, queue: .main) { _ in
    store.refreshSourcesIfNecessary()
    emit(["event": "changed"])
}

Thread.detachNewThread {
    while let line = readLine(strippingNewline: true) {
        guard let data = line.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
        DispatchQueue.main.async { handle(obj) }
    }
    exit(0)
}

RunLoop.main.run()
