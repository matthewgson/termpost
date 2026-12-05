pub mod cal;
pub mod mail;

use crate::{
    app::{App, CalView, Confirm, Focus, Layout, Level, Mode, PickValue, Popup},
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

    let rows = RLayout::vertical([Constraint::Length(1), Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).split(area);
    tabline(f.buffer_mut(), app, rows[0]);
    let main = rows[1];
    match app.layout {
        Layout::Mail => mail::draw(f, app, main),
        Layout::Cal => cal::draw(f, app, main),
        Layout::Split => {
            let w = ((main.width as f32) * app.cfg.split_ratio.clamp(0.2, 0.8)) as u16;
            let cols = RLayout::horizontal([Constraint::Length(w), Constraint::Length(1), Constraint::Min(10)]).split(main);
            mail::draw(f, app, cols[0]);
            let sep_style = Style::default().fg(if app.focus == Focus::Cal { t.accent } else { t.border });
            vline(f.buffer_mut(), cols[1].x, cols[1].y, cols[1].height, sep_style);
            cal::draw(f, app, cols[2]);
        }
    }
    statusline(f.buffer_mut(), app, rows[2]);
    cmdline(f.buffer_mut(), app, rows[3]);
    popups(f, app, area);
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
    let tabs = [(Layout::Mail, app.icons.get("mail"), "Mail"), (Layout::Cal, app.icons.get("cal"), "Calendar"), (Layout::Split, "󰯌", "Split")];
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
    let (mode_name, mode_col) = match (app.mode, &app.popup) {
        (Mode::Search, _) => ("SEARCH", t.mode_visual),
        (Mode::Command, _) => ("COMMAND", t.mode_command),
        (_, Popup::Picker(_)) => ("PICKER", t.mode_insert),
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
    let (ctx, detail) = if app.focus == Focus::Cal || app.layout == Layout::Cal {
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
    let pos = if app.focus == Focus::Cal {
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
    if let Some((msg, lvl, _)) = &app.status {
        let col = match lvl {
            Level::Info => t.fg_dim,
            Level::Ok => t.green,
            Level::Warn => t.yellow,
            Level::Error => t.red,
        };
        put(buf, r.x, r.y, msg, r.width.saturating_sub(12) as usize, Style::default().fg(col));
    }
    // showcmd
    let mut sc = String::new();
    if let Some(c) = app.count {
        sc.push_str(&c.to_string());
    }
    sc.push_str(&app.pending);
    if !sc.is_empty() {
        let w = width(&sc) as u16;
        put(buf, r.x + r.width.saturating_sub(w + 2), r.y, &sc, w as usize, t.dim());
    }
}

// ---------------------------------------------------------------------------
// popups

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
        && (app.pending == "<Space>" || app.pending_at.elapsed().as_millis() > 400)
    {
        which_key(f, app, area);
    }
    match &app.popup {
        Popup::None => {}
        Popup::Help(scroll) => help(f, &t, area, *scroll),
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

struct WK(&'static str, &'static str);

fn which_key(f: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let cal = app.focus == Focus::Cal;
    let entries: Vec<WK> = match app.pending.as_str() {
        "<Space>" => vec![
            WK("c", "compose mail"),
            WK("n", "new event"),
            WK("/", "search all mail"),
            WK("<Space>", "go to mailbox"),
            WK("e", "toggle sidebar"),
            WK("s", "split mail | calendar"),
            WK("m", "mail only"),
            WK("k", "calendar only"),
            WK("d", "drafts (termpost + Mail)"),
            WK("C", "show/hide calendars"),
            WK("t", "theme"),
            WK("r", "refresh / check mail"),
            WK("?", "help"),
            WK("q", "quit"),
        ],
        "g" if cal => vec![WK("g", "first hour"), WK("t", "next tab"), WK("T", "previous tab")],
        "g" => vec![
            WK("i", "all inboxes"),
            WK("u", "unread"),
            WK("f", "flagged"),
            WK("s", "sent"),
            WK("d", "drafts (Mail)"),
            WK("D", "postponed drafts"),
            WK("m", "go to mailbox"),
            WK("r", "check for new mail"),
            WK("a", "add event from mail"),
            WK("x", "open HTML in browser"),
            WK("g", "top"),
            WK("t", "next tab"),
            WK("T", "previous tab"),
        ],
        "z" => vec![WK("t", "toggle conversations"), WK("a", "toggle quoted text"), WK("z", "center")],
        "<C-w>" => vec![WK("h", "focus left"), WK("l", "focus right"), WK("w", "next pane"), WK("v", "split"), WK("o", "only this")],
        "d" => vec![WK("d", if cal { "delete event" } else { "delete message" })],
        "]" => vec![WK("]", "next message"), WK("e", "next event")],
        "[" => vec![WK("[", "previous message"), WK("e", "previous event")],
        "Z" => vec![WK("Z", "quit"), WK("Q", "quit")],
        _ => vec![],
    };
    if entries.is_empty() {
        return;
    }
    let col_w = 26u16;
    let cols = ((area.width.saturating_sub(4)) / col_w).max(1);
    let rows = (entries.len() as u16).div_ceil(cols);
    let h = rows + 2;
    let r = Rect { x: area.x, y: area.y + area.height.saturating_sub(h + 2), width: area.width, height: h };
    f.render_widget(Clear, r);
    let title = format!("{} ", app.pending);
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(t.border).bg(t.bg_float))
        .style(t.float())
        .title(Line::from(Span::styled(format!(" {title}"), Style::default().fg(t.purple).add_modifier(Modifier::BOLD))));
    let inner = block.inner(r);
    f.render_widget(block, r);
    let buf = f.buffer_mut();
    for (i, e) in entries.iter().enumerate() {
        let c = i as u16 / rows;
        let row = i as u16 % rows;
        let x = inner.x + 2 + c * col_w;
        let y = inner.y + row;
        let kw = width(e.0) as u16;
        put(buf, x, y, e.0, 9, Style::default().fg(t.orange).add_modifier(Modifier::BOLD));
        put(buf, x + kw + 1, y, "→", 1, Style::default().fg(t.comment));
        put(buf, x + kw + 3, y, e.1, (col_w - kw - 4) as usize, Style::default().fg(t.fg));
    }
}

const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Everywhere",
        &[
            ("<Space>", "leader menu (which-key)"),
            (":", "command line  (:q :compose :search :view week :goto 2026-12-25 :theme …)"),
            ("gt / gT", "next / previous tab: Mail · Calendar · Split"),
            ("<C-h> <C-l>", "move focus between panes (also <C-w>h/l/w)"),
            ("<Space>s", "split view: mail left, calendar right"),
            ("<Space>e", "toggle sidebar"),
            ("<Space>c / <Space>n", "compose mail / new event"),
            ("? ", "this help        q  quit (list / calendar)"),
        ],
    ),
    (
        "Mail list",
        &[
            ("j k  gg G  <C-d> <C-u>", "move"),
            ("l  <CR>", "open conversation      h  sidebar"),
            ("/", "filter this mailbox (live)   <Space>/  search all mail"),
            ("r  R  f", "reply · reply all · forward (opens $EDITOR)"),
            ("c", "compose"),
            ("e", "archive              dd #  delete"),
            ("s", "flag / unflag        u  read / unread"),
            ("m", "move to mailbox…     !  junk"),
            ("A", "attachments          gx open HTML in browser"),
            ("O", "open in Mail.app     ga create event from mail"),
            ("gi gu gf gs gd", "inboxes · unread · flagged · sent · drafts"),
            ("gm / <Space><Space>", "jump to any mailbox"),
            ("zt", "toggle conversations   gr  check for new mail"),
        ],
    ),
    (
        "Reader",
        &[
            ("j k  <C-d> <C-u>", "scroll"),
            ("J K  ]] [[", "next / previous message in conversation"),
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
            ("<CR>  K", "event details"),
            ("o / O", "new event / new all-day event (opens $EDITOR)"),
            ("e", "edit event        dd x  delete event"),
            ("<Space>C", "show / hide calendars"),
            ("<Space>t", "theme picker (live preview)  · :theme <name>"),
            ("u", "undo send (while “sending in Ns” shows)  · :outbox"),
            ("<CR> / e", "on a message in Drafts: continue writing it in your editor"),
            ("<Space>d", "drafts — termpost's and Mail.app's"),
        ],
    ),
    (
        "Compose",
        &[
            ("", "Drafts open in your editor with From/To/Cc/Bcc/Subject/Attach headers."),
            ("", "Save & quit, then: y send · e edit · m open in Mail.app · p postpone · D discard"),
            ("", "Attach: ~/path/file.pdf, ~/other.png"),
        ],
    ),
];

fn help(f: &mut Frame, t: &Theme, area: Rect, scroll: usize) {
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
}

fn confirm(f: &mut Frame, app: &App, t: &Theme, area: Rect, c: &Confirm) {
    let key = |k: &str, d: &str| vec![Span::styled(format!(" {k} "), Style::default().fg(t.bg_float).bg(t.orange).add_modifier(Modifier::BOLD)), Span::styled(format!(" {d}   "), Style::default().fg(t.fg))];
    let (title, mut lines, keys): (&str, Vec<Line>, Vec<Span>) = match c {
        Confirm::Quit => ("Quit", vec![Line::from("Quit termpost?")], [key("y", "quit"), key("n", "cancel")].concat()),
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
    if !e.location.is_empty() {
        for (i, chunk) in util::wrap(&e.location, w.saturating_sub(3)).into_iter().enumerate() {
            l.push(Line::from(vec![
                Span::styled(if i == 0 { format!("{} ", ic("loc")) } else { "  ".into() }, Style::default().fg(t.comment)),
                Span::styled(chunk, Style::default().fg(t.fg)),
            ]));
        }
    }
    if !e.url.is_empty() {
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
    lines.push(Line::from([k("e", "edit"), k("x", "delete"), k("gx", "open link"), k("q", "close")].concat()));
    let h = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let r = centered(area, w, h);
    f.render_widget(Clear, r);
    let block = float_block(t, "Event");
    let inner = block.inner(r);
    f.render_widget(block, r);
    f.render_widget(Paragraph::new(lines).style(t.float()), Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner });
}
