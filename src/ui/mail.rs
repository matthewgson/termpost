use super::{empty_state, fill, hline, put, vline};
use crate::{
    app::{App, Focus, SideKind},
    mail::{
        compose,
        db::{self, MsgRow},
        msg::{self, LineKind},
    },
    theme::{Theme, avatar_color, blend},
    util::{self, initials, pad_left, trunc, width},
};
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme.clone();
    let buf = f.buffer_mut();
    let Some(m) = app.mail.as_ref() else {
        empty_state(buf, &t, area, "󰇮", "Mail is unavailable — see the message below");
        return;
    };

    // Responsive columns: sidebar | list | reader, collapsing as space shrinks.
    let mut x = area.x;
    let mut w = area.width;
    let side_w = if m.show_sidebar && area.width >= 110 { 24 } else { 0 };
    if side_w > 0 {
        let r = Rect { x, y: area.y, width: side_w, height: area.height };
        app.rects.sidebar = r;
        sidebar(buf, app, r);
        x += side_w;
        w -= side_w;
        let on = matches!(app.focus, Focus::Sidebar | Focus::List);
        vline(buf, x, area.y, area.height, Style::default().fg(if on { t.accent } else { t.border }).bg(t.bg));
        x += 1;
        w -= 1;
    } else if app.focus == Focus::Sidebar {
        app.focus = Focus::List;
    }
    let both = w >= 92;
    if both {
        let list_w = ((w as f32) * 0.42).clamp(40.0, 64.0) as u16;
        let lr = Rect { x, y: area.y, width: list_w, height: area.height };
        app.rects.list = lr;
        list(buf, app, lr);
        let on = matches!(app.focus, Focus::List | Focus::Reader);
        vline(buf, x + list_w, area.y, area.height, Style::default().fg(if on { t.accent } else { t.border }));
        let rr = Rect { x: x + list_w + 1, y: area.y, width: w - list_w - 1, height: area.height };
        app.rects.reader = rr;
        reader(buf, app, rr);
    } else {
        let r = Rect { x, y: area.y, width: w, height: area.height };
        if app.focus == Focus::Reader && app.mail.as_ref().map(|m| m.reader.is_some()).unwrap_or(false) {
            app.rects.reader = r;
            reader(buf, app, r);
        } else {
            if app.focus == Focus::Reader {
                app.focus = Focus::List;
            }
            app.rects.list = r;
            list(buf, app, r);
        }
    }
}

/// Selection background in the focused pane: the accent mixed into the
/// background (Apple Mail's blue selection); other panes keep the neutral one.
fn sel_bg(t: &Theme) -> ratatui::style::Color {
    blend(t.accent, t.bg, 0.28)
}

fn sidebar(buf: &mut Buffer, app: &mut App, r: Rect) {
    let t = app.theme.clone();
    fill(buf, r, t.side());
    let focused = app.focus == Focus::Sidebar;
    let m = app.mail.as_mut().unwrap();
    let h = r.height as usize;
    let mut off = 0;
    if m.side_sel >= h.saturating_sub(1) {
        off = m.side_sel + 2 - h;
    }
    for (row, (i, it)) in m.sidebar.iter().enumerate().skip(off).take(h).enumerate() {
        let y = r.y + row as u16;
        match &it.kind {
            SideKind::Header => {
                put(buf, r.x + 1, y, &it.label, r.width as usize - 2, Style::default().fg(if focused { t.accent } else { t.comment }).add_modifier(Modifier::BOLD));
            }
            SideKind::Scope(_) | SideKind::AttFilter => {
                let filter = matches!(it.kind, SideKind::AttFilter);
                let current = match &it.kind {
                    SideKind::Scope(sc) => *sc == m.scope,
                    _ => m.att_only,
                };
                let sel = i == m.side_sel && focused;
                let st = if sel { t.side().bg(sel_bg(&t)) } else { t.side() };
                fill(buf, Rect { x: r.x, y, width: r.width, height: 1 }, st);
                if sel {
                    put(buf, r.x, y, "▌", 1, st.fg(t.accent));
                }
                let fg = if current { t.accent } else { t.fg };
                put(buf, r.x + 2, y, it.icon, 2, st.fg(if current { t.accent } else { t.comment }));
                // the filter is a switch: it says when it is on
                let cnt = if filter && m.att_only { "on".to_string() } else if it.unread > 0 { it.unread.to_string() } else { String::new() };
                let lw = r.width as usize - 6 - cnt.len();
                let mut ls = st.fg(fg);
                if current {
                    ls = ls.add_modifier(Modifier::BOLD);
                }
                put(buf, r.x + 4, y, &it.label, lw, ls);
                if !cnt.is_empty() {
                    put(buf, r.x + r.width - cnt.len() as u16 - 1, y, &cnt, cnt.len(), st.fg(t.comment));
                }
            }
        }
    }
    let _ = off;
}

