pub mod cal;
pub mod chat;
pub mod composer;
pub mod mail;

use crate::{
    app::{App, CalView, Confirm, Focus, Layout, Level, Mode, PickValue, Popup},
    editor::VMode,
    cal::Event,
    mail::compose,
    theme::{Theme, parse_hex},
    util::{self, pad_right, trunc, width},
};
use chrono::Local;
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Constraint, Layout as RLayout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let t = app.theme.clone();
    f.buffer_mut().set_style(area, t.base());
    app.rects.sidebar = Rect::default();
    app.rects.list = Rect::default();
    app.rects.reader = Rect::default();
    app.rects.cal = Rect::default();
    app.rects.compose = Rect::default();
    app.rects.compose_text = Rect::default();
    app.rects.chat_list = Rect::default();
    app.rects.chat_thread = Rect::default();

    let rows = RLayout::vertical([Constraint::Length(1), Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).split(area);
    tabline(f.buffer_mut(), app, rows[0]);
    let main = rows[1];
    if app.composer.is_some() {
        // the compose pane takes the right side (where the calendar sits in
        // split view); the mail (or calendar) stays on the left
        if main.width >= 100 {
            let w = ((main.width as f32) * app.cfg.split_ratio.clamp(0.3, 0.7)) as u16;
            let cols = RLayout::horizontal([Constraint::Length(w), Constraint::Length(1), Constraint::Min(10)]).split(main);
            let event = matches!(app.composer.as_ref().map(|c| &c.job), Some(crate::app::EditorJob::Event(_)));
            if app.layout == Layout::Cal || (event && app.layout == Layout::Split) {
                cal::draw(f, app, cols[0]);
            } else if app.layout == Layout::Chat {
                chat::draw(f, app, cols[0]);
            } else {
                mail::draw(f, app, cols[0]);
            }
            let sep_style = Style::default().fg(if app.focus == Focus::Compose { t.accent } else { t.border });
            vline(f.buffer_mut(), cols[1].x, cols[1].y, cols[1].height, sep_style);
            composer::draw(f, app, cols[2]);
        } else {
            if app.focus != Focus::Compose {
                app.focus = Focus::Compose;
            }
            composer::draw(f, app, main);
        }
    } else {
        if app.focus == Focus::Compose {
            app.focus = match app.layout {
                Layout::Cal => Focus::Cal,
                Layout::Chat => Focus::Chat,
                _ => Focus::List,
            };
        }
        draw_main(f, app, main);
    }
    statusline(f.buffer_mut(), app, rows[2]);
    cmdline(f.buffer_mut(), app, rows[3]);
    popups(f, app, area);
}

fn draw_main(f: &mut Frame, app: &mut App, main: Rect) {
    let t = app.theme.clone();
    match app.layout {
        Layout::Mail => mail::draw(f, app, main),
        Layout::Cal => cal::draw(f, app, main),
        Layout::Chat => chat::draw(f, app, main),
        Layout::Split => {
            let w = ((main.width as f32) * app.cfg.split_ratio.clamp(0.2, 0.8)) as u16;
            let cols = RLayout::horizontal([Constraint::Length(w), Constraint::Length(1), Constraint::Min(10)]).split(main);
            mail::draw(f, app, cols[0]);
            let sep_style = Style::default().fg(if app.focus == Focus::Cal { t.accent } else { t.border });
            vline(f.buffer_mut(), cols[1].x, cols[1].y, cols[1].height, sep_style);
            cal::draw(f, app, cols[2]);
        }
    }
}

// ---------------------------------------------------------------------------
// small drawing helpers

pub fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, w: usize, style: Style) -> u16 {
    if w == 0 {
        return x;
    }
    let s = trunc(s, w);
    buf.set_stringn(x, y, &s, w, style).0
}

pub fn fill(buf: &mut Buffer, r: Rect, style: Style) {
    buf.set_style(r, style);
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            if let Some(c) = buf.cell_mut((x, y)) {
                c.set_symbol(" ");
            }
        }
    }
}

pub fn vline(buf: &mut Buffer, x: u16, y: u16, h: u16, style: Style) {
    for yy in y..y + h {
        if let Some(c) = buf.cell_mut((x, yy)) {
            c.set_symbol("│").set_style(style);
        }
    }
}

pub fn hline(buf: &mut Buffer, x: u16, y: u16, w: u16, ch: &str, style: Style) {
    for xx in x..x + w {
        if let Some(c) = buf.cell_mut((xx, y)) {
            c.set_symbol(ch).set_style(style);
        }
    }
}

pub fn centered(r: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(r.width.saturating_sub(2));
    let h = h.min(r.height.saturating_sub(2));
    Rect { x: r.x + (r.width - w) / 2, y: r.y + (r.height - h) / 2, width: w, height: h }
}

pub fn empty_state(buf: &mut Buffer, t: &Theme, r: Rect, icon: &str, msg: &str) {
    if r.height < 3 {
        return;
    }
    let y = r.y + r.height / 2 - 1;
    let s = Style::default().fg(t.border);
    let iw = width(icon) as u16;
    put(buf, r.x + r.width.saturating_sub(iw) / 2, y, icon, r.width as usize, s);
    let mw = width(msg) as u16;
    put(buf, r.x + r.width.saturating_sub(mw) / 2, y + 2, msg, r.width as usize, t.dim());
}

// ---------------------------------------------------------------------------
// top: bufferline-like tabs

fn tabline(buf: &mut Buffer, app: &App, r: Rect) {
    let t = &app.theme;
    let base = if t.transparent { Style::default() } else { Style::default().bg(t.bg_dark) };
    fill(buf, r, base);
    let texts = app.chat.as_ref().map(|c| c.unread()).unwrap_or(0);
    let tabs = [
        (Layout::Mail, app.icons.get("mail"), "Mail".to_string()),
        (Layout::Cal, app.icons.get("cal"), "Calendar".to_string()),
        (Layout::Split, "󰯌", "Split".to_string()),
        (Layout::Chat, app.icons.get("chat"), if texts > 0 { format!("Messages {texts}") } else { "Messages".to_string() }),
    ];
    let mut x = r.x;
    for (l, icon, name) in tabs {
        let active = app.layout == l;
        let label = if app.icons.on { format!(" {icon} {name} ") } else { format!(" {name} ") };
        let w = width(&label) as u16 + 1;
        if x + w > r.x + r.width {
            break;
        }
        if active {
            let st = Style::default().bg(t.bg).fg(t.fg).add_modifier(Modifier::BOLD);
            buf.set_stringn(x, r.y, "▎", 1, Style::default().bg(t.bg).fg(t.accent));
            buf.set_stringn(x + 1, r.y, &label, label.len(), st);
        } else {
            buf.set_stringn(x + 1, r.y, &label, label.len(), base.fg(t.comment));
        }
        x += w;
    }
    // right: unread + date
    let unread: i64 = app
        .mail
        .as_ref()
        .map(|m| m.boxes.iter().filter(|b| b.role == crate::mail::db::Role::Inbox).map(|b| b.unread).sum())
        .unwrap_or(0);
    let date = Local::now().format("%a %b %-d").to_string();
    let mut right = format!(" {date} ");
    if unread > 0 {
        right = format!(" {} {unread}  {right}", app.icons.get("unread"));
    }
    let rw = width(&right) as u16;
    if r.width > rw + x - r.x {
        let rx = r.x + r.width - rw;
        put(buf, rx, r.y, &right, rw as usize, base.fg(t.comment));
        if unread > 0 {
            let s = format!(" {} {unread}", app.icons.get("unread"));
            put(buf, rx, r.y, &s, width(&s), base.fg(t.accent).add_modifier(Modifier::BOLD));
        }
    }
}

// ---------------------------------------------------------------------------
// bottom: lualine-like statusline + command line

