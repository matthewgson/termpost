use super::{empty_state, event_detail_lines, fill, hline, put, vline};
use crate::{
    app::{App, CalView, Focus},
    cal::Event,
    theme::{blend, parse_hex},
    util::{self, width},
};
use chrono::{Datelike, Duration as CDuration, Local, NaiveDate, Timelike, Weekday};
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

pub fn draw(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme.clone();
    app.rects.cal = area;
    if let Some(e) = app.cal.error.clone() {
        let buf = f.buffer_mut();
        empty_state(buf, &t, area, "", "Calendar unavailable");
        let r = Rect { x: area.x + 2, y: area.y + area.height / 2 + 2, width: area.width.saturating_sub(4), height: 3 };
        f.render_widget(Paragraph::new(e).style(Style::default().fg(t.red)).wrap(ratatui::widgets::Wrap { trim: true }).centered(), r);
        return;
    }
    if app.cal.calendars.is_empty() && app.cal.granted != Some(true) {
        empty_state(f.buffer_mut(), &t, area, "", "Loading calendars…");
        return;
    }
    let buf = f.buffer_mut();
    toolbar(buf, app, Rect { height: 1, ..area });
    let body = Rect { y: area.y + 2, height: area.height.saturating_sub(2), ..area };
    let side = app.cal.show_sidebar && area.width >= 112 && app.cal.view != CalView::Day;
    let main = if side {
        let sr = Rect { width: 24, ..body };
        sidebar(buf, app, sr);
        vline(buf, sr.x + sr.width, body.y, body.height, Style::default().fg(t.border));
        Rect { x: body.x + 25, width: body.width - 25, ..body }
    } else {
        body
    };
    match app.cal.view {
        CalView::Day => day_view(f, app, main),
        CalView::Week => {
            let days = week_days(app);
            grid(f.buffer_mut(), app, main, &days);
        }
        CalView::Month => month_view(f.buffer_mut(), app, main),
        CalView::Year => year_view(f.buffer_mut(), app, main),
        CalView::Agenda => agenda_view(f.buffer_mut(), app, main),
    }
}

fn week_days(app: &App) -> Vec<NaiveDate> {
    let s = util::week_start(app.cal.cursor, app.cfg.week_starts_monday());
    (0..7).map(|i| s + CDuration::days(i)).collect()
}

fn cal_color(app: &App, e: &Event) -> Color {
    app.cal_by_id(&e.cal).map(|c| parse_hex(&c.color)).unwrap_or(app.theme.accent)
}

fn declined(e: &Event) -> bool {
    e.my_status() == Some("declined")
}

// ---------------------------------------------------------------------------

fn toolbar(buf: &mut Buffer, app: &App, r: Rect) {
    let t = &app.theme;
    let c = app.cal.cursor;
    let (big, small) = match app.cal.view {
        CalView::Day => (c.format("%B %-d").to_string(), c.format(", %Y  %A").to_string()),
        CalView::Week => {
            let d = week_days(app);
            if d[0].month() == d[6].month() {
                (d[0].format("%B").to_string(), d[0].format(" %Y").to_string())
            } else if d[0].year() == d[6].year() {
                (format!("{} – {}", d[0].format("%b"), d[6].format("%b")), d[6].format(" %Y").to_string())
            } else {
                (format!("{} – {}", d[0].format("%b %Y"), d[6].format("%b")), d[6].format(" %Y").to_string())
            }
        }
        CalView::Month => (c.format("%B").to_string(), c.format(" %Y").to_string()),
        CalView::Year => (c.format("%Y").to_string(), String::new()),
        CalView::Agenda => ("Upcoming".into(), c.format("  from %a, %b %-d").to_string()),
    };
    let x = put(buf, r.x + 1, r.y, &big, r.width as usize, Style::default().fg(t.fg).add_modifier(Modifier::BOLD));
    put(buf, x, r.y, &small, r.width.saturating_sub(x - r.x) as usize, Style::default().fg(t.fg_dim));

    // segmented control + today
    let views = [CalView::Day, CalView::Week, CalView::Month, CalView::Year, CalView::Agenda];
    let mut seg: Vec<(String, bool)> = views.iter().map(|v| (format!(" {} ", v.label()), *v == app.cal.view)).collect();
    let today_btn = " ‹ Today › ";
    let full: usize = seg.iter().map(|s| width(&s.0)).sum::<usize>() + width(today_btn) + 3;
    let used = width(&big) + width(&small) + 3;
    if (r.width as usize) < full + used {
        seg.retain(|s| s.1);
    }
    let total: usize = seg.iter().map(|s| width(&s.0)).sum::<usize>() + width(today_btn) + 2;
    if (r.width as usize) < total + used {
        return;
    }
    let mut xx = r.x + r.width - total as u16 - 1;
    for (s, on) in seg {
        let st = if on { Style::default().bg(t.bg_hl).fg(t.fg).add_modifier(Modifier::BOLD) } else { Style::default().fg(t.comment) };
        xx = put(buf, xx, r.y, &s, width(&s), st);
    }
    xx += 2;
    let today = Local::now().date_naive();
    let st = if c == today { Style::default().fg(t.comment) } else { Style::default().fg(t.red) };
    put(buf, xx, r.y, today_btn, width(today_btn), st);
}