fn list(buf: &mut Buffer, app: &mut App, r: Rect) {
    let t = app.theme.clone();
    let compact = app.cfg.list_density == "compact";
    let focused = app.focus == Focus::List;
    let title = app.scope_title();
    let icons_on = app.icons.on;
    let ic_flag = app.icons.get("flag");
    let ic_att = app.icons.get("attach");
    let ic_reply = app.icons.get("reply");
    let ic_fwd = app.icons.get("fwd");
    let ic_thread = app.icons.get("thread");
    let m = app.mail.as_mut().unwrap();

    // header
    let hdr = Rect { x: r.x, y: r.y, width: r.width, height: 1 };
    put(buf, r.x + 1, r.y, &title, r.width as usize - 2, Style::default().fg(if focused { t.accent } else { t.fg }).add_modifier(Modifier::BOLD));
    if m.att_only {
        let s = format!(" {ic_att} with attachments ");
        let sw = width(&s) as u16;
        let fw = if m.filter.is_empty() { 0 } else { width(&m.filter) as u16 + 4 };
        if sw + fw + width(&title) as u16 + 4 < r.width {
            put(buf, r.x + r.width - sw - fw - 1, r.y, &s, sw as usize, Style::default().fg(t.bg).bg(t.aqua).add_modifier(Modifier::BOLD));
        }
    }
    if !m.filter.is_empty() {
        let s = format!(" /{} ", m.filter);
        let sw = width(&s) as u16;
        if sw + width(&title) as u16 + 4 < r.width {
            put(buf, r.x + r.width - sw - 1, r.y, &s, sw as usize, Style::default().fg(t.yellow));
        }
    }
    let _ = hdr;

    let rh: usize = if compact { 1 } else { 4 };
    let body_h = r.height.saturating_sub(1) as usize;
    m.list_height = body_h;
    let vis = (body_h / rh).max(1);
    if m.sel < m.offset {
        m.offset = m.sel;
    } else if m.sel >= m.offset + vis {
        m.offset = m.sel + 1 - vis;
    }
    if m.rows.is_empty() {
        let msg = if m.filter.is_empty() { "No messages" } else { "No matches" };
        empty_state(buf, &t, Rect { y: r.y + 1, height: r.height - 1, ..r }, "󰇯", msg);
        return;
    }
    let sep_col = blend(t.border, t.bg, 0.55);
    for (k, row) in m.rows.iter().enumerate().skip(m.offset).take(vis) {
        let y = r.y + 1 + ((k - m.offset) * rh) as u16;
        let sel = k == m.sel;
        let unread = row.thread_unread;
        let base = if sel { Style::default().bg(if focused { sel_bg(&t) } else { t.bg_hl }) } else { Style::default() };
        let rows_h = if compact { 1 } else { 3 };
        fill(buf, Rect { x: r.x, y, width: r.width, height: rows_h.min((r.y + r.height - y) as u16) }, base);
        if sel {
            for yy in y..y + rows_h as u16 {
                if yy < r.y + r.height {
                    put(buf, r.x, yy, "▌", 1, base.fg(if focused { t.accent } else { t.comment }));
                }
            }
        }
        // gutter: unread dot / replied / flag
        if unread {
            put(buf, r.x + 1, y, "●", 1, base.fg(t.accent));
        } else if icons_on && row.answered() {
            put(buf, r.x + 1, y, ic_reply, 1, base.fg(t.comment));
        } else if icons_on && row.forwarded() {
            put(buf, r.x + 1, y, ic_fwd, 1, base.fg(t.comment));
        }
        if row.flagged {
            put(buf, r.x + 2, y, ic_flag, 1, base.fg(t.orange));
        }
        let date = util::list_date(row.date);
        let dw = width(&date);
        let x0 = r.x + 4;
        let avail = (r.width as usize).saturating_sub(5);
        let name_style = if unread { base.fg(t.fg).add_modifier(Modifier::BOLD) } else { base.fg(t.fg_dim) };
        if compact {
            let sw = (avail / 4).clamp(10, 22);
            put(buf, x0, y, &util::pad_right(row.from_display(), sw), sw, name_style);
            let rest = avail.saturating_sub(sw + dw + 2);
            let subj = if row.subject.is_empty() { "(No Subject)" } else { &row.subject };
            let xe = put(buf, x0 + sw as u16 + 1, y, subj, rest, if unread { base.fg(t.fg).add_modifier(Modifier::BOLD) } else { base.fg(t.fg) });
            let used = (xe - (x0 + sw as u16 + 1)) as usize;
            if used + 4 < rest {
                put(buf, xe, y, &format!(" — {}", row.summary), rest - used, base.fg(t.comment));
            }
            put(buf, r.x + r.width - dw as u16 - 1, y, &date, dw, base.fg(t.comment));
            if row.att > 0 {
                let a = if icons_on { ic_att } else { "@" };
                put(buf, r.x + r.width - dw as u16 - 3, y, a, 1, base.fg(t.aqua).add_modifier(Modifier::BOLD));
            }
            continue;
        }
        // line 1: sender ............ date
        let mut name = row.from_display().to_string();
        if row.thread_count > 1 {
            name = format!("{name}");
        }
        put(buf, x0, y, &name, avail.saturating_sub(dw + 1), name_style);
        put(buf, r.x + r.width - dw as u16 - 1, y, &date, dw, base.fg(if unread { t.accent } else { t.comment }));
        // line 2: subject ...... [att] [count]
        // the paperclip (with the number of files when more than one) in
        // colour, then the conversation count
        let att = match row.att {
            0 => String::new(),
            1 => (if icons_on { ic_att } else { "@" }).to_string(),
            n => format!("{}{n}", if icons_on { ic_att } else { "@" }),
        };
        let thr = if row.thread_count > 1 { if icons_on { format!("{ic_thread}{}", row.thread_count) } else { format!("({})", row.thread_count) } } else { String::new() };
        let bw = width(&att) + width(&thr) + if !att.is_empty() && !thr.is_empty() { 1 } else { 0 };
        let subj = if row.subject.is_empty() { "(No Subject)" } else { &row.subject };
        put(buf, x0, y + 1, subj, avail.saturating_sub(bw + 1), if unread { base.fg(t.fg).add_modifier(Modifier::BOLD) } else { base.fg(t.fg) });
        let bx = r.x + r.width - bw as u16 - 1;
        if !att.is_empty() {
            put(buf, bx, y + 1, &att, width(&att), base.fg(t.aqua).add_modifier(Modifier::BOLD));
        }
        if !thr.is_empty() {
            put(buf, r.x + r.width - width(&thr) as u16 - 1, y + 1, &thr, width(&thr), base.fg(t.comment));
        }
        // line 3: preview, led by the (first) attachment's name
        if y + 2 < r.y + r.height {
            let mut px = x0;
            if row.att > 0 && !row.att_name.is_empty() {
                let more = if row.att > 1 { format!(" +{}", row.att - 1) } else { String::new() };
                let chip = format!("{} {}{more}", if icons_on { ic_att } else { "@" }, util::trunc(&row.att_name, (avail / 2).max(12)));
                px = put(buf, px, y + 2, &chip, avail, base.fg(t.aqua));
                px = put(buf, px, y + 2, "  ", 2, base);
            }
            let used = (px - x0) as usize;
            put(buf, px, y + 2, &row.summary, avail.saturating_sub(used), base.fg(t.comment));
        }
        // separator
        if y + 3 < r.y + r.height {
            hline(buf, x0, y + 3, r.width.saturating_sub(5), "─", Style::default().fg(sep_col));
        }
    }
    // scrollbar
    let total = m.rows.len();
    if total > vis && body_h > 2 {
        let bar_h = ((vis * body_h) / total).max(1);
        let pos = (m.offset * body_h) / total;
        for i in 0..bar_h {
            let yy = r.y + 1 + (pos + i).min(body_h - 1) as u16;
            put(buf, r.x + r.width - 1, yy, "▐", 1, Style::default().fg(t.border));
        }
    }
}