fn statusline(buf: &mut Buffer, app: &App, r: Rect) {
    let t = &app.theme;
    let c_style = Style::default().bg(t.status_c).fg(t.fg_dim);
    fill(buf, r, c_style);
    let composer = app.composer.as_ref().filter(|_| app.focus == Focus::Compose);
    let chat_input = app
        .chat
        .as_ref()
        .filter(|c| app.focus == Focus::Chat && c.focus == crate::chat::pane::ChatFocus::Input)
        .map(|c| c.input.mode);
    let reader_visual = app
        .mail
        .as_ref()
        .filter(|_| app.focus == Focus::Reader)
        .and_then(|m| m.reader.as_ref())
        .and_then(|r| r.sel.as_ref())
        .filter(|s| !s.mouse)
        .map(|s| (s.active, s.linewise));
    let (mode_name, mode_col) = match (app.mode, &app.popup, composer) {
        (Mode::Normal, Popup::None, None) if reader_visual.is_some() => match reader_visual.unwrap() {
            (false, _) => ("CURSOR", t.mode_normal),
            (true, true) => (VMode::VisualLine.label(), t.mode_visual),
            (true, false) => (VMode::Visual.label(), t.mode_visual),
        },
        (Mode::Normal, Popup::None, None) if chat_input.is_some() => match chat_input.unwrap() {
            VMode::Insert => ("INSERT", t.mode_insert),
            VMode::Replace => ("REPLACE", t.red),
            m @ (VMode::Visual | VMode::VisualLine) => (m.label(), t.mode_visual),
            _ => ("NORMAL", t.mode_normal),
        },
        (Mode::Search, _, _) => ("SEARCH", t.mode_visual),
        (Mode::Command, _, _) => ("COMMAND", t.mode_command),
        (_, Popup::Picker(_), _) => ("PICKER", t.mode_insert),
        (_, _, Some(c)) => match (c.ed.prompt.as_ref().map(|p| p.kind), c.ed.mode) {
            (Some(':'), _) => ("COMMAND", t.mode_command),
            (Some(_), _) => ("SEARCH", t.mode_visual),
            (_, VMode::Insert) => ("INSERT", t.mode_insert),
            (_, VMode::Replace) => ("REPLACE", t.red),
            (_, m @ (VMode::Visual | VMode::VisualLine)) => (m.label(), t.mode_visual),
            _ => ("NORMAL", t.mode_normal),
        },
        _ => ("NORMAL", t.mode_normal),
    };
    let sep_r = if app.icons.on { "" } else { "" };
    let sep_l = if app.icons.on { "" } else { "" };
    let a = Style::default().bg(mode_col).fg(t.status_fg_on_mode).add_modifier(Modifier::BOLD);
    let b = Style::default().bg(t.status_b).fg(t.fg);
    let mut x = r.x;
    let seg = |buf: &mut Buffer, x: &mut u16, s: &str, st: Style| {
        let w = width(s) as u16;
        if *x + w <= r.x + r.width {
            buf.set_stringn(*x, r.y, s, w as usize, st);
            *x += w;
        }
    };
    seg(buf, &mut x, &format!(" {mode_name} "), a);
    seg(buf, &mut x, sep_r, Style::default().fg(mode_col).bg(t.status_b));

    // section b: where am I
    let (ctx, detail) = if let Some(c) = composer {
        let subj = c.header(if matches!(c.job, crate::app::EditorJob::Event(_)) { "Title" } else { "Subject" });
        let to = c.header("To");
        let mut d = String::new();
        if !to.is_empty() {
            d.push_str(&format!(" → {}", trunc(&to, 40)));
        } else if !subj.is_empty() {
            d.push_str(&format!(" {}", trunc(&subj, 40)));
        }
        if c.ed.modified() {
            d.push_str(" [+]");
        }
        (format!(" {} {} ", app.icons.get("drafts"), c.title()), d)
    } else if app.focus == Focus::Chat {
        let c = app.chat.as_ref();
        let n = c.map(|c| c.visible().len()).unwrap_or(0);
        let unread = c.map(|c| c.unread()).unwrap_or(0);
        let name = c.and_then(|c| c.thread_chat()).map(|x| x.name.clone()).unwrap_or_default();
        let mut d = format!(" {n} chats");
        if unread > 0 {
            d.push_str(&format!(" · {unread} unread"));
        }
        if let Some(f) = c.map(|c| c.filter.clone()).filter(|f| !f.is_empty()) {
            d.push_str(&format!(" · {} “{f}”", app.icons.get("search")));
        }
        (format!(" {} {} ", app.icons.get("chat"), if name.is_empty() { "Messages".to_string() } else { trunc(&name, 30) }), d)
    } else if app.focus == Focus::Cal || app.layout == Layout::Cal {
        let title = match app.cal.view {
            CalView::Day => app.cal.cursor.format("%a %b %-d, %Y").to_string(),
            CalView::Week | CalView::Agenda => app.cal.cursor.format("%b %Y").to_string(),
            CalView::Month => app.cal.cursor.format("%B %Y").to_string(),
            CalView::Year => app.cal.cursor.format("%Y").to_string(),
        };
        let n_cals = app.cal.calendars.len() - app.cal.calendars.iter().filter(|c| app.cal.hidden.contains(&c.id)).count();
        (
            format!(" {} {} · {} ", app.icons.get("cal"), app.cal.view.label(), title),
            {
                let n = app.events_on(app.cal.cursor).len();
                format!(" {n} event{} · {n_cals} calendars", if n == 1 { "" } else { "s" })
            },
        )
    } else if let Some(m) = &app.mail {
        let unread = m.rows.iter().filter(|r| r.thread_unread).count();
        let what = if m.threads { "conversations" } else { "messages" };
        let mut d = format!(" {} {what}", fmt_num(m.rows.len()));
        if m.raw_count >= m.limit {
            d.push('+');
        }
        if unread > 0 {
            d.push_str(&format!(" · {unread} unread"));
        }
        if !m.filter.is_empty() {
            d.push_str(&format!(" · {} “{}”", app.icons.get("search"), m.filter));
        }
        (format!(" {} {} ", app.icons.get("mail"), app.scope_title()), d)
    } else {
        (" termpost ".into(), String::new())
    };
    seg(buf, &mut x, &ctx, b);
    seg(buf, &mut x, sep_r, Style::default().fg(t.status_b).bg(t.status_c));
    seg(buf, &mut x, &detail, c_style);

    // right side
    let clock = Local::now().format("%-I:%M %p").to_string();
    let pos = if let Some(c) = composer {
        format!("{}:{}", c.ed.cur.y + 1, c.ed.cur.x + 1)
    } else if app.focus == Focus::Cal {
        String::new()
    } else if let Some(m) = &app.mail {
        if m.rows.is_empty() { "0/0".into() } else { format!("{}/{}", m.sel + 1, m.rows.len()) }
    } else {
        String::new()
    };
    let mut busy = if app.busy > 0 { format!("{} working… ", app.icons.get("sync")) } else { String::new() };
    if let Some(w) = app.outbox_watch.last() {
        let left = w.due - chrono::Utc::now().timestamp();
        busy = if w.sending || left <= 0 {
            format!("{} sending… ", app.icons.get("outbox"))
        } else {
            format!("{} sending in {left}s · u undo ", app.icons.get("outbox"))
        };
    }
    if let Some(left) = app.chat_delete_countdown() {
        busy = format!("{} deleting in {left}s · u undo ", app.icons.get("trash"));
    }
    let right_a = format!(" {} {clock} ", app.icons.get("clock"));
    let right_b = if pos.is_empty() { String::new() } else { format!(" {pos} ") };
    let total = width(&busy) + width(&right_b) + width(&right_a) + 2;
    if (r.width as usize) > total + (x - r.x) as usize {
        let mut rx = r.x + r.width - total as u16;
        buf.set_stringn(rx, r.y, &busy, busy.len(), c_style.fg(t.yellow));
        rx += width(&busy) as u16;
        if !right_b.is_empty() {
            buf.set_stringn(rx, r.y, sep_l, 1, Style::default().fg(t.status_b).bg(t.status_c));
            rx += 1;
            buf.set_stringn(rx, r.y, &right_b, right_b.len(), b);
            rx += width(&right_b) as u16;
        } else {
            rx += 1;
        }
        buf.set_stringn(rx, r.y, sep_l, 1, Style::default().fg(mode_col).bg(if right_b.is_empty() { t.status_c } else { t.status_b }));
        rx += 1;
        buf.set_stringn(rx, r.y, &right_a, right_a.len(), a);
    }
}

