//! The Messages pane: chats on the left, the conversation as bubbles on the
//! right, and the message field (the vim-style editor) at the bottom.

use super::{empty_state, fill, hline, put, vline};
use crate::{
    app::{App, Focus, Mode, Popup},
    chat::{
        contacts,
        pane::{ChatFocus, ChatState},
    },
    editor::{Editor, char_width},
    theme::{Theme, avatar_color, blend},
    util::{self, trunc, width},
};
use chrono::{Datelike, Local};
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
};

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme.clone();
    let focused = app.focus == Focus::Chat;
    let icons = app.icons.on;
    let takes_keys = focused && matches!(app.popup, Popup::None) && app.mode == Mode::Normal;
    let Some(c) = app.chat.as_mut() else {
        empty_state(f.buffer_mut(), &t, area, "󰍩", "Messages is unavailable — see the message below");
        return;
    };
    fill(f.buffer_mut(), area, t.base());

    // chat list | conversation (just one of them when narrow)
    let wide = area.width >= 80;
    let list_w = if wide { (area.width * 34 / 100).clamp(28, 42) } else if c.focus == ChatFocus::List { area.width } else { 0 };
    let mut rects = (Rect::default(), Rect::default());
    if list_w > 0 {
        let r = Rect { x: area.x, y: area.y, width: list_w, height: area.height };
        rects.0 = r;
        chat_list(f.buffer_mut(), &t, c, r, focused && c.focus == ChatFocus::List, icons);
    }
    if area.width > list_w + 20 {
        let x = area.x + list_w;
        if list_w > 0 {
            let on = focused && c.focus != ChatFocus::List;
            vline(f.buffer_mut(), x, area.y, area.height, Style::default().fg(if on { t.accent } else { t.border }).bg(t.bg));
        }
        let x = if list_w > 0 { x + 1 } else { x };
        let r = Rect { x, y: area.y, width: area.x + area.width - x, height: area.height };
        rects.1 = r;
        conversation(f, &t, c, r, focused, takes_keys, icons);
    }
    app.rects.chat_list = rects.0;
    app.rects.chat_thread = rects.1;
}

fn chat_list(buf: &mut Buffer, t: &Theme, c: &mut ChatState, r: Rect, focused: bool, icons: bool) {
    fill(buf, r, t.side());
    let title = format!(" {} Messages", if icons { "󰍩" } else { "" });
    put(buf, r.x, r.y, &title, r.width as usize, Style::default().fg(t.fg).add_modifier(Modifier::BOLD).bg(t.bg_dark));
    let unread = c.unread();
    if unread > 0 {
        let s = format!("{unread} unread ");
        put(buf, r.x + r.width - width(&s) as u16, r.y, &s, width(&s), Style::default().fg(t.accent).bg(t.bg_dark));
    }
    let mut y0 = r.y + 1;
    if !c.filter.is_empty() {
        let s = format!(" {} {}", if icons { "" } else { "/" }, c.filter);
        put(buf, r.x, y0, &s, r.width as usize, Style::default().fg(t.yellow).bg(t.bg_dark));
        y0 += 1;
    }
    let vis = c.visible();
    let per = 2u16;
    let rows = ((r.y + r.height).saturating_sub(y0) / per) as usize;
    c.list_height = rows.max(1);
    if c.sel < c.offset {
        c.offset = c.sel;
    }
    if c.sel >= c.offset + rows {
        c.offset = c.sel + 1 - rows;
    }
    c.hits.clear();
    if vis.is_empty() {
        let msg = if c.filter.is_empty() { "No conversations" } else { "No chats match" };
        put(buf, r.x + 2, y0 + 1, msg, r.width as usize - 2, t.dim());
        return;
    }
    let w = r.width as usize;
    for (k, &ci) in vis.iter().enumerate().skip(c.offset).take(rows) {
        let ch = &c.chats[ci];
        let y = y0 + ((k - c.offset) as u16) * per;
        let sel = k == c.sel;
        let bg = if sel { if focused { t.bg_hl } else { blend(t.bg_hl, t.bg_dark, 0.5) } } else { t.bg_dark };
        let row = Rect { x: r.x, y, width: r.width, height: per };
        buf.set_style(row, Style::default().bg(bg));
        if sel && focused {
            for yy in y..y + per {
                put(buf, r.x, yy, "▌", 1, Style::default().fg(t.accent).bg(bg));
            }
        }
        c.hits.push((y, k));
        let unread = ch.unread > 0;
        let dot = if unread { "●" } else { " " };
        put(buf, r.x + 1, y, dot, 1, Style::default().fg(t.accent).bg(bg));
        let when = util::list_date(ch.last_ts);
        let ww = width(&when);
        let icon = if !icons { "" } else if ch.group { "󰡉 " } else { "" };
        let name = format!("{icon}{}", ch.name);
        let name_w = w.saturating_sub(ww + 5);
        let ns = Style::default().fg(t.fg).bg(bg).add_modifier(if unread { Modifier::BOLD } else { Modifier::empty() });
        put(buf, r.x + 3, y, &name, name_w, ns);
        put(buf, r.x + r.width - ww as u16 - 1, y, &when, ww, Style::default().fg(if unread { t.accent } else { t.comment }).bg(bg));
        let mut prev = ch.last_text.clone();
        if ch.last_from_me && !prev.is_empty() && !prev.starts_with("You ") {
            prev = format!("You: {prev}");
        }
        let ps = Style::default().fg(if unread { t.fg_dim } else { t.comment }).bg(bg);
        put(buf, r.x + 3, y + 1, &prev, w.saturating_sub(5), ps);
    }
}