/// Body lines as styled ratatui lines, with each line's links as
/// (start column, end column, conversation-wide link id).
fn body_lines(t: &Theme, body: &msg::Rendered, gids: &[usize], sel: Option<usize>) -> Vec<(Line<'static>, Vec<(usize, usize, usize)>)> {
    let link = Style::default().fg(t.aqua).add_modifier(Modifier::UNDERLINED);
    let chosen = Style::default().fg(t.bg).bg(t.aqua).add_modifier(Modifier::BOLD);
    body.lines
        .iter()
        .map(|l| {
            let (prefix, cut, base) = match l.kind {
                LineKind::Quote => {
                    let depth = l.text.chars().take_while(|c| *c == '>' || *c == ' ').filter(|c| *c == '>').count().max(1);
                    let txt = l.text.trim_start_matches(['>', ' ']);
                    let cols = [t.blue, t.purple, t.aqua, t.yellow];
                    let pre = Span::styled("▎".repeat(depth.min(4)) + " ", Style::default().fg(cols[(depth - 1) % 4]));
                    (Some(pre), l.text.len() - txt.len(), Style::default().fg(t.comment).add_modifier(Modifier::ITALIC))
                }
                LineKind::QuoteHeader | LineKind::Signature | LineKind::Link => (None, 0, Style::default().fg(t.comment)),
                LineKind::Fold => (None, 0, Style::default().fg(t.purple).add_modifier(Modifier::ITALIC)),
                LineKind::Text => (None, 0, Style::default().fg(t.fg)),
            };
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut col = 0;
            if let Some(p) = prefix {
                col += width(&p.content);
                spans.push(p);
            }
            let mut hits = Vec::new();
            let mut pos = cut;
            let mut links = l.links.clone();
            links.sort_by_key(|k| k.start);
            for k in links {
                let (ks, ke) = (k.start.max(pos), k.end);
                if ke <= ks || !l.text.is_char_boundary(ks) || !l.text.is_char_boundary(ke) {
                    continue;
                }
                if ks > pos {
                    let seg = &l.text[pos..ks];
                    col += width(seg);
                    spans.push(Span::styled(seg.to_string(), base));
                }
                let seg = &l.text[ks..ke];
                let gid = gids.get(k.url).copied().unwrap_or(usize::MAX);
                let w = width(seg);
                hits.push((col, col + w, gid));
                col += w;
                spans.push(Span::styled(seg.to_string(), if Some(gid) == sel { chosen } else { link }));
                pos = ke;
            }
            if pos < l.text.len() {
                spans.push(Span::styled(l.text[pos..].to_string(), base));
            }
            (Line::from(spans), hits)
        })
        .collect()
}