fn fmt_num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn cmdline(buf: &mut Buffer, app: &App, r: Rect) {
    let t = &app.theme;
    match app.mode {
        // shown in the popup instead
        Mode::Command | Mode::Search if app.cfg.cmdline_popup => return,
        Mode::Command | Mode::Search => {
            let p = if app.mode == Mode::Command { ":" } else { "/" };
            let s = format!("{p}{}", app.input);
            let w = width(&s) as u16;
            put(buf, r.x, r.y, &s, r.width as usize, Style::default().fg(t.fg));
            if let Some(c) = buf.cell_mut((r.x + w, r.y)) {
                c.set_symbol(" ").set_style(Style::default().bg(t.fg));
            }
            return;
        }
        Mode::Normal => {}
    }
    let composer = app.composer.as_ref().filter(|_| app.focus == Focus::Compose && matches!(app.popup, Popup::None));
    if let Some(p) = composer.and_then(|c| c.ed.prompt.as_ref()) {
        if app.cfg.cmdline_popup {
            return;
        }
        let s = format!("{}{}", p.kind, p.text);
        let w = width(&s) as u16;
        put(buf, r.x, r.y, &s, r.width as usize, Style::default().fg(t.fg));
        if let Some(c) = buf.cell_mut((r.x + w, r.y)) {
            c.set_symbol(" ").set_style(Style::default().bg(t.fg));
        }
        return;
    }
    // halfway through a key sequence, what can follow matters more than a message
    let status = app.status.as_ref().filter(|_| !(app.cfg.key_hints && !app.pending.is_empty()));
    if let Some((msg, lvl, _)) = status {
        let col = match lvl {
            Level::Info => t.fg_dim,
            Level::Ok => t.green,
            Level::Warn => t.yellow,
            Level::Error => t.red,
        };
        put(buf, r.x, r.y, msg, r.width.saturating_sub(12) as usize, Style::default().fg(col));
    } else if app.cfg.key_hints && matches!(app.popup, Popup::None) {
        let (hints, tail) = key_hints(app);
        let max = r.width.saturating_sub(12) as usize;
        let item_w = |k: &str, d: &str| 2 + width(k) + 1 + width(d);
        let tail_w: usize = tail.iter().map(|(k, d)| item_w(k, d)).sum::<usize>() + if tail.is_empty() { 0 } else { 3 };
        let (mut spans, mut w) = (Vec::new(), 0usize);
        let key_style = Style::default().fg(t.accent);
        let desc_style = Style::default().fg(t.comment);
        let mut cut = false;
        for (k, d) in hints.iter() {
            if cut || w + item_w(k, d) + tail_w > max {
                cut = true;
                continue;
            }
            spans.push(Span::styled("  ", desc_style));
            spans.push(Span::styled(k.to_string(), key_style));
            spans.push(Span::styled(format!(" {d}"), desc_style));
            w += item_w(k, d);
        }
        if !tail.is_empty() && w + tail_w <= max {
            // the always-there ones, set apart
            spans.push(Span::styled("  │", Style::default().fg(t.border)));
            w += 3;
            for (k, d) in tail.iter() {
                spans.push(Span::styled("  ", desc_style));
                spans.push(Span::styled(k.to_string(), key_style));
                spans.push(Span::styled(format!(" {d}"), desc_style));
                w += item_w(k, d);
            }
        }
        let _ = w;
        // drop the leading gap
        if let Some(sp) = spans.first_mut().filter(|sp| sp.content == "  ") {
            *sp = Span::raw("");
        }
        buf.set_line(r.x, r.y, &Line::from(spans), max as u16);
    }
    // showcmd
    let mut sc = String::new();
    if let Some(c) = app.count {
        sc.push_str(&c.to_string());
    }
    sc.push_str(&app.pending);
    if let Some(c) = composer {
        sc.push_str(&c.ed.pending());
    }
    if !sc.is_empty() {
        let w = width(&sc) as u16;
        put(buf, r.x + r.width.saturating_sub(w + 2), r.y, &sc, w as usize, t.dim());
    }
}

// ---------------------------------------------------------------------------
// popups

/// The `:` / `/` line as a floating box near the top, with the matching
/// commands under it (LazyVim / noice "command palette" style).
fn cmdline_popup(f: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let composer = app.composer.as_ref().filter(|_| app.focus == Focus::Compose && matches!(app.popup, Popup::None));
    let (kind, text, items, sel) = match app.mode {
        // the menu appears once something is typed (or Tab is pressed)
        Mode::Command => (':', app.input.as_str(), if app.input.is_empty() { vec![] } else { app.cmd_completions() }, app.cmd_sel),
        Mode::Search => ('/', app.input.as_str(), vec![], None),
        Mode::Normal => match composer.and_then(|c| c.ed.prompt.as_ref()) {
            Some(p) => (p.kind, p.text.as_str(), vec![], None),
            None => return,
        },
    };
    let search = kind != ':';
    let w = 72.min(area.width.saturating_sub(4)).max(20.min(area.width));
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + (area.height / 5).max(2).min(area.height.saturating_sub(3));
    let r = Rect { x, y, width: w, height: 3.min(area.height) };
    f.render_widget(Clear, r);
    let col = if search { t.yellow } else { t.accent };
    let title = if search { " Search " } else { " Cmdline " };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(col).bg(t.bg_float))
        .style(t.float())
        .title(Line::from(Span::styled(title, Style::default().fg(col).add_modifier(Modifier::BOLD))));
    // live search: how many messages match
    if app.mode == Mode::Search {
        if let Some(m) = app.mail.as_ref() {
            block = block.title_bottom(Line::from(Span::styled(format!(" {} matches ", m.rows.len()), t.dim())).right_aligned());
        }
    }
    let inner = block.inner(r);
    f.render_widget(block, r);
    let buf = f.buffer_mut();
    let icon = if search { format!("{} {kind}", app.icons.get("search")) } else { app.icons.get("cmdline").to_string() };
    let icon = format!(" {icon} ");
    let iw = width(&icon) as u16;
    put(buf, inner.x, inner.y, &icon, iw as usize, Style::default().fg(col).bg(t.bg_float).add_modifier(Modifier::BOLD));
    // keep the end of a long line (and the cursor) in view
    let room = inner.width.saturating_sub(iw + 1) as usize;
    let shown: String = {
        let mut s = text.to_string();
        while width(&s) > room {
            s.remove(0);
        }
        s
    };
    put(buf, inner.x + iw, inner.y, &shown, room, Style::default().fg(t.fg).bg(t.bg_float));
    if let Some(c) = buf.cell_mut((inner.x + iw + width(&shown) as u16, inner.y)) {
        c.set_symbol(" ").set_style(Style::default().bg(t.fg));
    }

    // completion menu, attached under the box
    if items.is_empty() {
        return;
    }
    let max_rows = 10usize.min(area.height.saturating_sub(y + 5) as usize).max(1);
    let n = items.len().min(max_rows);
    let first = match sel {
        Some(s) if s >= n => s + 1 - n,
        _ => 0,
    };
    let mr = Rect { x, y: y + 3, width: w, height: n as u16 + 2 };
    if mr.y + mr.height > area.y + area.height {
        return;
    }
    f.render_widget(Clear, mr);
    let more = match sel {
        _ if items.len() <= n => String::new(),
        Some(s) => format!(" {}/{} ", s + 1, items.len()),
        None => format!(" {} ", items.len()),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(t.border).bg(t.bg_float))
        .style(t.float())
        .title_bottom(Line::from(Span::styled(more, t.dim())).right_aligned());
    let mi = block.inner(mr);
    f.render_widget(block, mr);
    let buf = f.buffer_mut();
    let name_w = items.iter().map(|(n, _)| width(n)).max().unwrap_or(0).min(mi.width as usize / 2) + 2;
    for (row, (i, (name, desc))) in items.iter().enumerate().skip(first).take(n).enumerate() {
        let yy = mi.y + row as u16;
        let chosen = sel == Some(i);
        let bg = if chosen { t.bg_hl } else { t.bg_float };
        fill(buf, Rect { x: mi.x, y: yy, width: mi.width, height: 1 }, Style::default().bg(bg));
        if chosen {
            put(buf, mi.x, yy, "▎", 1, Style::default().fg(col).bg(bg));
        }
        put(buf, mi.x + 2, yy, name, name_w, Style::default().fg(if chosen { col } else { t.fg }).bg(bg).add_modifier(Modifier::BOLD));
        put(buf, mi.x + 2 + name_w as u16, yy, desc, (mi.width as usize).saturating_sub(name_w + 3), Style::default().fg(t.comment).bg(bg));
    }
}