// ---------------------------------------------------------------------------
// The conversation

/// One screen row of the transcript.
struct Row {
    spans: Vec<Span<'static>>,
    /// x offset of the first span
    x: u16,
    msg: Option<usize>,
    /// The chosen message's bubble row: draw the marker.
    bubble: bool,
}

fn day_label(ts: i64) -> String {
    let d = util::local(ts);
    let today = Local::now().date_naive();
    let date = d.date_naive();
    let time = d.format("%-I:%M %p").to_string();
    if date == today {
        format!("Today {time}")
    } else if date == today.pred_opt().unwrap_or(today) {
        format!("Yesterday {time}")
    } else if (today - date).num_days() < 7 {
        format!("{} {time}", d.format("%A"))
    } else if date.year() == today.year() {
        format!("{} {time}", d.format("%a, %b %-d"))
    } else {
        format!("{} {time}", d.format("%b %-d, %Y"))
    }
}

fn rows_for(t: &Theme, c: &ChatState, w: u16, icons: bool, sel: Option<usize>, focused: bool) -> (Vec<Row>, Vec<(usize, usize)>) {
    let th = c.thread.as_ref().unwrap();
    let msgs = &th.msgs;
    let chat = c.thread_chat();
    let group = chat.map(|x| x.group).unwrap_or(false);
    let w = w as usize;
    let max_bubble = (w * 70 / 100).clamp(16, 72);
    let mut out: Vec<Row> = Vec::new();
    let mut spans_of: Vec<(usize, usize)> = vec![(0, 0); msgs.len()];
    let last_mine = msgs.iter().rposition(|m| m.from_me && !m.is_system());
    let mine_bg = blend(t.accent, t.bg, 0.30);
    let theirs_bg = t.bg_hl;
    let center = |s: &str, st: Style, msg: Option<usize>| -> Row {
        let s = trunc(s, w);
        let x = (w.saturating_sub(width(&s)) / 2) as u16;
        Row { spans: vec![Span::styled(s, st)], x, msg, bubble: false }
    };

    for (i, m) in msgs.iter().enumerate() {
        let start = out.len();
        let prev = i.checked_sub(1).map(|p| &msgs[p]);
        let gap = prev.map(|p| m.ts - p.ts > 3600).unwrap_or(true);
        if gap {
            out.push(Row { spans: vec![], x: 0, msg: None, bubble: false });
            out.push(center(&day_label(m.ts), Style::default().fg(t.comment).add_modifier(Modifier::BOLD), None));
        }
        if let Some(s) = &m.system {
            for l in util::wrap(s, w.saturating_sub(4).max(10)) {
                out.push(center(&l, Style::default().fg(t.comment).add_modifier(Modifier::ITALIC), Some(i)));
            }
            spans_of[i] = (start, out.len());
            continue;
        }
        let chosen = sel == Some(i);
        let new_sender = gap || prev.map(|p| p.is_system() || p.from_me != m.from_me || p.handle != m.handle).unwrap_or(true);
        if new_sender && !gap {
            out.push(Row { spans: vec![], x: 0, msg: None, bubble: false });
        }
        // who (groups), and what it replies to
        if group && !m.from_me && new_sender {
            let name = contacts::short_for(&c.book, &m.handle);
            out.push(Row { spans: vec![Span::styled(name, Style::default().fg(avatar_color(t, &m.handle)))], x: 3, msg: Some(i), bubble: false });
        }
        if !m.reply_to.is_empty() {
            let (who, text) = msgs
                .iter()
                .find(|x| x.guid == m.reply_to)
                .map(|x| (c.sender_name(x), x.text.clone()))
                .or_else(|| th.quotes.get(&m.reply_to).cloned())
                .unwrap_or_else(|| ("".into(), "a message".into()));
            let s = format!("{} {}{}", if icons { "󰑚" } else { "↪" }, if who.is_empty() { String::new() } else { format!("{who}: ") }, text.replace('\n', " "));
            let s = trunc(&s, max_bubble);
            let x = if m.from_me { w.saturating_sub(width(&s) + 1) } else { 2 };
            out.push(Row { spans: vec![Span::styled(s, Style::default().fg(t.comment))], x: x as u16, msg: Some(i), bubble: false });
        }

        // the bubble
        let mut lines: Vec<(String, Style)> = Vec::new();
        let bg = if m.from_me { mine_bg } else { theirs_bg };
        let bg = if chosen && focused { blend(bg, t.fg, 0.12) } else { bg };
        let text_st = Style::default().fg(t.fg).bg(bg);
        if m.unsent {
            lines.push((format!("{} unsent a message", if m.from_me { "You" } else { "They" }), Style::default().fg(t.comment).bg(bg).add_modifier(Modifier::ITALIC)));
        } else {
            for para in m.text.split('\n') {
                for l in util::wrap(para, max_bubble - 2) {
                    lines.push((l, text_st));
                }
            }
            if !m.balloon.is_empty() {
                lines.push((format!("[{}]", m.balloon), Style::default().fg(t.fg_dim).bg(bg).add_modifier(Modifier::ITALIC)));
            }
            for a in &m.atts {
                let icon = if !icons { "@" } else if a.mime.starts_with("image/") || a.sticker { "󰋩" } else if a.mime.starts_with("video/") { "󰕧" } else if a.mime.starts_with("audio/") { "󰎆" } else { "󰁦" };
                let size = if a.size > 0 { format!(" · {}", util::human_size(a.size)) } else { String::new() };
                let missing = if a.path.exists() { "" } else { " · not downloaded" };
                lines.push((trunc(&format!("{icon} {}{size}{missing}", a.name), max_bubble - 2), Style::default().fg(t.aqua).bg(bg)));
            }
            if lines.is_empty() {
                lines.push(("…".into(), text_st));
            }
        }
        let inner = lines.iter().map(|(l, _)| width(l)).max().unwrap_or(1).max(1);
        let bw = inner + 2;
        let bx = if m.from_me { w.saturating_sub(bw + 1) } else { 2 };
        for (l, st) in lines {
            let pad = inner - width(&l);
            let spans = vec![Span::styled(" ", Style::default().bg(bg)), Span::styled(l, st), Span::styled(" ".repeat(pad + 1), Style::default().bg(bg))];
            out.push(Row { spans, x: bx as u16, msg: Some(i), bubble: true });
        }

        // under the bubble: reactions, edited, delivery
        let mut under: Vec<Span<'static>> = Vec::new();
        if !m.reactions.is_empty() {
            let mut counts: Vec<(String, usize, bool)> = Vec::new();
            for r in &m.reactions {
                match counts.iter_mut().find(|x| x.0 == r.emoji) {
                    Some(x) => {
                        x.1 += 1;
                        x.2 |= r.from.is_empty();
                    }
                    None => counts.push((r.emoji.clone(), 1, r.from.is_empty())),
                }
            }
            for (e, n, mine) in counts {
                let s = if n > 1 { format!("{e} {n} ") } else { format!("{e} ") };
                under.push(Span::styled(s, Style::default().fg(if mine { t.accent } else { t.fg_dim })));
            }
        }
        if m.edited && !m.unsent {
            under.push(Span::styled("Edited ", Style::default().fg(t.comment)));
        }
        if m.failed && m.from_me {
            under.push(Span::styled("Not Delivered ", Style::default().fg(t.red).add_modifier(Modifier::BOLD)));
        } else if Some(i) == last_mine && !m.unsent {
            let s = if m.read_ts > 0 && !group {
                format!("Read {}", util::short_time(m.read_ts))
            } else if m.delivered {
                "Delivered".into()
            } else if m.service.eq_ignore_ascii_case("SMS") || m.service.eq_ignore_ascii_case("RCS") {
                "Sent".into()
            } else {
                String::new()
            };
            if !s.is_empty() {
                under.push(Span::styled(format!("{s} "), Style::default().fg(t.comment)));
            }
        }
        if !under.is_empty() {
            let uw: usize = under.iter().map(|s| width(&s.content)).sum();
            let x = if m.from_me { w.saturating_sub(uw + 1) } else { 3 };
            out.push(Row { spans: under, x: x as u16, msg: Some(i), bubble: false });
        }
        spans_of[i] = (start, out.len());
    }
    (out, spans_of)
}