/// Mini month (Apple's sidebar calendar). Returns rows used.
fn mini_month(buf: &mut Buffer, app: &App, x: u16, y: u16, month: NaiveDate, max_h: u16, title: bool) -> u16 {
    let t = &app.theme;
    let today = Local::now().date_naive();
    let monday = app.cfg.week_starts_monday();
    let first = util::first_of_month(month);
    let mut row = 0u16;
    if title {
        let cur = month.year() == today.year() && month.month() == today.month();
        put(buf, x + 1, y, &first.format("%B %Y").to_string(), 21, Style::default().fg(if cur { t.red } else { t.fg }).add_modifier(Modifier::BOLD));
        row += 1;
    }
    let wd = if monday { ["M", "T", "W", "T", "F", "S", "S"] } else { ["S", "M", "T", "W", "T", "F", "S"] };
    for (i, d) in wd.iter().enumerate() {
        put(buf, x + i as u16 * 3 + 1, y + row, &format!("{d:>2}"), 2, t.dim());
    }
    row += 1;
    let start = util::week_start(first, monday);
    let has_events = |d: NaiveDate| !app.events_on(d).is_empty();
    for w in 0..6 {
        if row >= max_h {
            break;
        }
        let ws = start + CDuration::days(w * 7);
        if ws.month() != first.month() && w > 0 && ws > first {
            break;
        }
        for i in 0..7 {
            let d = ws + CDuration::days(i);
            let in_month = d.month() == first.month();
            let xx = x + i as u16 * 3;
            let label = format!("{:>2}", d.day());
            let mut st = if in_month { Style::default().fg(t.fg) } else { Style::default().fg(blend(t.comment, t.bg, 0.6)) };
            if in_month && has_events(d) {
                st = st.add_modifier(Modifier::BOLD);
            } else if in_month {
                st = st.fg(t.fg_dim);
            }
            if d == app.cal.cursor && in_month {
                st = st.bg(t.bg_hl).add_modifier(Modifier::BOLD);
                put(buf, xx, y + row, " ", 1, st);
                put(buf, xx + 3, y + row, " ", 1, st);
            }
            if d == today && in_month {
                st = Style::default().bg(t.red).fg(t.text_on(t.red)).add_modifier(Modifier::BOLD);
            }
            put(buf, xx + 1, y + row, &label, 2, st);
        }
        row += 1;
    }
    row
}

