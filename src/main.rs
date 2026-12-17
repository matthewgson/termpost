mod app;
mod cal;
mod chat;
mod cli;
mod config;
mod demo;
mod editor;
mod mail;
mod theme;
mod ui;
mod readsel;
mod util;

use app::{App, EditorJob, Layout};
use config::Config;
use ratatui::{
    DefaultTerminal,
    crossterm::{
        cursor::SetCursorStyle,
        event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event},
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
};
use std::{
    io::stdout,
    process::Command,
    time::{Duration, Instant},
};

const USAGE: &str = "termpost — Apple Mail & Calendar in your terminal

USAGE:
    termpost            mail + calendar (split if the terminal is wide)
    termpost mail       mail only
    termpost cal        calendar only
    termpost split      mail | calendar side by side
    termpost messages   Apple Messages
    termpost herdr      mail here, calendar in a new herdr pane to the right
    termpost demo       try it on made-up mail and events (no permissions needed)

Press ? inside the app for keymaps. Config: ~/.config/termpost/config.toml";

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("demo") {
        // `termpost demo [mail|cal|split|<command>…]`: same app, made-up data.
        let d = demo::enter()?;
        args.remove(1);
        if args.len() == 1 {
            eprintln!("termpost demo: sandbox in {}", d.display());
        }
    }
    if args.get(1).map(String::as_str) == Some("__demo-cal") {
        return demo::cal_helper();
    }
    let arg = args.get(1).cloned().unwrap_or_default();
    config::migrate_old_name();
    let (cfg, cfg_err) = Config::load();
    editor::YANK_TO_CLIPBOARD.store(cfg.yank_to_clipboard, std::sync::atomic::Ordering::Relaxed);
    editor::FLASH.store(cfg.flash, std::sync::atomic::Ordering::Relaxed);
    if arg == "__deliver" {
        // detached worker for one queued message (see mail/outbox.rs)
        return mail::outbox::deliver(args.get(2).map(String::as_str).unwrap_or(""));
    }
    if arg == "__chat-delete" {
        // detached worker for one queued Messages delete (see chat/actions.rs)
        return chat::actions::run_queued_delete(args.get(2).map(String::as_str).unwrap_or(""));
    }
    if cli::COMMANDS.contains(&arg.as_str()) {
        std::process::exit(cli::run(&arg, &args[2..], cfg));
    }
    let layout = match arg.as_str() {
        "-h" | "--help" | "help" => {
            println!("{USAGE}\n\n{}", cli::HELP);
            return Ok(());
        }
        "-V" | "--version" => {
            println!("termpost {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "mail" | "m" => Layout::Mail,
        "cal" | "calendar" | "c" => Layout::Cal,
        "split" | "s" => Layout::Split,
        "messages" | "msgs" | "chat" | "texts" | "imessage" => Layout::Chat,
        "bench" => return bench(cfg),
        "herdr" => {
            spawn_herdr_calendar_pane(&cfg)?;
            Layout::Mail
        }
        "" => {
            let w = ratatui::crossterm::terminal::size().map(|s| s.0).unwrap_or(80);
            if w >= cfg.split_min_width { Layout::Split } else { Layout::Mail }
        }
        other => {
            eprintln!("unknown command '{other}'\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    std::thread::spawn(mail::outbox::resume);
    let mut app = App::new(cfg, layout, cfg_err);
    let mut terminal = ratatui::init();
    let _ = execute!(stdout(), EnableMouseCapture, EnableBracketedPaste);
    let res = run(&mut terminal, &mut app);
    app.save_composer_on_exit();
    app.composer = None;
    app.sync_draft_lock();
    let _ = execute!(stdout(), DisableMouseCapture, DisableBracketedPaste, SetCursorStyle::DefaultUserShape);
    ratatui::restore();
    res
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> anyhow::Result<()> {
    let mut last_tick = Instant::now();
    let mut shape = None;
    loop {
        if app.dirty {
            terminal.draw(|f| ui::draw(f, app))?;
            app.dirty = false;
            // vim's cursor shapes in the compose pane
            let want = app.cursor_shape();
            if want != shape {
                let st = match want {
                    Some(editor::VMode::Insert) => SetCursorStyle::SteadyBar,
                    Some(editor::VMode::Replace) => SetCursorStyle::SteadyUnderScore,
                    Some(_) => SetCursorStyle::SteadyBlock,
                    None => SetCursorStyle::DefaultUserShape,
                };
                let _ = execute!(stdout(), st);
                shape = want;
            }
        }
        if event::poll(Duration::from_millis(30))? {
            // drain all pending input before redrawing (keeps key-repeat snappy)
            loop {
                match event::read()? {
                    Event::Key(k) if k.kind == event::KeyEventKind::Press => app.on_key(k),
                    Event::Mouse(m) => app.on_mouse(m),
                    Event::Paste(s) => app.on_paste(s),
                    Event::Resize(..) => app.dirty = true,
                    _ => {}
                }
                if app.quit || app.editor_job.is_some() || !event::poll(Duration::from_millis(0))? {
                    break;
                }
            }
        }
        while let Ok(m) = app.rx.try_recv() {
            app.handle_msg(m);
        }
        if last_tick.elapsed() >= Duration::from_millis(100) {
            app.tick();
            last_tick = Instant::now();
        }
        if let Some(job) = app.editor_job.take() {
            let _ = execute!(stdout(), SetCursorStyle::DefaultUserShape);
            shape = None;
            let ok = run_editor(terminal, app, &job);
            app.editor_done(job, ok);
            terminal.clear()?;
        }
        if app.quit {
            // conversations deleted with dd whose undo delay hasn't run out
            app.chat_run_deletes(true);
            return Ok(());
        }
    }
}

/// Suspend the TUI, hand the terminal to the editor, then come back.
fn run_editor(terminal: &mut DefaultTerminal, app: &App, job: &EditorJob) -> bool {
    let (path, line, mail) = match job {
        EditorJob::Mail(d) => (d.path.clone(), d.cursor_line, true),
        EditorJob::Event(d) => (d.path.clone(), 1, false),
    };
    let _ = execute!(stdout(), DisableMouseCapture, DisableBracketedPaste, LeaveAlternateScreen);
    let _ = disable_raw_mode();

    let editor = app.cfg.editor();
    let mut parts = editor.split_whitespace();
    let bin = parts.next().unwrap_or("nvim").to_string();
    let mut cmd = Command::new(&bin);
    cmd.args(parts);
    if bin.ends_with("vim") || bin.ends_with("nvim") || bin == "vi" {
        cmd.arg(format!("+{line}"));
        if mail {
            // mail syntax for headers/quotes, but soft-wrap instead of hard 72-col wrap
            let dict = config::cache_dir().join("addresses.txt");
            cmd.args(["-c", "set ft=mail", "-c", "setlocal textwidth=0 wrap linebreak spell"]);
            cmd.arg("-c").arg(format!("setlocal iskeyword+=@-@,.,- dictionary={} complete+=k", dict.display()));
        } else {
            cmd.args(["-c", "set ft=conf", "-c", "setlocal textwidth=0 wrap linebreak"]);
        }
    }
    cmd.arg(&path);
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);

    let _ = enable_raw_mode();
    let _ = execute!(stdout(), EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste);
    let _ = terminal.clear();
    ok
}

/// `termpost herdr`: open the calendar in a new pane to the right of this one.
pub fn spawn_herdr_calendar_pane(cfg: &Config) -> anyhow::Result<()> {
    if std::env::var("HERDR_ENV").is_err() {
        anyhow::bail!("`termpost herdr` must be run inside a herdr pane");
    }
    let ratio = (1.0 - cfg.split_ratio).clamp(0.2, 0.8);
    let out = Command::new("herdr")
        .args(["pane", "split", "--current", "--direction", "right", "--ratio", &format!("{ratio:.2}"), "--no-focus", "--cwd"])
        .arg(dirs::home_dir().unwrap_or_default())
        .output()?;
    if !out.status.success() {
        anyhow::bail!("herdr pane split failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let pane = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| find_key(&v, "pane_id"))
        .unwrap_or_else(|| text.trim().to_string());
    let exe = std::env::current_exe()?;
    Command::new("herdr").args(["pane", "run", &pane]).arg(format!("'{}' cal", exe.display())).status()?;
    Ok(())
}

fn find_key(v: &serde_json::Value, key: &str) -> Option<String> {
    match v {
        serde_json::Value::Object(m) => {
            if let Some(s) = m.get(key).and_then(|x| x.as_str()) {
                return Some(s.to_string());
            }
            m.values().find_map(|x| find_key(x, key))
        }
        serde_json::Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

/// Hidden: `termpost bench` times startup and common operations headlessly.
fn bench(cfg: Config) -> anyhow::Result<()> {
    use ratatui::{Terminal, backend::TestBackend};
    let t0 = Instant::now();
    let mut app = App::new(cfg, Layout::Split, None);
    let t_new = t0.elapsed();
    let mut term = Terminal::new(TestBackend::new(200, 52))?;
    let t1 = Instant::now();
    term.draw(|f| ui::draw(f, &mut app))?;
    let t_draw = t1.elapsed();
    // wait for the calendar helper's first answer
    let t2 = Instant::now();
    while app.cal.events.is_empty() && t2.elapsed() < Duration::from_secs(5) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(50)) {
            app.handle_msg(m);
        }
    }
    let t_cal = t2.elapsed();
    let t3 = Instant::now();
    for _ in 0..100 {
        app.on_key(ratatui::crossterm::event::KeyEvent::from(ratatui::crossterm::event::KeyCode::Char('j')));
        term.draw(|f| ui::draw(f, &mut app))?;
    }
    let t_nav = t3.elapsed() / 100;
    let t4 = Instant::now();
    app.run_command("search the");
    let t_search = t4.elapsed();
    let t5 = Instant::now();
    app.set_layout(Layout::Mail);
    app.open_reader();
    let mut n = 0;
    while n < 10 && t5.elapsed() < Duration::from_secs(3) {
        if let Ok(m) = app.rx.recv_timeout(Duration::from_millis(20)) {
            app.handle_msg(m);
            n += 1;
        } else {
            break;
        }
    }
    term.draw(|f| ui::draw(f, &mut app))?;
    let t_read = t5.elapsed();
    println!("startup (db + state):   {:>7.1} ms", t_new.as_secs_f64() * 1e3);
    println!("first frame:            {:>7.1} ms", t_draw.as_secs_f64() * 1e3);
    println!("calendar events ready:  {:>7.1} ms ({} events)", t_cal.as_secs_f64() * 1e3, app.cal.events.len());
    println!("j + redraw (avg):       {:>7.2} ms", t_nav.as_secs_f64() * 1e3);
    println!("search all mail:        {:>7.1} ms ({} hits)", t_search.as_secs_f64() * 1e3, app.mail.as_ref().map(|m| m.rows.len()).unwrap_or(0));
    println!("open conversation:      {:>7.1} ms", t_read.as_secs_f64() * 1e3);
    Ok(())
}