fn conversation(f: &mut Frame, t: &Theme, c: &mut ChatState, r: Rect, focused: bool, takes_keys: bool, icons: bool) {
    let buf = f.buffer_mut();
    let in_thread = focused && c.focus == ChatFocus::Thread;

    // header
    let (name, detail) = if let Some(h) = &c.new_to {
        (format!("New message to {}", contacts::name_for(&c.book, h)), contacts::pretty_handle(h))
    } else if let Some(ch) = c.thread_chat() {
        let detail = if ch.group {
            format!("{} people · {}", ch.handles.len() + 1, ch.service)
        } else {
            let h = ch.handles.first().map(|h| contacts::pretty_handle(h)).unwrap_or_default();
            if h == ch.name { ch.service.clone() } else { format!("{h} · {}", ch.service) }
        };
        (ch.name.clone(), detail)
    } else {
        (String::new(), String::new())
    };
    if name.is_empty() {
        empty_state(buf, t, r, "󰍩", "No conversation — w writes a new message");
    }
    let hx = r.x + 2;
    let hw = r.width.saturating_sub(4) as usize;
    let x = put(buf, hx, r.y, &name, hw, Style::default().fg(if in_thread { t.accent } else { t.fg }).add_modifier(Modifier::BOLD));
    if !detail.is_empty() {
        put(buf, x + 2, r.y, &detail, (hx as usize + hw).saturating_sub(x as usize + 2), t.dim());
    }
    hline(buf, r.x, r.y + 1, r.width, "─", Style::default().fg(blend(t.border, t.bg, 0.7)));

    // the message field: grows with its text, up to 6 lines
    let iw = r.width.saturating_sub(4);
    c.input.width = (iw as usize).saturating_sub(1).max(8);
    let rows = c.input.layout();
    let ih = (rows.len().clamp(1, 6) + 2) as u16;
    let ir = Rect { x: r.x + 1, y: r.y + r.height - ih, width: r.width.saturating_sub(2), height: ih };

    // transcript
    let tr = Rect { x: r.x + 1, y: r.y + 2, width: r.width.saturating_sub(2), height: r.height.saturating_sub(ih + 2) };
    if c.thread.is_some() && tr.height > 0 {
        let sel = c.thread.as_ref().and_then(|th| th.sel);
        let (rows_v, spans_of) = rows_for(t, c, tr.width, icons, sel, in_thread);
        let th = c.thread.as_mut().unwrap();
        th.height = tr.height as usize;
        th.total = rows_v.len();
        th.rows = spans_of;
        let h = th.height;
        let total = th.total;
        // keep the chosen message in view
        if th.follow {
            th.follow = false;
            match th.sel.and_then(|i| th.rows.get(i).copied()) {
                Some((a, b)) => {
                    let top = total.saturating_sub(h + th.scroll);
                    if a < top {
                        th.scroll = total.saturating_sub(a + h);
                    } else if b > top + h {
                        th.scroll = total.saturating_sub(b);
                    }
                }
                None => th.scroll = 0,
            }
        }
        th.scroll = th.scroll.min(total.saturating_sub(h));
        let top = total.saturating_sub(h + th.scroll);
        // bottom-aligned when it doesn't fill the view
        let pad = h.saturating_sub(total);
        for (k, row) in rows_v.iter().enumerate().skip(top).take(h) {
            let y = tr.y + (pad + k - top) as u16;
            if row.bubble && in_thread && row.msg == sel && sel.is_some() {
                put(buf, tr.x + row.x.saturating_sub(1), y, "▌", 1, Style::default().fg(t.accent));
            }
            buf.set_line(tr.x + row.x, y, &Line::from(row.spans.clone()), tr.width.saturating_sub(row.x));
        }
        if th.scroll > 0 {
            let s = format!(" ↓ {} more ", th.scroll);
            put(buf, tr.x + tr.width - width(&s) as u16 - 1, tr.y + tr.height - 1, &s, width(&s), Style::default().fg(t.bg).bg(t.comment));
        }
    }

    // the field
    let in_input = focused && c.focus == ChatFocus::Input;
    let bst = Style::default().fg(if in_input { t.accent } else { t.border });
    draw_box(buf, ir, bst);
    let service = c.thread_chat().map(|x| x.service.clone()).unwrap_or_default();
    let label = if c.editing.is_some() {
        " Edit message · Enter saves · Esc Esc cancels ".to_string()
    } else if in_input {
        " Enter send · Alt-Enter new line · Esc normal ".to_string()
    } else {
        " i to write ".to_string()
    };
    put(buf, ir.x + 2, ir.y, &label, (ir.width as usize).saturating_sub(4), Style::default().fg(if in_input { t.accent } else { t.comment }));
    let text_r = Rect { x: ir.x + 2, y: ir.y + 1, width: ir.width.saturating_sub(4), height: ir.height - 2 };
    let ed = &mut c.input;
    ed.height = text_r.height as usize;
    ed.scroll_to_cursor();
    let rows = ed.layout();
    let cur_row = Editor::row_of(&rows, ed.cur);
    let empty = ed.lines.len() == 1 && ed.lines[0].is_empty();
    if empty {
        let ph = if c.new_to.is_some() || service.eq_ignore_ascii_case("iMessage") || service.is_empty() { "iMessage" } else { "Text Message" };
        put(buf, text_r.x, text_r.y, ph, text_r.width as usize, Style::default().fg(blend(t.comment, t.bg, 0.6)).add_modifier(Modifier::ITALIC));
    }
    let mut cursor = None;
    for (i, row) in rows.iter().enumerate().skip(ed.scroll).take(text_r.height as usize) {
        let y = text_r.y + (i - ed.scroll) as u16;
        let line = &ed.lines[row.y];
        if !empty {
            let s: String = line[row.start..row.end].iter().collect();
            put(buf, text_r.x, y, &s, text_r.width as usize, Style::default().fg(t.fg));
        }
        if i == cur_row {
            let cx: usize = line[row.start..ed.cur.x.min(line.len()).max(row.start)].iter().map(|&ch| char_width(ch)).sum();
            cursor = Some((text_r.x + (cx as u16).min(text_r.width.saturating_sub(1)), y));
        }
    }
    if let Some((cx, cy)) = cursor {
        if in_input && takes_keys {
            f.set_cursor_position(Position { x: cx, y: cy });
        } else if in_input {
            if let Some(cell) = f.buffer_mut().cell_mut((cx, cy)) {
                cell.set_bg(t.border);
            }
        }
    }
}

fn draw_box(buf: &mut Buffer, r: Rect, st: Style) {
    if r.width < 2 || r.height < 2 {
        return;
    }
    let (x1, y1) = (r.x + r.width - 1, r.y + r.height - 1);
    hline(buf, r.x + 1, r.y, r.width - 2, "─", st);
    hline(buf, r.x + 1, y1, r.width - 2, "─", st);
    vline(buf, r.x, r.y + 1, r.height - 2, st);
    vline(buf, x1, r.y + 1, r.height - 2, st);
    for (x, y, s) in [(r.x, r.y, "╭"), (x1, r.y, "╮"), (r.x, y1, "╰"), (x1, y1, "╯")] {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_symbol(s).set_style(st);
        }
    }
}