fn sidebar(buf: &mut Buffer, app: &App, r: Rect) {
    let t = &app.theme;
    fill(buf, r, t.side());
    let used = mini_month(buf, app, r.x + 1, r.y, app.cal.cursor, r.height, true);
    let mut y = r.y + used + 1;
    let mut last_src = String::new();
    for c in &app.cal.calendars {
        if y >= r.y + r.height {
            break;
        }
        if c.source != last_src {
            if !last_src.is_empty() {
                y += 1;
            }
            if y >= r.y + r.height {
                break;
            }
            put(buf, r.x + 1, y, &c.source, r.width as usize - 2, Style::default().fg(t.comment).add_modifier(Modifier::BOLD));
            y += 1;
            last_src = c.source.clone();
        }
        if y >= r.y + r.height {
            break;
        }
        let hidden = app.cal.hidden.contains(&c.id);
        let col = parse_hex(&c.color);
        put(buf, r.x + 2, y, if hidden { "○" } else { "●" }, 1, Style::default().fg(col));
        put(buf, r.x + 4, y, &c.title, r.width as usize - 5, Style::default().fg(if hidden { t.comment } else { t.fg }));
        y += 1;
    }
}

// ---------------------------------------------------------------------------
// Day / Week time grid

struct Placed<'a> {
    e: &'a Event,
    s: u32,
    e_min: u32,
    col: usize,
    ncol: usize,
}

/// Greedy column layout for overlapping events (like Apple Calendar).
fn layout_day<'a>(evs: &[&'a Event], day_start: i64) -> Vec<Placed<'a>> {
    let mut items: Vec<Placed> = evs
        .iter()
        .filter(|e| !e.all_day)
        .map(|e| {
            let s = ((e.start_ts() - day_start).max(0) / 60) as u32;
            let en = (((e.end_ts() - day_start).min(86400)) / 60).max(s as i64 + 15) as u32;
            Placed { e, s, e_min: en.min(1440), col: 0, ncol: 1 }
        })
        .collect();
    items.sort_by(|a, b| a.s.cmp(&b.s).then(b.e_min.cmp(&a.e_min)));
    let mut i = 0;
    while i < items.len() {
        // cluster of transitively-overlapping events
        let mut j = i + 1;
        let mut end = items[i].e_min;
        while j < items.len() && items[j].s < end {
            end = end.max(items[j].e_min);
            j += 1;
        }
        let mut cols: Vec<u32> = Vec::new();
        for k in i..j {
            let c = cols.iter().position(|&e| e <= items[k].s).unwrap_or_else(|| {
                cols.push(0);
                cols.len() - 1
            });
            cols[c] = items[k].e_min;
            items[k].col = c;
        }
        for it in items.iter_mut().take(j).skip(i) {
            it.ncol = cols.len();
        }
        i = j;
    }
    items
}

fn hour_label(h: u32) -> String {
    match h {
        0 => "12 AM".into(),
        12 => "Noon".into(),
        h if h < 12 => format!("{h} AM"),
        h => format!("{} PM", h - 12),
    }
}