fn float_block<'a>(t: &Theme, title: &'a str) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(t.accent).bg(t.bg_float))
        .style(t.float())
        .title(Line::from(Span::styled(format!(" {title} "), Style::default().fg(t.accent).add_modifier(Modifier::BOLD))))
}

fn popups(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme.clone();
    // which-key
    if !app.pending.is_empty()
        && matches!(app.popup, Popup::None)
        && (app.pending.starts_with("<Space>") || app.pending_at.elapsed().as_millis() > 400)
    {
        which_key(f, app, area);
    }
    if app.cfg.cmdline_popup {
        cmdline_popup(f, app, area);
    }
    match &app.popup {
        Popup::None => {}
        Popup::Help(scroll) => {
            let scroll = *scroll;
            app.rects.help_max = help(f, &t, area, scroll);
        }
        Popup::Picker(p) => {
            let filtered = p.filtered();
            let h = (filtered.len() as u16 + 4).clamp(6, area.height.saturating_sub(6).max(6)).min(24);
            let w = 72.min(area.width.saturating_sub(4));
            let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + 3.min(area.height / 6), width: w, height: h };
            f.render_widget(Clear, r);
            let block = float_block(&t, &p.title);
            let inner = block.inner(r);
            f.render_widget(block, r);
            let buf = f.buffer_mut();
            put(buf, inner.x + 1, inner.y, "", 2, Style::default().fg(t.accent));
            put(buf, inner.x + 3, inner.y, &p.query, inner.width as usize - 4, Style::default().fg(t.fg));
            let qw = width(&p.query) as u16;
            if let Some(c) = buf.cell_mut((inner.x + 3 + qw, inner.y)) {
                c.set_symbol(" ").set_style(Style::default().bg(t.fg));
            }
            let count = format!("{}/{}", filtered.len(), p.items.len());
            put(buf, inner.x + inner.width - width(&count) as u16 - 1, inner.y, &count, 10, t.dim());
            hline(buf, inner.x, inner.y + 1, inner.width, "─", Style::default().fg(t.border));
            let list_h = inner.height.saturating_sub(2) as usize;
            let off = p.sel.saturating_sub(list_h.saturating_sub(1));
            for (row, &i) in filtered.iter().skip(off).take(list_h).enumerate() {
                let it = &p.items[i];
                let y = inner.y + 2 + row as u16;
                let sel = off + row == p.sel;
                let st = if sel { Style::default().bg(t.bg_hl) } else { Style::default() };
                fill(buf, Rect { x: inner.x, y, width: inner.width, height: 1 }, st);
                if sel {
                    put(buf, inner.x, y, "▌", 1, st.fg(t.accent));
                }
                let mut x = inner.x + 2;
                if let Some(c) = it.checked {
                    put(buf, x, y, if c { "󰄲" } else { "󰄱" }, 2, st.fg(if c { t.green } else { t.comment }));
                    x += 2;
                }
                let icon_col = match &it.value {
                    PickValue::Calendar(id) => app.cal_by_id(id).map(|c| parse_hex(&c.color)).unwrap_or(t.accent),
                    _ => t.accent,
                };
                put(buf, x, y, it.icon, 2, st.fg(icon_col));
                x += 2;
                let dw = width(&it.detail).min(28);
                let lw = (inner.x + inner.width).saturating_sub(x + dw as u16 + 2) as usize;
                put(buf, x, y, &it.label, lw, if sel { st.fg(t.fg).add_modifier(Modifier::BOLD) } else { st.fg(t.fg) });
                put(buf, inner.x + inner.width - dw as u16 - 1, y, &it.detail, dw, st.fg(t.comment));
            }
        }
        Popup::Confirm(c) => confirm(f, app, &t, area, c),
        Popup::EventDetail(e) => {
            let e = e.clone();
            event_detail(f, app, &t, area, &e)
        }
    }
}

/// Icon colours, as mini.icons tints them in LazyVim.
#[derive(Clone, Copy)]
enum Hue {
    Blue,
    Green,
    Yellow,
    Orange,
    Purple,
    Aqua,
    Red,
    Grey,
}

