use super::{empty_state, fill, hline, put, vline};
use crate::{
    app::{App, Focus, SideKind},
    mail::{
        compose,
        db::{self, MsgRow},
        msg::{self, BodyLine, LineKind},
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
            SideKind::Scope(sc) => {
                let current = *sc == m.scope;
                let sel = i == m.side_sel && focused;
                let st = if sel { t.side().bg(sel_bg(&t)) } else { t.side() };
                fill(buf, Rect { x: r.x, y, width: r.width, height: 1 }, st);
                if sel {
                    put(buf, r.x, y, "▌", 1, st.fg(t.accent));
                }
                let fg = if current { t.accent } else { t.fg };
                put(buf, r.x + 2, y, it.icon, 2, st.fg(if current { t.accent } else { t.comment }));
                let cnt = if it.unread > 0 { it.unread.to_string() } else { String::new() };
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
        let mut badges = String::new();
        if row.attachments() > 0 && icons_on {
            badges.push_str(ic_att);
        }
        if row.thread_count > 1 {
            if !badges.is_empty() {
                badges.push(' ');
            }
            badges.push_str(&if icons_on { format!("{ic_thread}{}", row.thread_count) } else { format!("({})", row.thread_count) });
        }
        let bw = width(&badges);
        let subj = if row.subject.is_empty() { "(No Subject)" } else { &row.subject };
        put(buf, x0, y + 1, subj, avail.saturating_sub(bw + 1), if unread { base.fg(t.fg).add_modifier(Modifier::BOLD) } else { base.fg(t.fg) });
        if bw > 0 {
            put(buf, r.x + r.width - bw as u16 - 1, y + 1, &badges, bw, base.fg(t.comment));
        }
        // line 3: preview
        if y + 2 < r.y + r.height {
            put(buf, x0, y + 2, &row.summary, avail, base.fg(t.comment));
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

/// Split a line into spans, highlighting URLs.
fn linkify(text: &str, base: Style, link: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("http://").or_else(|| rest.find("https://")) {
        if i > 0 {
            out.push(Span::styled(rest[..i].to_string(), base));
        }
        let tail = &rest[i..];
        let end = tail.find(|c: char| c.is_whitespace() || c == '>' || c == '"' || c == ')' || c == ']').unwrap_or(tail.len());
        out.push(Span::styled(tail[..end].to_string(), link));
        rest = &tail[end..];
    }
    if !rest.is_empty() {
        out.push(Span::styled(rest.to_string(), base));
    }
    out
}

fn body_lines(t: &Theme, lines: &[BodyLine]) -> Vec<Line<'static>> {
    let link = Style::default().fg(t.aqua).add_modifier(Modifier::UNDERLINED);
    lines
        .iter()
        .map(|l| match l.kind {
            LineKind::Quote => {
                let depth = l.text.chars().take_while(|c| *c == '>' || *c == ' ').filter(|c| *c == '>').count().max(1);
                let txt = l.text.trim_start_matches(['>', ' ']).to_string();
                let cols = [t.blue, t.purple, t.aqua, t.yellow];
                let mut v = vec![Span::styled("▎".repeat(depth.min(4)) + " ", Style::default().fg(cols[(depth - 1) % 4]))];
                v.extend(linkify(&txt, Style::default().fg(t.comment).add_modifier(Modifier::ITALIC), link));
                Line::from(v)
            }
            LineKind::QuoteHeader => Line::from(Span::styled(l.text.clone(), Style::default().fg(t.comment))),
            LineKind::Signature => Line::from(linkify(&l.text, Style::default().fg(t.comment), link)),
            LineKind::Fold => Line::from(Span::styled(l.text.clone(), Style::default().fg(t.purple).add_modifier(Modifier::ITALIC))),
            LineKind::Link => Line::from(linkify(&l.text, Style::default().fg(t.comment), link)),
            LineKind::Text => Line::from(linkify(&l.text, Style::default().fg(t.fg), link)),
        })
        .collect()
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
    let unfolded = rd.unfolded.clone();
    let focus_idx = rd.focus;
    let many = rows.len() > 1;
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
                    let text = msg::body_text(&p, inner_w);
                    let b = msg::render_body(&text, inner_w, fold);
                    if m.render_cache.len() > 300 {
                        m.render_cache.clear();
                    }
                    m.render_cache.insert(key, b.clone());
                    b
                };
                lines.extend(body_lines(&t, &body));
                if !p.attachments.is_empty() {
                    lines.push(Line::from(""));
                    let mut chips: Vec<Span> = Vec::new();
                    let mut cw = 0;
                    for a in &p.attachments {
                        let s = format!(" {ic_att} {} · {} ", trunc(&a.name, 40), util::human_size(a.size as u64));
                        let sw = width(&s) + 1;
                        if cw + sw > inner_w && !chips.is_empty() {
                            lines.push(Line::from(std::mem::take(&mut chips)));
                            cw = 0;
                        }
                        chips.push(Span::styled(s, Style::default().fg(t.aqua).bg(t.bg_hl)));
                        chips.push(Span::raw(" "));
                        cw += sw;
                    }
                    if !chips.is_empty() {
                        lines.push(Line::from(chips));
                    }
                    lines.push(Line::from(Span::styled("A to open attachments", t.dim())));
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
    let max = lines.len().saturating_sub(r.height as usize / 2);
    rd.scroll = rd.scroll.min(max);
    let scroll = rd.scroll;

    for (i, line) in lines.iter().enumerate().skip(scroll).take(r.height as usize) {
        let y = r.y + (i - scroll) as u16;
        buf.set_line(r.x + pad, y, line, inner_w as u16);
        let in_focus = card_ranges.iter().any(|(s, e, f)| *f && i >= *s && i < *e) && (many || focused);
        if in_focus {
            put(buf, r.x, y, "▎", 1, Style::default().fg(if focused { t.accent } else { t.border }));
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