fn grid(buf: &mut Buffer, app: &mut App, r: Rect, days: &[NaiveDate]) {
    let t = app.theme.clone();
    let focused = app.focus == Focus::Cal;
    let today = Local::now().date_naive();
    let gutter = 8u16;
    let n = days.len() as u16;
    if r.width <= gutter + n || r.height < 6 {
        return;
    }
    let col_w = (r.width - gutter) / n;
    let col_x = |i: usize| r.x + gutter + i as u16 * col_w;
    let weekend_bg = if t.transparent { None } else { Some(blend(t.bg_dark, t.bg, 0.6)) };
    let line_col = blend(t.border, t.bg, 0.45);

    // header
    for (i, d) in days.iter().enumerate() {
        let x = col_x(i);
        let is_today = *d == today;
        let sel = *d == app.cal.cursor;
        let st = if sel && n > 1 { Style::default().bg(t.bg_hl) } else { Style::default() };
        fill(buf, Rect { x, y: r.y, width: col_w, height: 1 }, st);
        // "Thu 17", or "T 17" or just "17" when the column is narrow, so a
        // date is never cut short or spills into the next day's column.
        let num = if is_today { format!(" {} ", d.day()) } else { d.day().to_string() };
        let avail = col_w.saturating_sub(1) as usize;
        let wd = d.format("%a").to_string();
        let wd = if wd.len() + 1 + num.len() <= avail {
            wd
        } else if 2 + num.len() <= avail {
            wd[..1].to_string()
        } else {
            String::new()
        };
        let xx = if wd.is_empty() { x } else { put(buf, x + 1, r.y, &wd, 4, st.fg(if is_today { t.red } else { t.comment })) };
        let nst = if is_today { Style::default().bg(t.red).fg(t.text_on(t.red)) } else { st.fg(t.fg) };
        put(buf, xx + 1, r.y, &num, avail.saturating_sub((xx - x) as usize), nst.add_modifier(Modifier::BOLD));
    }

    // all-day lane
    let all_day: Vec<Vec<&Event>> = days.iter().map(|d| app.events_on(*d).into_iter().filter(|e| e.all_day).collect()).collect();
    let max_ad = all_day.iter().map(|v| v.len()).max().unwrap_or(0).min(3) as u16;
    let mut y = r.y + 1;
    if max_ad > 0 {
        put(buf, r.x, y, "all-day", gutter as usize - 1, t.dim());
        for (i, evs) in all_day.iter().enumerate() {
            for (k, e) in evs.iter().enumerate().take(max_ad as usize) {
                let more = evs.len() > max_ad as usize && k == max_ad as usize - 1;
                let x = col_x(i) + 1;
                let w = col_w.saturating_sub(1);
                let col = cal_color(app, e);
                let sel = app.cal.sel_event.as_ref().map(|s| s.0 == e.id && s.1 == e.occurrence as i64).unwrap_or(false) && days[i] == app.cal.cursor;
                let bg = t.tint(col, if sel { 0.65 } else { 0.3 });
                let fg = if sel { t.text_on(bg) } else { t.fg };
                let label = if more { format!("+{} more", evs.len() - k) } else { e.title.clone() };
                fill(buf, Rect { x, y: y + k as u16, width: w, height: 1 }, Style::default().bg(bg));
                put(buf, x, y + k as u16, "▌", 1, Style::default().fg(col).bg(bg));
                put(buf, x + 1, y + k as u16, &label, w.saturating_sub(1) as usize, Style::default().fg(fg).bg(bg));
            }
        }
        y += max_ad;
    }
    hline(buf, r.x, y, r.width, "─", Style::default().fg(t.border));
    y += 1;
    let gh = (r.y + r.height).saturating_sub(y);
    if gh < 2 {
        return;
    }
    // aim for ~12 visible hours, like Apple Calendar
    let rph: u32 = (gh as u32 / 12).clamp(1, 4);
    app.cal.rows_per_hour = rph;
    app.cal.grid_rows = gh as usize;
    let visible_min = gh as u32 * 60 / rph;
    let max_scroll = (24 * 60u32).saturating_sub(visible_min);
    if app.cal.scroll_min > max_scroll {
        app.cal.scroll_min = max_scroll;
    }
    let scroll = app.cal.scroll_min;
    let row_of = |min: u32| -> i64 { ((min as i64 - scroll as i64) * rph as i64) / 60 };

    // background: weekends, hour lines, gutter labels
    for (i, d) in days.iter().enumerate() {
        if matches!(d.weekday(), Weekday::Sat | Weekday::Sun) && n > 1 {
            if let Some(bg) = weekend_bg {
                fill(buf, Rect { x: col_x(i), y, width: col_w, height: gh }, Style::default().bg(bg));
            }
        }
    }
    for row in 0..gh {
        let m = scroll + row as u32 * 60 / rph;
        if m % 60 == 0 {
            put(buf, r.x, y + row, &format!("{:>7}", hour_label(m / 60)), 7, t.dim());
            if rph >= 2 {
                for (i, _) in days.iter().enumerate() {
                    hline(buf, col_x(i) + 1, y + row, col_w.saturating_sub(1), "─", Style::default().fg(line_col));
                }
            }
        }
    }
    for i in 0..days.len() {
        vline(buf, col_x(i), y, gh, Style::default().fg(line_col));
    }

    // cursor slot
    if let Some(ci) = days.iter().position(|d| *d == app.cal.cursor) {
        let rr = row_of(app.cal.slot);
        let step_rows = ((60 / rph).max(15) * rph / 60).max(1) as i64;
        if focused && rr >= 0 && rr < gh as i64 {
            let h = step_rows.min(gh as i64 - rr) as u16;
            fill(buf, Rect { x: col_x(ci) + 1, y: y + rr as u16, width: col_w.saturating_sub(1), height: h }, Style::default().bg(t.bg_hl));
            let label = util::short_time(util::day_start_ts(app.cal.cursor) + app.cal.slot as i64 * 60);
            put(buf, col_x(ci) + 2, y + rr as u16, &label, col_w.saturating_sub(2) as usize, Style::default().fg(t.comment).bg(t.bg_hl));
        }
    }

    // events
    let sel = app.cal.sel_event.clone();
    for (i, d) in days.iter().enumerate() {
        let evs = app.events_on(*d);
        let placed = layout_day(&evs, util::day_start_ts(*d));
        let inner_w = col_w.saturating_sub(1);
        for p in placed {
            let r0 = row_of(p.s);
            let r1 = row_of(p.e_min).max(r0 + 1);
            if r1 <= 0 || r0 >= gh as i64 {
                continue;
            }
            let top = r0.max(0) as u16;
            let bot = (r1.min(gh as i64)) as u16;
            let sub_w = (inner_w / p.ncol as u16).max(1);
            let x = col_x(i) + 1 + sub_w * p.col as u16;
            let w = if p.col + 1 == p.ncol { inner_w - sub_w * p.col as u16 } else { sub_w.saturating_sub(0) };
            let col = cal_color(app, p.e);
            let is_sel = sel.as_ref().map(|s| s.0 == p.e.id && s.1 == p.e.occurrence as i64).unwrap_or(false) && *d == app.cal.cursor;
            let bg = t.tint(col, if is_sel { 0.7 } else { 0.32 });
            let fg = t.text_on(bg);
            let dec = declined(p.e);
            let rect = Rect { x, y: y + top, width: w, height: bot - top };
            fill(buf, rect, Style::default().bg(bg));
            for yy in rect.y..rect.y + rect.height {
                put(buf, x, yy, "▌", 1, Style::default().fg(col).bg(bg));
            }
            let mut ts = Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD);
            if dec {
                ts = ts.add_modifier(Modifier::CROSSED_OUT).fg(t.comment);
            }
            let tw = w.saturating_sub(2) as usize;
            let time = format!("{} – {}", util::short_time(p.e.start_ts()), util::short_time(p.e.end_ts()));
            if rect.height == 1 {
                let mut xe = put(buf, x + 1, rect.y, &p.e.title, tw, ts);
                if p.e.meeting.is_some() && ((xe - x - 1) as usize) + 3 < tw {
                    xe = put(buf, xe + 1, rect.y, app.icons.get("video"), 1, Style::default().fg(fg).bg(bg));
                }
                let used = (xe - x - 1) as usize;
                if used + 4 < tw {
                    put(buf, xe + 1, rect.y, &util::short_time(p.e.start_ts()), tw - used - 1, Style::default().fg(blend(fg, bg, 0.7)).bg(bg));
                }
            } else {
                let mut yy = rect.y;
                for chunk in util::wrap(&p.e.title, tw).into_iter().take((rect.height as usize).saturating_sub(1).max(1)) {
                    put(buf, x + 1, yy, &chunk, tw, ts);
                    yy += 1;
                }
                if yy < rect.y + rect.height {
                    put(buf, x + 1, yy, &time, tw, Style::default().fg(blend(fg, bg, 0.75)).bg(bg));
                    yy += 1;
                }
                let place = p.e.place();
                if yy < rect.y + rect.height && !place.is_empty() {
                    let place = if p.e.meeting.is_some() { format!("{} {place}", app.icons.get("video")) } else { place };
                    put(buf, x + 1, yy, &place, tw, Style::default().fg(blend(fg, bg, 0.75)).bg(bg));
                }
            }
        }
    }

    // now line
    if let Some(ti) = days.iter().position(|d| *d == today) {
        let now = Local::now();
        let nm = now.hour() * 60 + now.minute();
        let rr = row_of(nm);
        if rr >= 0 && rr < gh as i64 {
            let yy = y + rr as u16;
            let label = format!("{:>7}", now.format("%-I:%M"));
            put(buf, r.x, yy, &label, 7, Style::default().fg(t.red).add_modifier(Modifier::BOLD));
            let x0 = col_x(ti);
            put(buf, x0, yy, "●", 1, Style::default().fg(t.red));
            for xx in x0 + 1..x0 + col_w {
                if let Some(c) = buf.cell_mut((xx, yy)) {
                    if c.symbol() == " " || c.symbol() == "─" {
                        c.set_symbol("━").set_fg(t.red);
                    }
                }
            }
        }
    }
}