/// One which-key row: key, icon (Nerd Font), icon colour, description.
/// A description starting with "+" is a group (another menu).
struct WK(&'static str, &'static str, Hue, &'static str);

/// Where the keys go, for which-key: each menu lists what applies there.
#[derive(Clone, Copy, PartialEq)]
enum Wk {
    List,
    Reader,
    Sidebar,
    Cal,
    Chat,
    Compose,
}

fn which_key_ctx(app: &App) -> (Wk, bool) {
    let ctx = match app.focus {
        Focus::Cal => Wk::Cal,
        Focus::Chat => Wk::Chat,
        Focus::Compose => Wk::Compose,
        Focus::Reader => Wk::Reader,
        Focus::Sidebar => Wk::Sidebar,
        _ => Wk::List,
    };
    let draft = matches!(ctx, Wk::List | Wk::Reader) && app.draft_under_cursor().is_some();
    (ctx, draft)
}

fn which_key_entries(pending: &str, ctx: Wk, draft: bool) -> Vec<WK> {
    use Hue::*;
    let mail = matches!(ctx, Wk::List | Wk::Reader | Wk::Sidebar);
    match pending {
        "<Space>" => {
            let mut v = Vec::new();
            // first, what you're on
            if draft {
                v.push(WK("S", "\u{f048a}", Green, "Send this draft"));
            }
            match ctx {
                Wk::Cal => {
                    v.push(WK("j", "\u{f0567}", Aqua, "Join the meeting on now"));
                    v.push(WK("n", "\u{f00f3}", Green, "New event"));
                    v.push(WK("C", "\u{f00f1}", Green, "Show / hide calendars"));
                    v.push(WK("e", "\u{f06fd}", Aqua, "Toggle sidebar"));
                    v.push(WK("r", "\u{f04e6}", Aqua, "Refresh"));
                    v.push(WK("w", "\u{f09eb}", Blue, "Write mail"));
                }
                Wk::Chat => {
                    v.push(WK("r", "\u{f04e6}", Aqua, "Reload Messages"));
                    v.push(WK("w", "\u{f09eb}", Blue, "Write mail"));
                    v.push(WK("n", "\u{f00f3}", Green, "New event"));
                    v.push(WK("j", "\u{f0567}", Aqua, "Join the meeting on now"));
                }
                _ => {
                    v.push(WK("w", "\u{f09eb}", Blue, "Write mail"));
                    v.push(WK("/", "\u{f0961}", Yellow, "Search all mail"));
                    v.push(WK("<Space>", "\u{f0770}", Yellow, "Go to mailbox"));
                    v.push(WK("d", "\u{f0dc8}", Orange, "Drafts (termpost + Mail)"));
                    if ctx != Wk::Compose {
                        v.push(WK("e", "\u{f06fd}", Aqua, "Toggle sidebar"));
                    }
                    v.push(WK("r", "\u{f04e6}", Aqua, "Check for new mail"));
                    v.push(WK("n", "\u{f00f3}", Green, "New event"));
                    v.push(WK("j", "\u{f0567}", Aqua, "Join the meeting on now"));
                }
            }
            // then the other tabs
            if mail || ctx == Wk::Compose {
                v.push(WK("c", "\u{f0e17}", Green, "Calendar"));
            } else {
                v.push(WK("m", "\u{f01f0}", Blue, "Mail"));
            }
            if ctx == Wk::Cal {
                v.push(WK("i", "\u{f0369}", Aqua, "Messages"));
            } else if ctx == Wk::Chat {
                v.push(WK("c", "\u{f0e17}", Green, "Calendar"));
            } else {
                v.push(WK("i", "\u{f0369}", Aqua, "Messages"));
            }
            v.push(WK("s", "\u{f0bcc}", Aqua, "Split: mail | calendar"));
            v.push(WK("t", "\u{f03d8}", Purple, "Theme"));
            v.push(WK("?", "\u{f02d7}", Grey, "All keys (help)"));
            v.push(WK("q", "\u{f0206}", Red, "+Quit"));
            v
        }
        "<Space>q" => vec![WK("q", "\u{f0206}", Red, "Quit termpost")],
        "g" if ctx == Wk::Cal => vec![
            WK("x", "\u{f0339}", Aqua, "Open the event's link"),
            WK("g", "\u{f0623}", Grey, "First hour"),
            WK("t", "\u{f0142}", Grey, "Next tab"),
            WK("T", "\u{f0141}", Grey, "Previous tab"),
        ],
        "g" if ctx == Wk::Chat => vec![
            WK("x", "\u{f059f}", Purple, "Open link in browser"),
            WK("g", "\u{f0623}", Grey, "Top"),
            WK("t", "\u{f0142}", Grey, "Next tab"),
            WK("T", "\u{f0141}", Grey, "Previous tab"),
        ],
        "g" => {
            let mut v = Vec::new();
            if matches!(ctx, Wk::List | Wk::Reader) {
                // about the open message first
                v.push(WK("x", "\u{f059f}", Purple, if ctx == Wk::Reader { "Open link / HTML in browser" } else { "Open HTML in browser" }));
                v.push(WK("l", "\u{f0339}", Purple, "List links"));
                v.push(WK("a", "\u{f00f3}", Green, "Event from this mail"));
            }
            v.extend([
                WK("i", "\u{f0d88}", Blue, "All inboxes"),
                WK("u", "\u{f01ee}", Blue, "Unread"),
                WK("f", "\u{f023b}", Red, "Flagged"),
                WK("s", "\u{f048a}", Blue, "Sent"),
                WK("d", "\u{f03eb}", Orange, "Drafts (Mail)"),
                WK("D", "\u{f12e1}", Orange, "Postponed drafts"),
                WK("A", "\u{f03e2}", Aqua, "Only with attachments"),
                WK("m", "\u{f0770}", Yellow, "Go to mailbox"),
                WK("r", "\u{f04e6}", Aqua, "Check for new mail"),
                WK("g", "\u{f0623}", Grey, "Top"),
                WK("t", "\u{f0142}", Grey, "Next tab"),
                WK("T", "\u{f0141}", Grey, "Previous tab"),
            ]);
            v
        }
        "z" => match ctx {
            Wk::Cal => vec![WK("z", "\u{f01a3}", Grey, "Center")],
            Wk::Reader => vec![WK("a", "\u{f027e}", Grey, "Quoted text on / off"), WK("t", "\u{f028c}", Blue, "Conversations on / off")],
            Wk::List | Wk::Sidebar => vec![WK("t", "\u{f028c}", Blue, "Conversations on / off"), WK("z", "\u{f01a3}", Grey, "Center")],
            _ => vec![],
        },
        "<C-w>" => vec![
            WK("h", "\u{f0141}", Grey, "Focus left"),
            WK("l", "\u{f0142}", Grey, "Focus right"),
            WK("w", "\u{f04e9}", Grey, "Next pane"),
            WK("v", "\u{f0bcc}", Aqua, "Split"),
            WK("o", "\u{f0293}", Aqua, "Only this pane"),
        ],
        "d" => vec![WK(
            "d",
            "\u{f01b4}",
            Red,
            match ctx {
                Wk::Cal => "Delete event",
                Wk::Chat => "Delete conversation (u undoes)",
                _ if draft => "Delete draft",
                _ => "Delete message",
            },
        )],
        "]" => match ctx {
            Wk::Reader => vec![WK("]", "\u{f04ad}", Grey, "Next message"), WK("a", "\u{f0066}", Aqua, "Next attachment")],
            Wk::List => vec![WK("a", "\u{f0066}", Aqua, "First attachment (in the reader)")],
            Wk::Cal => vec![WK("e", "\u{f04ad}", Green, "Next event")],
            _ => vec![],
        },
        "[" => match ctx {
            Wk::Reader => vec![WK("[", "\u{f04ae}", Grey, "Previous message"), WK("a", "\u{f0066}", Aqua, "Previous attachment")],
            Wk::List => vec![WK("a", "\u{f0066}", Aqua, "Last attachment (in the reader)")],
            Wk::Cal => vec![WK("e", "\u{f04ae}", Green, "Previous event")],
            _ => vec![],
        },
        "Z" => vec![WK("Z", "\u{f0206}", Red, "Quit"), WK("Q", "\u{f0206}", Red, "Quit")],
        _ => vec![],
    }
}

/// The bottom line's key hints: what you can type where you are. After a
/// prefix key (g, z, <Space>…), the keys that can follow it.
/// The second list (<Space>, g, ?) always fits; the first is cut to the width.
fn key_hints(app: &App) -> (Vec<(&'static str, &'static str)>, Vec<(&'static str, &'static str)>) {
    let (v, last) = key_hints_where(app);
    (v, if last { vec![("<Space>", "menu"), ("g", "go to"), ("?", "all keys")] } else { vec![] })
}

/// (hints, whether the global ones follow)
/// Whether the message selected in the list has attachments.
fn list_att(app: &App) -> bool {
    app.mail.as_ref().and_then(|m| m.rows.get(m.sel)).is_some_and(|r| r.att > 0)
}

fn join_label(service: &str) -> &'static str {
    match service {
        "Zoom" => "join Zoom",
        "Teams" => "join Teams",
        "Google Meet" => "join Meet",
        "Webex" => "join Webex",
        _ => "join meeting",
    }
}

fn key_hints_where(app: &App) -> (Vec<(&'static str, &'static str)>, bool) {
    let (ctx, draft) = which_key_ctx(app);
    if !app.pending.is_empty() {
        return (which_key_entries(&app.pending, ctx, draft).into_iter().map(|WK(k, _, _, d)| (k, d)).collect(), false);
    }
    let mut v: Vec<(&str, &str)> = Vec::new();
    match ctx {
        Wk::Compose => return (vec![], false), // the pane shows its own
        Wk::Reader => {
            let rd = app.mail.as_ref().and_then(|m| m.reader.as_ref());
            match rd.and_then(|r| r.sel.as_ref()).filter(|s| !s.mouse) {
                Some(s) if !s.active => {
                    return (vec![("h j k l w b e { }", "move"), ("s", "jump (flash)"), ("v", "select from here"), ("V", "select lines"), ("Esc", "done")], false);
                }
                Some(_) => return (vec![("y", "copy"), ("o", "other end"), ("ip", "paragraph"), ("v V", "chars / lines"), ("Esc", "back to cursor")], false),
                None => {}
            }
            if app.attachment_chosen() {
                v.extend([("⏎", "open attachment"), ("D", "save to Downloads"), ("]a", "next attachment"), ("Tab", "next link"), ("Esc", "clear")]);
            } else if rd.and_then(|r| r.link_sel).is_some() {
                v.extend([("⏎", "open link"), ("Y", "copy link"), ("Esc", "clear")]);
            } else if rd.is_some_and(|r| r.links.iter().any(|(u, _)| u.starts_with("att:"))) {
                v.extend([("]a", "choose attachment"), ("A", "all attachments")]);
            }
            if draft {
                v.extend([("S", "send draft"), ("e", "edit draft")]);
            }
            v.extend([("j/k", "scroll"), ("J/K", "message"), ("Tab", "links"), ("v", "select text"), ("r", "reply"), ("a", "reply all"), ("f", "forward"), ("za", "quotes"), ("h", "back")]);
        }
        Wk::List if list_att(app) => {
            if draft {
                v.extend([("S", "send draft"), ("⏎", "edit draft")]);
            } else {
                v.push(("⏎", "read"));
            }
            v.extend([("Tab", "choose attachment"), ("A", "all attachments"), ("r", "reply"), ("a", "reply all"), ("f", "forward"), ("dd", "delete"), ("/", "search")]);
        }
        Wk::List if draft => v.extend([("S", "send draft"), ("⏎", "edit draft"), ("dd", "delete"), ("j/k", "move")]),
        Wk::List => v.extend([
            ("⏎", "read"),
            ("r", "reply"),
            ("a", "reply all"),
            ("f", "forward"),
            ("w", "write"),
            ("e", "archive"),
            ("dd", "delete"),
            ("s", "flag"),
            ("U", "unread"),
            ("m", "move"),
            ("/", "search"),
        ]),
        Wk::Sidebar => v.extend([("j/k", "move"), ("⏎", "open mailbox"), ("w", "write"), ("/", "search")]),
        Wk::Cal => {
            // what the event under the cursor offers comes first
            match app.cal_current_event().map(|e| e.meeting.map(|m| m.service)) {
                Some(Some(s)) => v.extend([("⏎", join_label(s)), ("K", "details")]),
                Some(None) => v.push(("⏎", "details")),
                None => {}
            }
            v.extend([
                ("h/l j/k", "move"),
                ("H/L", "prev / next"),
                ("1-5", "day…agenda"),
                ("t", "today"),
                ("o", "new event"),
                ("e", "edit"),
                ("dd", "delete"),
                ("Tab", "next event"),
            ]);
        }
        Wk::Chat => {
            use crate::chat::pane::ChatFocus;
            let Some(c) = app.chat.as_ref() else { return (vec![], true) };
            match c.focus {
                ChatFocus::Input => return (vec![], false), // the input shows its own
                ChatFocus::List => {
                    if !c.deleting.is_empty() {
                        v.push(("u", "undo delete"));
                    }
                    v.extend([("⏎", "open"), ("i", "write"), ("w", "new message"), ("U", "read / unread"), ("dd", "delete"), ("/", "search")]);
                }
                ChatFocus::Thread => v.extend([
                    ("j/k", "choose message"),
                    ("t", "react"),
                    ("e", "edit"),
                    ("u", "unsend"),
                    ("⏎", "open attachment"),
                    ("i", "write"),
                    ("h", "back"),
                ]),
            }
        }
    }
    (v, true)
}