/// The conversation-wide index of a link (or `att:<id>:<n>` attachment),
/// adding it on first sight with its text and line.
fn link_gid(links: &mut Vec<String>, text: &mut Vec<String>, line: &mut Vec<usize>, url: &str, label: &str, li: usize) -> usize {
    match links.iter().position(|x| x == url) {
        Some(i) => i,
        None => {
            links.push(url.to_string());
            text.push(label.to_string());
            line.push(li);
            links.len() - 1
        }
    }
}

fn reader(buf: &mut Buffer, app: &mut App, r: Rect) {
    let t = app.theme.clone();
    let focused = app.focus == Focus::Reader;
    let fold_default = app.cfg.fold_quotes;
    let ic_att = app.icons.get("attach");
    let ic_dot = app.icons.get("dot");
    let ic_flag = app.icons.get("flag");
    let mbox_names: Vec<(i64, String)> = app.mail.as_ref().unwrap().boxes.iter().map(|b| (b.id, b.name.clone())).collect();
    let acct_of: Vec<(i64, String)> = app.mail.as_ref().unwrap().boxes.iter().map(|b| (b.id, app.account_name(&b.account))).collect();
    let m = app.mail.as_mut().unwrap();
    let Some(rd) = m.reader.as_ref() else {
        empty_state(buf, &t, r, "󰇰", "No message selected");
        return;
    };
    let pad = 2u16;
    let inner_w = r.width.saturating_sub(pad * 2 + 1) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut offsets = Vec::new();

    // conversation header
    let subject = rd.rows.first().map(|x| x.subject.clone()).unwrap_or_default();
    lines.push(Line::from(""));
    for chunk in util::wrap(if subject.is_empty() { "(No Subject)" } else { &subject }, inner_w) {
        lines.push(Line::from(Span::styled(chunk, Style::default().fg(if focused { t.accent } else { t.fg }).add_modifier(Modifier::BOLD))));
    }
    if rd.rows.len() > 1 {
        lines.push(Line::from(Span::styled(format!("{} messages", rd.rows.len()), t.dim())));
    }
    lines.push(Line::from(""));

    let rows: Vec<MsgRow> = rd.rows.clone();
    let link_sel = rd.link_sel;
    let mut links: Vec<String> = Vec::new();
    let mut link_text: Vec<String> = Vec::new();
    let mut link_line: Vec<usize> = Vec::new();
    let mut link_hits: Vec<(usize, usize, usize, usize)> = Vec::new();
    // download buttons: (line, col0, col1, message id, attachment index)
    let mut save_hits: Vec<(usize, usize, usize, i64, usize)> = Vec::new();
    let unfolded = rd.unfolded.clone();
    let focus_idx = rd.focus;
    let many = rows.len() > 1;
    let ic_dl = app.icons.get("download");
    let chip = Style::default().fg(t.aqua).bg(t.bg_hl);
    let chip_sel = Style::default().fg(t.bg).bg(t.aqua).add_modifier(Modifier::BOLD);
    let dl_btn = Style::default().fg(t.green).bg(t.bg_hl).add_modifier(Modifier::BOLD);

    // Every attachment in the conversation, up top, with the message it came in.
    let all_att: Vec<(usize, i64, msg::Attachment)> = rows
        .iter()
        .enumerate()
        .flat_map(|(ci, row)| match m.bodies.get(&row.id) {
            Some(Some(p)) => p.attachments.iter().map(|a| (ci, row.id, a.clone())).collect(),
            _ => vec![],
        })
        .collect();
    if many && !all_att.is_empty() {
        let n_msgs = all_att.iter().map(|a| a.0).collect::<std::collections::HashSet<_>>().len();
        let n = all_att.len();
        lines.push(Line::from(vec![
            Span::styled(format!("{ic_att} {n} attachment{} in {n_msgs} message{}", if n == 1 { "" } else { "s" }, if n_msgs == 1 { "" } else { "s" }), Style::default().fg(t.aqua).add_modifier(Modifier::BOLD)),
            Span::styled("   Tab / ]a choose · ⏎ open · D save all to Downloads", t.dim()),
        ]));
        for (ci, id, a) in &all_att {
            let li = lines.len();
            let gid = link_gid(&mut links, &mut link_text, &mut link_line, &format!("att:{id}:{}", a.index), &a.name, li);
            let row = &rows[*ci];
            let who = row.from_display().split([' ', ',']).find(|w| !w.is_empty()).unwrap_or("").to_string();
            let tail = format!("  {}  ·  {who}, {}", util::att_size(a.size), util::list_date(row.date));
            let name = format!(" {} ", trunc(&a.name, inner_w.saturating_sub(width(&tail) + 9).max(12)));
            let dl = format!(" {ic_dl} ");
            let (c0, c1) = (2, 2 + width(&name));
            link_hits.push((li, c0, c1, gid));
            save_hits.push((li, c1, c1 + width(&dl), *id, a.index));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(name, if link_sel == Some(gid) { chip_sel } else { chip }),
                Span::styled(dl, dl_btn),
                Span::styled(tail, t.dim()),
            ]));
        }
        lines.push(Line::from(""));
    }
    let mut card_ranges = Vec::new();
    for (ci, row) in rows.iter().enumerate() {
        let start = lines.len();
        offsets.push(start);
        let parsed = m.bodies.get(&row.id).cloned();
        let (name, addr) = match parsed.as_ref().and_then(|p| p.as_ref()).and_then(|p| p.from.first().cloned()) {
            Some((n, a)) => (if n.is_empty() { a.clone() } else { n }, a),
            None => (row.from_display().to_string(), row.sender_addr.clone()),
        };
        let av = avatar_color(&t, &addr);
        let badge = format!(" {} ", initials(&name, &addr));
        let date = util::long_date(row.date);
        let mut hdr = vec![
            Span::styled(badge.clone(), Style::default().bg(av).fg(t.bg).add_modifier(Modifier::BOLD)),
            Span::raw(" "),
        ];
        if !row.read {
            hdr.push(Span::styled(format!("{ic_dot} "), Style::default().fg(t.accent)));
        }
        if row.flagged {
            hdr.push(Span::styled(format!("{ic_flag} "), Style::default().fg(t.orange)));
        }
        let used: usize = hdr.iter().map(|s| width(&s.content)).sum();
        let name_w = inner_w.saturating_sub(used + width(&date) + 2);
        let nm = trunc(&name, name_w);
        let nmw = width(&nm);
        hdr.push(Span::styled(nm, Style::default().fg(t.fg).add_modifier(Modifier::BOLD)));
        let gap = inner_w.saturating_sub(used + nmw + width(&date));
        hdr.push(Span::raw(" ".repeat(gap)));
        hdr.push(Span::styled(date, t.dim()));
        lines.push(Line::from(hdr));

        let indent = " ".repeat(width(&badge) + 1);
        let addr_line = if name != addr { format!("{indent}{addr}") } else { String::new() };
        if !addr_line.is_empty() {
            lines.push(Line::from(Span::styled(trunc(&addr_line, inner_w), t.dim())));
        }
        let (to, cc) = match parsed.as_ref().and_then(|p| p.as_ref()) {
            Some(p) if !p.to.is_empty() || !p.cc.is_empty() => (p.to.clone(), p.cc.clone()),
            _ => {
                let rc = db::recipients(&m.conn, row.id).unwrap_or_default();
                (rc.to, rc.cc)
            }
        };
        let names = |v: &[(String, String)]| v.iter().map(|(n, a)| if n.is_empty() { a.clone() } else { n.clone() }).collect::<Vec<_>>().join(", ");
        if !to.is_empty() {
            lines.push(Line::from(vec![Span::styled(format!("{indent}To: "), t.dim()), Span::styled(trunc(&names(&to), inner_w.saturating_sub(indent.len() + 4)), Style::default().fg(t.fg_dim))]));
        }
        if !cc.is_empty() {
            lines.push(Line::from(vec![Span::styled(format!("{indent}Cc: "), t.dim()), Span::styled(trunc(&names(&cc), inner_w.saturating_sub(indent.len() + 4)), Style::default().fg(t.fg_dim))]));
        }
        if many {
            let mb = mbox_names.iter().find(|x| x.0 == row.mailbox).map(|x| x.1.clone()).unwrap_or_default();
            let ac = acct_of.iter().find(|x| x.0 == row.mailbox).map(|x| x.1.clone()).unwrap_or_default();
            lines.push(Line::from(Span::styled(format!("{indent}{mb} — {ac}"), Style::default().fg(blend(t.comment, t.bg, 0.7)))));
        }
        // this message's attachments, under its header
        if let Some(Some(p)) = parsed.as_ref() {
            if !p.attachments.is_empty() {
                let mut spans: Vec<Span> = vec![Span::raw(indent.clone())];
                let mut col = width(&indent);
                for a in &p.attachments {
                    let name = format!(" {ic_att} {} · {} ", trunc(&a.name, 36), util::att_size(a.size));
                    let dl = format!(" {ic_dl} ");
                    let w = width(&name) + width(&dl);
                    if col + w > inner_w && spans.len() > 1 {
                        lines.push(Line::from(std::mem::take(&mut spans)));
                        spans.push(Span::raw(indent.clone()));
                        col = width(&indent);
                    }
                    let li = lines.len();
                    let gid = link_gid(&mut links, &mut link_text, &mut link_line, &format!("att:{}:{}", row.id, a.index), &a.name, li);
                    link_hits.push((li, col, col + width(&name), gid));
                    save_hits.push((li, col + width(&name), col + w, row.id, a.index));
                    spans.push(Span::styled(name, if link_sel == Some(gid) { chip_sel } else { chip }));
                    spans.push(Span::styled(dl, dl_btn));
                    spans.push(Span::raw(" "));
                    col += w + 1;
                }
                lines.push(Line::from(spans));
                if !many {
                    let what = if p.attachments.len() == 1 { "save to Downloads" } else { "save all to Downloads" };
                    lines.push(Line::from(Span::styled(format!("{indent}Tab / ]a choose · ⏎ open · D {what}"), t.dim())));
                }
            }
        }
        lines.push(Line::from(""));

        match parsed {
            None => lines.push(Line::from(Span::styled("Loading…", t.dim()))),
            Some(None) => {
                for chunk in util::wrap(&row.summary, inner_w) {
                    lines.push(Line::from(Span::styled(chunk, Style::default().fg(t.fg))));
                }
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled("Mail hasn't downloaded this message yet — press O to open it in Mail.app.", Style::default().fg(t.yellow))));
            }
            Some(Some(p)) => {
                let unf = unfolded.contains(&row.id);
                let fold = fold_default && !unf && (many || true);
                let key = (row.id, inner_w as u16, fold);
                let body = if let Some(b) = m.render_cache.get(&key) {
                    b.clone()
                } else {
                    let rich = msg::body_rich(&p, inner_w);
                    let b = msg::render_body(&rich, inner_w, fold);
                    if m.render_cache.len() > 300 {
                        m.render_cache.clear();
                    }
                    m.render_cache.insert(key, b.clone());
                    b
                };
                // conversation-wide link ids, in reading order
                let gids: Vec<usize> = body.urls.iter().map(|u| link_gid(&mut links, &mut link_text, &mut link_line, u, "", usize::MAX)).collect();
                for (line, hits) in body_lines(&t, &body, &gids, link_sel) {
                    let li = lines.len();
                    for &(c0, c1, gid) in &hits {
                        if gid < links.len() {
                            if link_line[gid] == usize::MAX {
                                link_line[gid] = li;
                            }
                            // the link's words, from its first appearance
                            if link_line[gid] + 3 > li && link_text[gid].len() < 80 {
                                let seg: String = line.spans.iter().map(|s| s.content.as_ref()).collect::<String>();
                                let seg = util::slice_cols(&seg, c0, c1);
                                if !link_text[gid].is_empty() {
                                    link_text[gid].push(' ');
                                }
                                link_text[gid].push_str(seg.trim());
                            }
                        }
                        link_hits.push((li, c0, c1, gid));
                    }
                    lines.push(line);
                }
            }
        }
        lines.push(Line::from(""));
        card_ranges.push((start, lines.len(), ci == focus_idx));
        if ci + 1 < rows.len() {
            lines.push(Line::from(Span::styled("─".repeat(inner_w), Style::default().fg(blend(t.border, t.bg, 0.7)))));
            lines.push(Line::from(""));
        }
    }

    let rd = m.reader.as_mut().unwrap();
    rd.card_offsets = offsets;
    rd.total_lines = lines.len();
    rd.height = r.height as usize;
    if rd.follow_focus {
        rd.follow_focus = false;
        rd.scroll = rd.card_offsets.get(rd.focus).copied().unwrap_or(0);
    }
    // Tab from the list: the first attachment, once it is drawn
    if rd.want_att {
        if let Some(g) = links.iter().position(|u| u.starts_with("att:")) {
            rd.want_att = false;
            rd.link_sel = Some(g);
            rd.link_follow = true;
        }
    }
    // bring the selected link into view
    if rd.link_follow {
        rd.link_follow = false;
        if let Some(&li) = rd.link_sel.and_then(|g| link_line.get(g)) {
            let h = r.height as usize;
            if li < rd.scroll + 1 || li + 2 > rd.scroll + h {
                rd.scroll = li.saturating_sub(h / 3);
            }
        }
    }
    rd.plain = lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>()).collect();
    // keep the visual-mode cursor in view
    if let Some(s) = rd.sel.as_ref().filter(|s| !s.mouse) {
        let h = r.height as usize;
        if s.cur.line < rd.scroll {
            rd.scroll = s.cur.line;
        } else if s.cur.line >= rd.scroll + h {
            rd.scroll = s.cur.line + 1 - h;
        }
    }
    let max = lines.len().saturating_sub(r.height as usize / 2);
    rd.scroll = rd.scroll.min(max);
    let scroll = rd.scroll;
    let x0 = r.x + pad;
    rd.origin = (x0, r.y);
    rd.hits = link_hits
        .iter()
        .filter(|(li, ..)| *li >= scroll && *li < scroll + r.height as usize)
        .map(|&(li, c0, c1, gid)| (x0 + c0 as u16, x0 + (c1 as u16).min(inner_w as u16), r.y + (li - scroll) as u16, gid))
        .collect();
    rd.saves = save_hits
        .iter()
        .filter(|(li, ..)| *li >= scroll && *li < scroll + r.height as usize)
        .map(|&(li, c0, c1, id, idx)| (x0 + c0 as u16, x0 + (c1 as u16).min(inner_w as u16), r.y + (li - scroll) as u16, id, idx))
        .collect();
    if rd.link_sel.map(|g| g >= links.len()).unwrap_or(false) {
        rd.link_sel = None;
    }
    rd.links = links.into_iter().zip(link_text).map(|(u, t)| (u, t)).collect();

    for (i, line) in lines.iter().enumerate().skip(scroll).take(r.height as usize) {
        let y = r.y + (i - scroll) as u16;
        buf.set_line(r.x + pad, y, line, inner_w as u16);
        let in_focus = card_ranges.iter().any(|(s, e, f)| *f && i >= *s && i < *e) && (many || focused);
        if in_focus {
            put(buf, r.x, y, "▎", 1, Style::default().fg(if focused { t.accent } else { t.border }));
        }
    }
    // the selection, and the visual-mode cursor
    if let Some(s) = rd.sel.as_ref() {
        let sel_bg = blend(t.accent, t.bg, 0.35);
        for i in scroll..(scroll + r.height as usize).min(rd.plain.len()) {
            let line = &rd.plain[i];
            let y = r.y + (i - scroll) as u16;
            if let Some((c0, c1)) = s.cols_on(i, line.chars().count()) {
                let (a, b) = crate::readsel::cells_of(line, c0, c1);
                let b = b.min(inner_w);
                if b > a {
                    buf.set_style(Rect { x: x0 + a as u16, y, width: (b - a) as u16, height: 1 }, Style::default().bg(sel_bg));
                }
            }
            if !s.mouse && i == s.cur.line {
                let (a, b) = crate::readsel::cells_of(line, s.cur.col, s.cur.col + 1);
                if a < inner_w {
                    buf.set_style(Rect { x: x0 + a as u16, y, width: (b.min(inner_w) - a).max(1) as u16, height: 1 }, Style::default().add_modifier(Modifier::REVERSED));
                }
            }
        }
    }
    // flash: matches stand out, labels sit just after them
    if let Some(f) = rd.flash.as_ref() {
        let n = f.pat.len();
        for (p, label) in &f.matches {
            if p.line < scroll || p.line >= scroll + r.height as usize {
                continue;
            }
            let line = &rd.plain[p.line];
            let y = r.y + (p.line - scroll) as u16;
            let (a, b) = crate::readsel::cells_of(line, p.col, p.col + n);
            if a < inner_w {
                buf.set_style(Rect { x: x0 + a as u16, y, width: (b.min(inner_w) - a).max(1) as u16, height: 1 }, Style::default().fg(t.fg).bg(blend(t.aqua, t.bg, 0.35)));
            }
            if let Some(l) = label {
                let b = b.min(inner_w.saturating_sub(1));
                buf.set_string(x0 + b as u16, y, l.to_string(), Style::default().fg(t.bg).bg(t.red).add_modifier(Modifier::BOLD));
            }
        }
    }
    // scroll indicator
    if lines.len() > r.height as usize {
        let pct = if max == 0 { 100 } else { scroll * 100 / max };
        let s = format!(" {pct}% ");
        put(buf, r.x + r.width - width(&s) as u16 - 1, r.y, &s, 6, t.dim());
    }
    let _ = pad_left;
    let _ = compose::fmt_addr;
}