fn day_view(f: &mut Frame, app: &mut App, r: Rect) {
    let t = app.theme.clone();
    let panel = r.width >= 84;
    let gw = if panel { (r.width as f32 * 0.6) as u16 } else { r.width };
    let days = [app.cal.cursor];
    grid(f.buffer_mut(), app, Rect { width: gw, ..r }, &days);
    if !panel {
        return;
    }
    let px = r.x + gw + 1;
    let pw = r.width - gw - 1;
    vline(f.buffer_mut(), r.x + gw, r.y, r.height, Style::default().fg(t.border));
    let used = mini_month(f.buffer_mut(), app, px + 1, r.y, app.cal.cursor, r.height, true);
    let y = r.y + used + 1;
    hline(f.buffer_mut(), px, y, pw, "─", Style::default().fg(t.border));
    let detail = Rect { x: px + 2, y: y + 1, width: pw.saturating_sub(3), height: (r.y + r.height).saturating_sub(y + 1) };
    let lines: Vec<Line> = if let Some(e) = app.selected_event().cloned() {
        event_detail_lines(app, &e, detail.width as usize)
    } else {
        let evs = app.events_on(app.cal.cursor);
        if evs.is_empty() {
            vec![Line::from(Span::styled("No events", t.dim()))]
        } else {
            let mut v = vec![Line::from(Span::styled(format!("{} events", evs.len()), Style::default().fg(t.comment).add_modifier(Modifier::BOLD))), Line::from("")];
            for e in evs {
                let col = cal_color(app, e);
                let when = if e.all_day { "all-day".to_string() } else { util::short_time(e.start_ts()) };
                v.push(Line::from(vec![
                    Span::styled("● ", Style::default().fg(col)),
                    Span::styled(format!("{when:>8}  "), t.dim()),
                    Span::styled(e.title.clone(), Style::default().fg(t.fg)),
                ]));
            }
            v
        }
    };
    f.render_widget(Paragraph::new(lines), detail);
}