/// The which-key popup, after LazyVim's ("helix" preset): a rounded float in
/// the bottom-right corner, one `key ➜ icon description` per row, the keys
/// typed so far in the title. Tall lists flow into more columns.
fn which_key(f: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let (ctx, draft) = which_key_ctx(app);
    let entries = which_key_entries(&app.pending, ctx, draft);
    if entries.is_empty() {
        return;
    }
    let icons = app.icons.on;
    let hue = |h: Hue| match h {
        Hue::Blue => t.blue,
        Hue::Green => t.green,
        Hue::Yellow => t.yellow,
        Hue::Orange => t.orange,
        Hue::Purple => t.purple,
        Hue::Aqua => t.aqua,
        Hue::Red => t.red,
        Hue::Grey => t.comment,
    };
    let sep = if icons { "➜" } else { "->" };
    // special keys as which-key shows them
    let label = |k: &'static str| -> &'static str {
        match k {
            "<Space>" if icons => "\u{f1050}",
            "<Space>" => "SPC",
            _ => k,
        }
    };
    let key_w = entries.iter().map(|e| width(label(e.0))).max().unwrap_or(1);
    let desc_w = entries.iter().map(|e| width(e.3)).max().unwrap_or(1);
    let icon_w = if icons { 2 } else { 0 };
    // " key ➜ icon desc "
    let col_w = (1 + key_w + 1 + width(sep) + 1 + icon_w + desc_w + 1) as u16;
    // leave room for the statusline and command line below, and some air above
    let max_rows = (area.height.saturating_sub(6) * 2 / 3).max(4);
    let cols = (entries.len() as u16).div_ceil(max_rows).max(1);
    let rows = (entries.len() as u16).div_ceil(cols);
    let gap = 2u16;
    let w = (cols * col_w + (cols - 1) * gap + 2).min(area.width.saturating_sub(2));
    let h = rows + 2;
    let r = Rect {
        x: area.x + area.width.saturating_sub(w + 1),
        y: area.y + area.height.saturating_sub(h + 2),
        width: w,
        height: h.min(area.height),
    };
    f.render_widget(Clear, r);
    let keys = app.pending.replace("<Space>", "<leader>");
    let kb = if icons { "\u{f030c} " } else { "" };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        // the same frame as the ":" popup
        .border_style(Style::default().fg(t.accent).bg(t.bg_float))
        .style(t.float())
        .title(Line::from(vec![
            Span::styled(" ", Style::default()),
            Span::styled(format!("{kb}{keys}"), Style::default().fg(t.accent).add_modifier(Modifier::BOLD)),
            Span::styled(" ", Style::default()),
        ]))
        .title_bottom(Line::from(vec![
            Span::styled(" esc ", Style::default().fg(t.orange)),
            Span::styled("close ", Style::default().fg(t.comment)),
        ]).right_aligned());
    let inner = block.inner(r);
    f.render_widget(block, r);
    let buf = f.buffer_mut();
    let base = t.float();
    for (i, e) in entries.iter().enumerate() {
        let c = i as u16 / rows;
        let row = i as u16 % rows;
        let x0 = inner.x + c * (col_w + gap);
        let y = inner.y + row;
        if x0 >= inner.x + inner.width || y >= inner.y + inner.height {
            continue;
        }
        let room = (inner.x + inner.width - x0) as usize;
        let mut x = x0 + 1;
        let k = label(e.0);
        x = put(buf, x, y, k, key_w, base.fg(t.orange).add_modifier(Modifier::BOLD));
        x += (key_w - width(k)) as u16 + 1;
        x = put(buf, x, y, sep, width(sep), base.fg(t.comment));
        x += 1;
        if icons {
            put(buf, x, y, e.1, 1, base.fg(hue(e.2)));
            x += 2;
        }
        let used = (x - x0) as usize;
        let group = e.3.starts_with('+');
        let ds = if group { base.fg(t.purple).add_modifier(Modifier::BOLD) } else { base.fg(t.fg) };
        put(buf, x, y, e.3, room.saturating_sub(used + 1), ds);
    }
}

