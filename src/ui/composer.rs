//! The compose pane: a draft in the built-in vim-style editor, drawn like
//! the reader (title, then the message), with headers as form fields.

use super::{fill, hline, put};
use crate::{
    app::{App, EditorJob, Focus, Mode, Popup},
    editor::{Editor, Pos, Range2, VMode, char_width},
    theme::blend,
    util::{trunc, width},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Clear,
};

pub fn draw(f: &mut Frame, app: &mut App, r: Rect) {
    let t = app.theme.clone();
    app.rects.compose = r;
    let focused = app.focus == Focus::Compose;
    let takes_keys = focused && matches!(app.popup, Popup::None) && app.mode == Mode::Normal;
    let pencil = app.icons.get("drafts");
    let icons_on = app.icons.on;
    let Some(c) = app.composer.as_mut() else { return };
    let event = matches!(c.job, EditorJob::Event(_));
    let buf = f.buffer_mut();
    fill(buf, r, t.base());
    if r.height < 6 || r.width < 20 {
        return;
    }

    let pad = 2u16;
    let x0 = r.x + pad;
    let inner_w = r.width.saturating_sub(pad * 2 + 1);

    // title: what this is, and the subject as typed
    let title = c.title();
    let subject = c.header(if event { "Title" } else { "Subject" });
    let head = if icons_on { format!("{pencil} {title}") } else { title.to_string() };
    let hs = Style::default().fg(if focused { t.accent } else { t.fg }).add_modifier(Modifier::BOLD);
    let mut x = put(buf, x0, r.y + 1, &head, inner_w as usize, hs);
    if !subject.is_empty() {
        let rest = (x0 + inner_w).saturating_sub(x) as usize;
        x = put(buf, x, r.y + 1, " · ", rest, t.dim());
        let rest = (x0 + inner_w).saturating_sub(x) as usize;
        put(buf, x, r.y + 1, &subject, rest, Style::default().fg(t.fg).add_modifier(Modifier::BOLD));
    }
    if c.ed.modified() {
        put(buf, x0 + inner_w - 3, r.y + 1, "[+]", 3, Style::default().fg(t.yellow));
    }

    // hints for the current mode
    let in_header = c.ed.cur.y < c.ed.header_end();
    let hint = match c.ed.mode {
        _ if !focused => "<C-l> or click to keep writing".to_string(),
        _ if c.ed.flash.is_some() => {
            let pat: String = c.ed.flash.as_ref().map(|f| f.pat.iter().collect()).unwrap_or_default();
            if pat.is_empty() { "flash: type what to jump to · Esc cancel".to_string() } else { format!("flash “{pat}”: type a label to jump · more letters narrow it · Enter nearest · Esc cancel") }
        }
        VMode::Insert | VMode::Replace if in_header => "Tab complete · Enter next field · Esc normal mode".to_string(),
        VMode::Insert | VMode::Replace => "Esc normal mode · <C-n> complete word · <C-r>\" paste".to_string(),
        VMode::Visual | VMode::VisualLine => "d delete · y yank · c change · ~ u U case · Esc cancel".to_string(),
        VMode::Normal if event => ":wq save event · :w save · :q cancel · i insert".to_string(),
        VMode::Normal => ":wq send · :w save draft · :q close · :nvim external editor".to_string(),
    };
    put(buf, x0, r.y + 2, &hint, inner_w as usize, Style::default().fg(blend(t.comment, t.bg, 0.8)));

    // the text
    let tr = Rect { x: x0, y: r.y + 4, width: inner_w, height: r.height.saturating_sub(4) };
    let ed = &mut c.ed;
    ed.width = (inner_w as usize).saturating_sub(1).max(8);
    ed.height = tr.height as usize;
    ed.scroll_to_cursor();
    let rows = ed.layout();
    let he = ed.header_end();
    let sel = if matches!(ed.mode, VMode::Visual | VMode::VisualLine) { ed.selection() } else { None };
    let pat: Option<Vec<char>> = ed.search_pattern().map(|p| p.chars().collect());
    let sig = ed.lines.iter().enumerate().skip(he).find(|(_, l)| l.iter().collect::<String>() == "-- ").map(|(i, _)| i);
    let cur_row = Editor::row_of(&rows, ed.cur);
    let cursorline = Style::default().bg(blend(t.bg_hl, t.bg, 0.55));
    let sel_bg = blend(t.accent, t.bg, 0.35);
    let match_bg = blend(t.yellow, t.bg, 0.35);
    let key_style = Style::default().fg(t.comment);
    let dim_style = Style::default().fg(t.comment);
    let mut cursor_xy = None;
    // flash: the text dims, matches stand out, labels sit just after them
    let flash = ed.flash.as_ref().map(|f| (f.pat.len(), f.matches.clone()));
    let flash_match = Style::default().fg(t.fg).bg(blend(t.aqua, t.bg, 0.35));
    let flash_label = Style::default().fg(t.bg).bg(t.red).add_modifier(Modifier::BOLD);

    for (i, row) in rows.iter().enumerate().skip(ed.scroll).take(tr.height as usize) {
        let y = tr.y + (i - ed.scroll) as u16;
        let line = &ed.lines[row.y];
        let on_cursor_line = focused && row.y == ed.cur.y && sel.is_none();
        if on_cursor_line {
            buf.set_style(Rect { x: tr.x, y, width: tr.width, height: 1 }, cursorline);
        }
        if i == cur_row {
            let cx: usize = line[row.start..ed.cur.x.min(line.len()).max(row.start)].iter().map(|&c| char_width(c)).sum();
            cursor_xy = Some((tr.x + cx as u16, y));
        }
        // the blank line between headers and body: a rule, like a compose window
        if row.y == he && line.is_empty() {
            hline(buf, tr.x, y, tr.width, "─", Style::default().fg(blend(t.border, t.bg, 0.8)));
            continue;
        }
        let text: String = line.iter().collect();
        let header = row.y < he;
        let colon = if header { line.iter().position(|&c| c == ':') } else { None };
        let quoted = !header && (text.starts_with('>') || sig.map(|s| row.y >= s).unwrap_or(false) || text.trim_end().ends_with("wrote:"));
        let base = if quoted { dim_style } else { Style::default().fg(t.fg) };
        let matches = pat.as_ref().map(|p| find_all(line, p)).unwrap_or_default();

        let mut spans: Vec<Span> = Vec::new();
        let mut run = String::new();
        let mut run_style = base;
        for xi in row.start..row.end {
            let ch = line[xi];
            let mut st = if colon.map(|c| xi <= c).unwrap_or(false) { key_style } else { base };
            if on_cursor_line {
                st = st.bg(cursorline.bg.unwrap_or(t.bg));
            }
            if let Some((n, ms)) = &flash {
                st = st.fg(blend(t.comment, t.bg, 0.7));
                if ms.iter().any(|(p, _)| p.y == row.y && xi >= p.x && xi < p.x + n) {
                    st = flash_match;
                }
            }
            if matches.iter().any(|&(a, b)| xi >= a && xi < b) {
                st = st.bg(match_bg);
            }
            if sel.map(|s| s.contains(Pos { y: row.y, x: xi })).unwrap_or(false) {
                st = st.bg(sel_bg);
            }
            if st != run_style && !run.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut run), run_style));
            }
            run_style = st;
            match ch {
                '\t' => run.push_str("    "),
                c if c.is_control() => run.push('·'),
                c => run.push(c),
            }
        }
        // a selected line break shows as one selected cell
        if let Some(s) = sel {
            let eol_selected = match s {
                Range2::Lines(a, b) => row.y >= a && row.y <= b,
                Range2::Chars(..) => s.contains(Pos { y: row.y, x: line.len() }) && row.end == line.len(),
            };
            if eol_selected && row.end == line.len() {
                if !run.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut run), run_style));
                }
                run_style = Style::default().bg(sel_bg);
                run.push(' ');
            }
        }
        if !run.is_empty() {
            spans.push(Span::styled(run, run_style));
        }
        let used: usize = spans.iter().map(|s| width(&s.content)).sum();
        // placeholder for empty fields
        if header && row.end == line.len() && !event {
            let value = colon.map(|c| line[c + 1..].iter().collect::<String>()).unwrap_or_default();
            let key = colon.map(|c| line[..c].iter().collect::<String>().to_ascii_lowercase()).unwrap_or_default();
            let ph = match key.as_str() {
                "to" if value.trim().is_empty() => "name or address · Tab completes",
                "attach" if value.trim().is_empty() => "~/file.pdf, … · Tab completes paths",
                _ => "",
            };
            if !ph.is_empty() && used + 2 < tr.width as usize {
                let pad = if text.ends_with(' ') { "" } else { " " };
                spans.push(Span::styled(format!("{pad}{ph}"), Style::default().fg(blend(t.comment, t.bg, 0.6)).add_modifier(Modifier::ITALIC)));
            }
        }
        buf.set_line(tr.x, y, &Line::from(spans), tr.width);
        if let Some((n, ms)) = &flash {
            for (p, label) in ms.iter().filter(|(p, _)| p.y == row.y && p.x >= row.start && p.x < row.end) {
                let Some(l) = label else { continue };
                let at = (p.x + n).min(line.len());
                let cx: usize = line[row.start..at.max(row.start)].iter().map(|&c| char_width(c)).sum();
                let cx = cx.min(tr.width.saturating_sub(1) as usize);
                buf.set_string(tr.x + cx as u16, y, l.to_string(), flash_label);
            }
        }
    }

    // a scroll position like the reader's
    if rows.len() > tr.height as usize {
        let max = rows.len().saturating_sub(tr.height as usize).max(1);
        let pct = (ed.scroll * 100 / max).min(100);
        let s = format!(" {pct}% ");
        let px = r.x + r.width - width(&s) as u16 - 1;
        put(buf, px, r.y + 1, &s, 6, t.dim());
        // keep the modified marker visible, just left of the percentage
        if ed.modified() {
            put(buf, px.saturating_sub(4), r.y + 1, " [+]", 4, Style::default().fg(t.yellow));
        }
    }

    // completion menu under the field being completed
    if let (Some(comp), true, Some((_, cy))) = (ed.comp.as_ref(), takes_keys, cursor_xy) {
        let srow = Editor::row_of(&rows, comp.start);
        let sx: usize = rows
            .get(srow)
            .map(|rw| ed.lines[rw.y][rw.start..comp.start.x.max(rw.start)].iter().map(|&c| char_width(c)).sum())
            .unwrap_or(0);
        let n = comp.items.len().min(8);
        let w = comp.items.iter().map(|s| width(s)).max().unwrap_or(10).clamp(16, 64) as u16 + 3;
        let w = w.min(tr.width);
        let below = cy + 1 + n as u16 <= tr.y + tr.height;
        let my = if below { cy + 1 } else { cy.saturating_sub(n as u16) };
        let mx = (tr.x + sx as u16).min(tr.x + tr.width - w);
        let mr = Rect { x: mx.saturating_sub(1), y: my, width: w, height: n as u16 };
        f.render_widget(Clear, mr);
        let buf = f.buffer_mut();
        fill(buf, mr, t.float());
        let off = comp.sel.map(|s| s.saturating_sub(n - 1)).unwrap_or(0);
        for (k, item) in comp.items.iter().enumerate().skip(off).take(n) {
            let yy = my + (k - off) as u16;
            let selected = comp.sel == Some(k);
            let st = if selected { Style::default().bg(t.bg_hl).fg(t.fg).add_modifier(Modifier::BOLD) } else { t.float() };
            fill(buf, Rect { x: mr.x, y: yy, width: mr.width, height: 1 }, st);
            if selected {
                put(buf, mr.x, yy, "▌", 1, st.fg(t.accent));
            }
            put(buf, mr.x + 1, yy, &trunc(item, (w - 2) as usize), (w - 2) as usize, st);
        }
        if comp.items.len() > n {
            let s = format!(" {}/{} ", comp.sel.map(|s| s + 1).unwrap_or(0), comp.items.len());
            put(buf, mr.x + mr.width - width(&s) as u16, my + n as u16 - 1, &s, width(&s), t.dim());
        }
    }

    // cursor: the terminal's own (bar in insert mode), or a dim block when
    // the pane isn't focused
    if let Some((cx, cy)) = cursor_xy {
        let cx = cx.min(tr.x + tr.width - 1);
        if takes_keys && ed.prompt.is_none() {
            f.set_cursor_position(Position { x: cx, y: cy });
        } else if let Some(cell) = f.buffer_mut().cell_mut((cx, cy)) {
            cell.set_bg(t.border);
        }
    }
    app.rects.compose_text = tr;
}

/// Character ranges of `pat` in `line` (smart case, like the editor's search).
fn find_all(line: &[char], pat: &[char]) -> Vec<(usize, usize)> {
    if pat.is_empty() || line.len() < pat.len() {
        return vec![];
    }
    let ic = !pat.iter().any(|c| c.is_uppercase());
    let eq = |a: char, b: char| if ic { a.to_lowercase().eq(b.to_lowercase()) } else { a == b };
    (0..=line.len() - pat.len())
        .filter(|&i| line[i..i + pat.len()].iter().zip(pat).all(|(&a, &b)| eq(a, b)))
        .map(|i| (i, i + pat.len()))
        .collect()
}