// ---------------------------------------------------------------------------

fn month_view(buf: &mut Buffer, app: &mut App, r: Rect) {
    let t = app.theme.clone();
    let focused = app.focus == Focus::Cal;
    let today = Local::now().date_naive();
    let monday = app.cfg.week_starts_monday();
    let first = util::first_of_month(app.cal.cursor);
    let start = util::week_start(first, monday);
    let last = first + CDuration::days(util::days_in_month(first) as i64 - 1);
    let weeks = ((last - start).num_days() / 7 + 1) as u16;
    if r.height < weeks * 2 + 1 || r.width < 21 {
        return;
    }
    let cw = r.width / 7;
    let ch = (r.height - 1) / weeks;
    let line = Style::default().fg(blend(t.border, t.bg, 0.8));
    // weekday header (right-aligned like Apple)
    for i in 0..7u16 {
        let d = start + CDuration::days(i as i64);
        let s = d.format("%a").to_string();
        put(buf, r.x + i * cw + cw.saturating_sub(width(&s) as u16 + 1), r.y, &s, 4, t.dim());
    }
    let sel = app.cal.sel_event.clone();
    for w in 0..weeks {
        for i in 0..7u16 {
            let d = start + CDuration::days((w * 7 + i) as i64);
            let x = r.x + i * cw;
            let y = r.y + 1 + w * ch;
            let wcell = if i == 6 { r.width - 6 * cw } else { cw };
            let in_month = d.month() == first.month();
            let is_sel = d == app.cal.cursor;
            let mut bg = None;
            if matches!(d.weekday(), Weekday::Sat | Weekday::Sun) && !t.transparent {
                bg = Some(blend(t.bg_dark, t.bg, 0.6));
            }
            if is_sel {
                bg = Some(if focused { t.bg_hl } else { blend(t.bg_hl, t.bg, 0.5) });
            }
            if let Some(b) = bg {
                fill(buf, Rect { x, y, width: wcell, height: ch }, Style::default().bg(b));
            }
            let cell = Style::default().bg(bg.unwrap_or(t.bg));
            hline(buf, x, y, wcell, "─", line.bg(bg.unwrap_or(t.bg)));
            if i > 0 {
                vline(buf, x, y, ch, line.bg(bg.unwrap_or(t.bg)));
            }
            // day number, top-right
            let num = if d.day() == 1 { d.format("%b %-d").to_string() } else { d.day().to_string() };
            let nw = width(&num) as u16;
            if d == today {
                put(buf, x + wcell - nw - 3, y + 1, &format!(" {num} "), nw as usize + 2, Style::default().bg(t.red).fg(t.text_on(t.red)).add_modifier(Modifier::BOLD));
            } else {
                let st = if in_month { cell.fg(t.fg) } else { cell.fg(t.comment) };
                put(buf, x + wcell - nw - 2, y + 1, &num, nw as usize, if is_sel { st.add_modifier(Modifier::BOLD) } else { st });
            }
            // events
            let evs = app.events_on(d);
            let lines_avail = ch.saturating_sub(2) as usize;
            let inner = wcell.saturating_sub(2) as usize;
            let mut yy = y + 2;
            for (k, e) in evs.iter().enumerate() {
                if k >= lines_avail {
                    break;
                }
                if k + 1 == lines_avail && evs.len() > lines_avail {
                    put(buf, x + 1, yy, &format!("{} more", evs.len() - k), inner, cell.fg(t.comment));
                    break;
                }
                let col = cal_color(app, e);
                let col = if in_month { col } else { blend(col, t.bg, 0.5) };
                let picked = is_sel && sel.as_ref().map(|s| s.0 == e.id && s.1 == e.occurrence as i64).unwrap_or(false);
                if e.all_day {
                    let b = t.tint(col, if picked { 0.7 } else { 0.35 });
                    fill(buf, Rect { x: x + 1, y: yy, width: inner as u16, height: 1 }, Style::default().bg(b));
                    put(buf, x + 1, yy, &e.title, inner, Style::default().bg(b).fg(t.text_on(b)));
                } else {
                    let st = if picked { Style::default().bg(t.tint(col, 0.6)).fg(t.fg).add_modifier(Modifier::BOLD) } else { cell };
                    if picked {
                        fill(buf, Rect { x: x + 1, y: yy, width: inner as u16, height: 1 }, st);
                    }
                    put(buf, x + 1, yy, "●", 1, st.fg(col));
                    let tm = util::compact_time(e.start_ts());
                    let xe = put(buf, x + 3, yy, &tm, inner.saturating_sub(2), st.fg(t.comment));
                    let mut ts = st.fg(if in_month { t.fg } else { t.comment });
                    if declined(e) {
                        ts = ts.add_modifier(Modifier::CROSSED_OUT);
                    }
                    put(buf, xe + 1, yy, &e.title, (x + 1 + inner as u16).saturating_sub(xe + 1) as usize, ts);
                }
                yy += 1;
            }
        }
    }
}