const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Everywhere",
        &[
            ("<Space>", "leader menu (which-key)"),
            (":", "command line  (:q :compose :search :view week :goto 2026-12-25 :theme …)"),
            ("  <Tab> <S-Tab>", "  in :, pick a command / argument    <Up> <Down> history"),
            ("gt / gT", "next / previous tab: Mail · Calendar · Split · Messages"),
            ("<C-h> <C-l>", "move focus between panes (also <C-w>h/l/w)"),
            ("<Space>s", "split view: mail left, calendar right"),
            ("<Space>e", "toggle sidebar"),
            ("c  <Space>c", "calendar only     <Space>m  mail only     <Space>i  Messages"),
            ("w  <Space>w / <Space>n", "write mail (compose) / new event"),
            ("? ", "this help        <Space>qq  :q  ZZ  quit"),
        ],
    ),
    (
        "Mail list",
        &[
            ("j k  gg G  <C-d> <C-u>", "move"),
            ("l  <CR>", "open conversation      h  sidebar"),
            ("/", "filter this mailbox (live)   <Space>/  search all mail"),
            ("r  R  f", "reply · reply all · forward (in the compose pane)"),
            ("w", "write a new message      c  calendar"),
            ("e", "archive              dd #  delete"),
            ("s", "flag / unflag        U  read / unread"),
            ("u", "undo the last delete, archive, move, junk, flag or read change"),
            ("m", "move to mailbox…     !  junk"),
            ("A", "attachments (⏎ open, ^S save)   gx open HTML in browser"),
            ("D", "save attachments to Downloads"),
            ("O", "open in Mail.app     ga create event from mail"),
            ("gi gu gf gs gd", "inboxes · unread · flagged · sent · drafts"),
            ("gA", "only messages with attachments, on / off (any mailbox)"),
            ("gm / <Space><Space>", "jump to any mailbox"),
            ("zt", "toggle conversations   gr  check for new mail"),
        ],
    ),
    (
        "Reader",
        &[
            ("j k  <C-d> <C-u>", "scroll"),
            ("J K  ]] [[", "next / previous message in conversation"),
            ("<Tab> <S-Tab>", "next / previous link or attachment (or click it)"),
            ("]a [a", "next / previous attachment  (Tab in the list: the first one)"),
            ("  <CR>  D", "  open the chosen attachment · save it to Downloads"),
            ("<CR>  o  gx", "open the chosen one     Y copy link    <Esc> clear"),
            ("D", "save the chosen attachment, or all, to Downloads"),
            ("gl", "list every link in the conversation"),
            ("v", "cursor: move to the start (h j k l w b e 0 $ { }) or click"),
            ("  v  V", "  then select text (or lines), o other end, ip paragraph"),
            ("  y  <Esc>", "  copy to the clipboard · back to the cursor (again: done)"),
            ("mouse drag", "select text; copied to the clipboard on release"),
            ("za  <CR>", "show / hide quoted text"),
            ("n p", "next / previous conversation"),
            ("h  q  <Esc>", "back to list"),
        ],
    ),
    (
        "Calendar",
        &[
            ("1-5  D W M Y A", "day · week · month · year · agenda   (v cycles)"),
            ("h l", "previous / next day"),
            ("j k", "move time cursor (day/week) · week (month/year)"),
            ("H L", "previous / next period"),
            ("t", "today"),
            ("<Tab> <S-Tab>", "cycle events on the selected day"),
            ("<CR>", "join its Zoom / Teams / Meet / Webex meeting (else: details)"),
            ("K  i", "event details  (⏎ there joins too)"),
            ("gx", "open the event's meeting or link"),
            ("<Space>j", "join the meeting on now (from 15 min before) — from any tab"),
            ("o / O", "new event / new all-day event (in the compose pane)"),
            ("e", "edit event        dd x  delete event"),
            ("<Space>C", "show / hide calendars"),
            ("<Space>t", "theme picker (live preview)  · :theme <name>"),
            ("u", "undo: a send (while “sending in Ns” shows), else the last mail action  · :outbox"),
            ("<CR> / e", "on a message in Drafts: continue writing it"),
            ("S  <Space>S", "on a message in Drafts: send it as it is (asks first)"),
            ("<Space>d", "drafts — termpost's and Mail.app's"),
        ],
    ),
    (
        "Messages  (<Space>i · :messages)",
        &[
            ("j k  gg G  <C-d> <C-u>", "next / previous chat — or message, in the conversation"),
            ("l  <CR> / h  <Esc>", "open the conversation / back to the chats"),
            ("i a o", "write in this chat: <CR> sends, <M-CR> new line, <Esc> normal mode (vim keys)"),
            ("w", "new message to a contact, number or address   (:text +1 555 0100)"),
            ("t", "react to the chosen message: ❤️ 👍 👎 😂 ‼️ ❓ or a recent emoji"),
            ("e", "edit your message (iMessage, within 15 minutes)"),
            ("u", "unsend your message (within 2 minutes; asks first)"),
            ("<CR> / D", "open / save the message's attachment or link"),
            ("U", "mark the chat read / unread"),
            ("dd  u", "in the chat list: delete the conversation (after messages_delete_delay s) · undo"),
            ("/  <Space><Space>", "filter chats · jump to a chat"),
            (":attach <file>", "send a file to this chat"),
            ("", "Messages stays hidden: termpost uses it in the background. Opening a"),
            ("", "conversation marks it read in Messages (messages_mark_read in the config)."),
            ("", "Reactions, edits, unsending and read state need Accessibility permission for"),
            ("", "your terminal. Replying in a thread isn't possible while Messages is hidden."),
        ],
    ),
    (
        "Compose pane (vim)",
        &[
            ("", "Opens beside the mail list (where the calendar is in split view)."),
            ("i a I A o O  <Esc>", "insert · append · line start/end · new line below/above · normal"),
            ("v V", "visual / visual-line selection"),
            ("h j k l w b e 0 ^ $", "move (counts work: 3w, 5j) · gj gk by screen line"),
            ("f t F T ; ,  % { }", "find in line · repeat · matching bracket · paragraph"),
            ("gg G  <C-d> <C-u>", "top / bottom · half page"),
            ("s", "flash jump: type a letter or two of where to go, then its label (ds… ys… too)"),
            ("d c y + motion", "delete / change / yank: dw ciw da( yy dd cc D C x"),
            ("p P  u <C-r>  .", "put · undo · redo · repeat last change"),
            ("J r R ~ gu gU", "join · replace · overwrite · case"),
            ("/ ? n N * #", "search  (:noh clears)   :%s/old/new/g  replace"),
            ("\"+y  \"+p", "copy to / paste from the macOS clipboard"),
            ("Tab", "complete To/Cc/Bcc addresses, Attach paths, calendars"),
            ("Enter", "in the header: next field (then the body)"),
            ("<C-n> <C-p>", "complete a word from the draft (insert mode)"),
            (":w  :wq ZZ  :q :q!", "save draft · send (asks first) · close · discard changes"),
            (":nvim", "continue in your external editor ($EDITOR)"),
            ("<C-h> <C-l>", "leave the pane to read mail, and come back"),
            ("", "After :wq: y send · e edit · m open in Mail.app · p postpone · D discard"),
        ],
    ),
];

/// Draws the keymaps; returns how far they can scroll.
fn help(f: &mut Frame, t: &Theme, area: Rect, scroll: usize) -> usize {
    let r = centered(area, 96, area.height.saturating_sub(4));
    f.render_widget(Clear, r);
    let block = float_block(t, "Keymaps");
    let inner = block.inner(r);
    f.render_widget(block, r);
    let mut lines: Vec<Line> = Vec::new();
    for (sec, items) in HELP {
        lines.push(Line::from(Span::styled(format!(" {sec}"), Style::default().fg(t.purple).add_modifier(Modifier::BOLD))));
        for (k, d) in items.iter() {
            lines.push(Line::from(vec![
                Span::styled(format!("   {}", pad_right(k, 24)), Style::default().fg(t.orange)),
                Span::styled(d.to_string(), Style::default().fg(t.fg)),
            ]));
        }
        lines.push(Line::from(""));
    }
    let max = lines.len().saturating_sub(inner.height as usize);
    let p = Paragraph::new(lines).scroll((scroll.min(max) as u16, 0));
    f.render_widget(p, inner);
    max
}

fn confirm(f: &mut Frame, app: &App, t: &Theme, area: Rect, c: &Confirm) {
    let key = |k: &str, d: &str| vec![Span::styled(format!(" {k} "), Style::default().fg(t.bg_float).bg(t.orange).add_modifier(Modifier::BOLD)), Span::styled(format!(" {d}   "), Style::default().fg(t.fg))];
    let (title, mut lines, keys): (&str, Vec<Line>, Vec<Span>) = match c {
        Confirm::Quit => ("Quit", vec![Line::from("Quit termpost?")], [key("y", "quit"), key("n", "cancel")].concat()),
        Confirm::Unsend { preview, .. } => (
            "Unsend",
            vec![
                Line::from("Unsend this message? It disappears for everyone on recent Apple devices."),
                Line::from(Span::styled(format!("“{preview}”"), t.dim())),
            ],
            [key("y", "unsend"), key("n", "cancel")].concat(),
        ),
        Confirm::DeleteEvent(e) => {
            let mut k = vec![key("y", if e.recurring { "this occurrence" } else { "delete" })];
            if e.recurring {
                k.push(key("a", "all future"));
            }
            k.push(key("n", "cancel"));
            (
                "Delete event",
                vec![
                    Line::from(Span::styled(e.title.clone(), Style::default().fg(t.fg).add_modifier(Modifier::BOLD))),
                    Line::from(Span::styled(event_when(e), t.dim())),
                ],
                k.concat(),
            )
        }
        Confirm::Send(d) => {
            let s = std::fs::read_to_string(&d.path).unwrap_or_default();
            let parsed = compose::parse_draft(d);
            let mut lines = Vec::new();
            for l in s.lines().take(6) {
                if let Some((k, v)) = l.split_once(':') {
                    if v.trim().is_empty() {
                        continue;
                    }
                    lines.push(Line::from(vec![
                        Span::styled(format!("{:>8} ", format!("{k}:")), Style::default().fg(t.comment)),
                        Span::styled(v.trim().to_string(), Style::default().fg(t.fg)),
                    ]));
                }
            }
            lines.push(Line::from(""));
            let body = s.split_once("\n\n").map(|x| x.1).unwrap_or("");
            for l in body.lines().filter(|l| !l.trim().is_empty()).take(4) {
                lines.push(Line::from(Span::styled(format!("  {}", trunc(l, 70)), Style::default().fg(t.fg_dim))));
            }
            if let Some(why) = &d.stale {
                lines.push(Line::from(""));
                for (i, chunk) in util::wrap(&format!("{why}."), 66).into_iter().enumerate() {
                    lines.push(Line::from(Span::styled(format!("  {}{chunk}", if i == 0 { "⚠ " } else { "  " }), Style::default().fg(t.red).add_modifier(Modifier::BOLD))));
                }
                lines.push(Line::from(Span::styled(if d.stale_ok { "    y again sends it anyway" } else { "    y twice sends it anyway · D discards it" }, Style::default().fg(t.red))));
            }
            if let Err(e) = parsed {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(format!("  ⚠ {e}"), Style::default().fg(t.red))));
            }
            let title = match d.meta.kind.as_str() {
                "reply" => "Send reply?",
                "replyall" => "Send reply to all?",
                "forward" => "Send forward?",
                _ => "Send message?",
            };
            (title, lines, [key("y", "send"), key("e", "edit"), key("m", "open in Mail"), key("p", "postpone"), key("D", "discard")].concat())
        }
    };
    lines.push(Line::from(""));
    lines.push(Line::from(keys));
    let w = 76.min(area.width.saturating_sub(4));
    let h = lines.len() as u16 + 2;
    let r = centered(area, w, h);
    f.render_widget(Clear, r);
    let block = float_block(t, title);
    let inner = block.inner(r);
    f.render_widget(block, r);
    f.render_widget(Paragraph::new(lines).style(t.float()), Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner });
    let _ = app;
}