fn year_view(buf: &mut Buffer, app: &mut App, r: Rect) {
    let cols = ((r.width + 2) / 24).clamp(1, 4) as i32;
    let rows = (12 + cols - 1) / cols;
    let mh = 9u16;
    let year = app.cal.cursor.year();
    // scroll so the cursor month is visible
    let cur_row = (app.cal.cursor.month0() as i32) / cols;
    let vis_rows = (r.height / mh).max(1) as i32;
    let first_row = (cur_row - vis_rows + 1).max(0).min((rows - vis_rows).max(0));
    let total_w = cols as u16 * 24;
    let x0 = r.x + r.width.saturating_sub(total_w) / 2;
    for m in 0..12 {
        let row = m / cols - first_row;
        if row < 0 || row >= vis_rows {
            continue;
        }
        let col = m % cols;
        let d = NaiveDate::from_ymd_opt(year, m as u32 + 1, 1).unwrap();
        mini_month(buf, app, x0 + col as u16 * 24, r.y + row as u16 * mh, d, mh - 1, true);
    }
}

fn agenda_view(buf: &mut Buffer, app: &mut App, r: Rect) {
    let t = app.theme.clone();
    let focused = app.focus == Focus::Cal;
    let list = app.agenda();
    if list.is_empty() {
        empty_state(buf, &t, r, "", "Nothing scheduled in the next 45 days");
        return;
    }
    let today = Local::now().date_naive();
    // build rows: (Some(day) header) or (event index)
    let mut rows: Vec<(Option<NaiveDate>, Option<usize>)> = Vec::new();
    let mut last = None;
    for (i, (d, _)) in list.iter().enumerate() {
        if last != Some(*d) {
            if last.is_some() {
                rows.push((None, None));
            }
            rows.push((Some(*d), None));
            last = Some(*d);
        }
        rows.push((None, Some(i)));
    }
    let sel = app.cal.agenda_sel.min(list.len() - 1);
    let sel_row = rows.iter().position(|x| x.1 == Some(sel)).unwrap_or(0);
    let h = r.height as usize;
    let off = if sel_row + 3 > h { sel_row + 3 - h } else { 0 };
    for (k, (hdr, ev)) in rows.iter().enumerate().skip(off).take(h) {
        let y = r.y + (k - off) as u16;
        if let Some(d) = hdr {
            let rel = match (*d - today).num_days() {
                0 => "Today".to_string(),
                1 => "Tomorrow".to_string(),
                -1 => "Yesterday".to_string(),
                _ => d.format("%A").to_string(),
            };
            let x = put(buf, r.x + 1, y, &rel, 20, Style::default().fg(if *d == today { t.red } else { t.fg }).add_modifier(Modifier::BOLD));
            put(buf, x + 2, y, &d.format("%B %-d, %Y").to_string(), 30, t.dim());
        } else if let Some(i) = ev {
            let e = &list[*i].1;
            let is_sel = *i == sel;
            let st = if is_sel && focused { Style::default().bg(t.bg_hl) } else { Style::default() };
            fill(buf, Rect { x: r.x, y, width: r.width, height: 1 }, st);
            if is_sel {
                put(buf, r.x, y, "▌", 1, st.fg(t.accent));
            }
            let col = cal_color(app, e);
            put(buf, r.x + 3, y, "●", 1, st.fg(col));
            let when = if e.all_day { "all-day".to_string() } else { format!("{} – {}", util::short_time(e.start_ts()), util::short_time(e.end_ts())) };
            put(buf, r.x + 5, y, &format!("{when:<20}"), 20, st.fg(t.comment));
            let mut ts = st.fg(t.fg);
            if declined(e) {
                ts = ts.add_modifier(Modifier::CROSSED_OUT).fg(t.comment);
            }
            let xe = put(buf, r.x + 26, y, &e.title, r.width.saturating_sub(28) as usize, ts);
            let place = e.place();
            if !place.is_empty() && xe + 6 < r.x + r.width {
                let (icon, c) = if e.meeting.is_some() { ("video", t.aqua) } else { ("loc", t.comment) };
                put(buf, xe + 2, y, &format!("{} {place}", app.icons.get(icon)), (r.x + r.width - xe - 3) as usize, st.fg(c));
            }
        }
    }
}