pub fn event_when(e: &Event) -> String {
    let s = util::local(e.start_ts());
    let en = util::local(e.end_ts());
    if e.all_day {
        let last = util::local(e.end_ts() - 1);
        if last.date_naive() == s.date_naive() {
            format!("{} · all-day", s.format("%A, %B %-d, %Y"))
        } else {
            format!("{} – {} · all-day", s.format("%a, %b %-d"), last.format("%a, %b %-d, %Y"))
        }
    } else if s.date_naive() == en.date_naive() {
        format!("{} · {} – {}", s.format("%A, %B %-d, %Y"), util::short_time(e.start_ts()), util::short_time(e.end_ts()))
    } else {
        format!("{} {} – {} {}", s.format("%a, %b %-d"), util::short_time(e.start_ts()), en.format("%a, %b %-d"), util::short_time(e.end_ts()))
    }
}

pub fn event_detail_lines(app: &App, e: &Event, w: usize) -> Vec<Line<'static>> {
    let t = &app.theme;
    let cal = app.cal_by_id(&e.cal);
    let col = cal.map(|c| parse_hex(&c.color)).unwrap_or(t.accent);
    let ic = |n: &str| app.icons.get(n).to_string();
    let mut l: Vec<Line> = Vec::new();
    for (i, chunk) in util::wrap(&e.title, w.saturating_sub(3)).into_iter().enumerate() {
        l.push(Line::from(vec![
            Span::styled(if i == 0 { "▌ " } else { "  " }, Style::default().fg(col)),
            Span::styled(chunk, Style::default().fg(t.fg).add_modifier(Modifier::BOLD)),
        ]));
    }
    l.push(Line::from(""));
    let mut when = vec![Span::styled(format!("{} ", ic("clock")), Style::default().fg(t.comment)), Span::styled(event_when(e), Style::default().fg(t.fg))];
    if e.recurring {
        when.push(Span::styled(format!("  {} repeats", ic("repeat")), Style::default().fg(t.comment)));
    }
    l.push(Line::from(when));
    if let Some(c) = cal {
        l.push(Line::from(vec![
            Span::styled("● ", Style::default().fg(col)),
            Span::styled(format!("{} · {}", c.title, c.source), Style::default().fg(t.fg_dim)),
        ]));
    }
    if let Some(m) = &e.meeting {
        l.push(Line::from(vec![
            Span::styled(format!("{} ", ic("video")), Style::default().fg(t.aqua)),
            Span::styled(format!("{} meeting", m.service), Style::default().fg(t.aqua).add_modifier(Modifier::BOLD)),
            Span::styled("  ⏎ join", Style::default().fg(t.comment)),
        ]));
        l.push(Line::from(vec![Span::raw("  "), Span::styled(trunc(&util::link_display(&m.url), w.saturating_sub(3)), Style::default().fg(t.aqua).add_modifier(Modifier::UNDERLINED))]));
    }
    let place = e.place();
    if !place.is_empty() && !(e.meeting.as_ref().is_some_and(|m| m.service == place)) {
        for (i, chunk) in util::wrap(&place, w.saturating_sub(3)).into_iter().enumerate() {
            l.push(Line::from(vec![
                Span::styled(if i == 0 { format!("{} ", ic("loc")) } else { "  ".into() }, Style::default().fg(t.comment)),
                Span::styled(chunk, Style::default().fg(t.fg)),
            ]));
        }
    }
    if !e.url.is_empty() && e.meeting.as_ref().is_none_or(|m| util::link_target(&e.url) != m.url) {
        l.push(Line::from(vec![
            Span::styled(format!("{} ", ic("link")), Style::default().fg(t.comment)),
            Span::styled(trunc(&e.url, w.saturating_sub(3)), Style::default().fg(t.aqua).add_modifier(Modifier::UNDERLINED)),
        ]));
    }
    if !e.alarms.is_empty() {
        let a: Vec<String> = e.alarms.iter().map(|m| if *m == 0 { "at start".into() } else if m % 60 == 0 { format!("{}h before", m / 60) } else { format!("{m}m before") }).collect();
        l.push(Line::from(vec![Span::styled(format!("{} ", ic("bell")), Style::default().fg(t.comment)), Span::styled(a.join(", "), Style::default().fg(t.fg_dim))]));
    }
    if e.organizer.is_some() || !e.attendees.is_empty() {
        l.push(Line::from(""));
        if let Some(o) = &e.organizer {
            let n = if o.name.is_empty() { o.email.clone() } else { o.name.clone() };
            l.push(Line::from(vec![Span::styled(format!("{} ", ic("people")), Style::default().fg(t.comment)), Span::styled(format!("{n} (organizer)"), Style::default().fg(t.fg))]));
        }
        for a in e.attendees.iter().take(14) {
            let (sym, c) = match a.status.as_str() {
                "accepted" => (ic("check"), t.green),
                "declined" => (ic("cross"), t.red),
                "tentative" => (ic("question"), t.yellow),
                _ => ("·".to_string(), t.comment),
            };
            let n = if a.name.is_empty() { a.email.clone() } else { a.name.clone() };
            l.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(format!("{sym} "), Style::default().fg(c)),
                Span::styled(trunc(&format!("{n}{}", if a.me { " (you)" } else { "" }), w.saturating_sub(6)), Style::default().fg(t.fg_dim)),
            ]));
        }
        if e.attendees.len() > 14 {
            l.push(Line::from(Span::styled(format!("    … {} more", e.attendees.len() - 14), t.dim())));
        }
    }
    if !e.notes.trim().is_empty() {
        l.push(Line::from(""));
        for line in e.notes.replace("\r\n", "\n").lines().take(60) {
            for chunk in util::wrap(line, w.saturating_sub(2)) {
                l.push(Line::from(Span::styled(chunk, Style::default().fg(t.fg_dim))));
            }
        }
    }
    l
}

fn event_detail(f: &mut Frame, app: &App, t: &Theme, area: Rect, e: &Event) {
    let w = 72.min(area.width.saturating_sub(4));
    let mut lines = event_detail_lines(app, e, w as usize - 4);
    lines.push(Line::from(""));
    let k = |k: &str, d: &str| vec![Span::styled(format!(" {k} "), Style::default().fg(t.bg_float).bg(t.orange).add_modifier(Modifier::BOLD)), Span::styled(format!(" {d}  "), Style::default().fg(t.fg))];
    let mut keys = Vec::new();
    if let Some(m) = &e.meeting {
        keys.push(k("⏎", &format!("join {}", m.service)));
    }
    keys.extend([k("e", "edit"), k("x", "delete")]);
    if e.meeting.is_none() {
        keys.push(k("gx", "open link"));
    }
    keys.push(k("q", "close"));
    lines.push(Line::from(keys.concat()));
    let h = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let r = centered(area, w, h);
    f.render_widget(Clear, r);
    let block = float_block(t, "Event");
    let inner = block.inner(r);
    f.render_widget(block, r);
    f.render_widget(Paragraph::new(lines).style(t.float()), Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner });
}
