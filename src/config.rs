use serde::Deserialize;
use std::{collections::HashMap, path::PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Colour scheme; see `termpost themes` / `:theme`.
    pub theme: String,
    /// Don't paint a background; let the terminal's own background show through.
    pub transparent: bool,
    /// Use Nerd Font icons (disable if your terminal font lacks them).
    pub icons: bool,
    /// Write mail and events in termpost's own vim-style compose pane.
    /// false = suspend the TUI and use `editor` instead.
    pub inline_editor: bool,
    /// External editor (`:nvim` in the compose pane, or always when
    /// `inline_editor = false`). Defaults to $EDITOR, then nvim.
    pub editor: Option<String>,
    /// Fraction of the width given to mail in split view.
    pub split_ratio: f32,
    /// Start in split view when the terminal is at least this wide.
    pub split_min_width: u16,
    /// day | week | month | year | agenda
    pub calendar_view: String,
    /// Mark a message read after the selection rests on it this long (ms). Negative = never.
    pub mark_read_delay_ms: i64,
    /// Group messages by conversation, like Apple Mail.
    pub threads: bool,
    /// comfortable (3-line rows like Apple Mail) | compact (1-line rows)
    pub list_density: String,
    /// Fold quoted text in the reader.
    pub fold_quotes: bool,
    /// sunday | monday
    pub week_start: String,
    /// Hour the day/week views scroll to initially.
    pub day_start_hour: u32,
    /// Mailbox names (last path component) hidden from the sidebar.
    pub hidden_mailboxes: Vec<String>,
    /// Plain-text signatures keyed by sending address.
    pub signatures: HashMap<String, String>,
    /// Address to compose from when nothing else decides it.
    pub default_from: Option<String>,
    /// Seconds a sent message waits (and can be undone) before it goes to
    /// Mail.app. Unset = follow Mail's "Undo send delay" setting.
    pub send_delay: Option<u64>,
    /// "native" (default): type into Mail's real compose window, in the
    /// background, so the message looks hand-written. "script": set the text
    /// by script (it arrives inside a cite blockquote because of a Mail.app bug).
    pub send_method: String,
    /// Folder attachments are saved to (`D` in the reader). Default ~/Downloads.
    pub download_dir: Option<String>,
    /// Show the `:` / `/` command line as a popup near the top (like LazyVim)
    /// instead of on the bottom line.
    pub cmdline_popup: bool,
    /// The keys that work where you are, on the bottom line when it has nothing else to show.
    pub key_hints: bool,
    /// Open a new message in Insert mode (on the To: line). Default: Normal mode.
    /// Messages: mark a chat read (in Messages, which may send read
    /// receipts) once you open its conversation in termpost.
    pub messages_mark_read: bool,
    /// Seconds a deleted conversation waits (u undoes) before Messages deletes it.
    pub messages_delete_delay: u64,
    /// `y` copies to the system clipboard too (in the reader and the compose editor).
    pub yank_to_clipboard: bool,
    /// Calendar: open Zoom and Teams meetings in their app (when installed)
    /// rather than the browser.
    pub meetings_in_app: bool,
    /// The compose editor's `s` jumps like flash.nvim (false: vim's `s`).
    pub flash: bool,
    pub compose_insert: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme: "gruvbox".into(),
            transparent: false,
            icons: true,
            inline_editor: true,
            editor: None,
            split_ratio: 0.56,
            split_min_width: 150,
            calendar_view: "week".into(),
            mark_read_delay_ms: 900,
            threads: true,
            list_density: "comfortable".into(),
            fold_quotes: true,
            week_start: "sunday".into(),
            day_start_hour: 8,
            hidden_mailboxes: [
                "Conversation History",
                "Journal",
                "Tasks",
                "Notes",
                "Outbox",
                "Scheduled",
                "SendLater",
                "Sync Issues",
                "[Gmail]Trash",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            signatures: HashMap::new(),
            default_from: None,
            send_delay: None,
            send_method: "native".into(),
            download_dir: None,
            cmdline_popup: true,
            key_hints: true,
            compose_insert: false,
            messages_mark_read: true,
            messages_delete_delay: 10,
            yank_to_clipboard: true,
            meetings_in_app: true,
            flash: true,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        if let Some(d) = crate::demo::dir() {
            return d.join("config/config.toml");
        }
        if let Some(p) = std::env::var_os("TERMPOST_CONFIG") {
            return PathBuf::from(p);
        }
        dirs::home_dir().unwrap_or_default().join(".config/termpost/config.toml")
    }

    pub fn load() -> (Config, Option<String>) {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(s) => match toml::from_str::<Config>(&s) {
                Ok(c) => (c, None),
                Err(e) => (Config::default(), Some(format!("config error: {e}"))),
            },
            Err(_) => (Config::default(), None),
        }
    }

    pub fn editor(&self) -> String {
        self.editor
            .clone()
            .or_else(|| std::env::var("EDITOR").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "nvim".into())
    }

    pub fn native_send(&self) -> bool {
        !self.send_method.eq_ignore_ascii_case("script")
    }

    pub fn week_starts_monday(&self) -> bool {
        self.week_start.eq_ignore_ascii_case("monday")
    }
}

/// Set a top-level `key = value` in config.toml, keeping comments and layout.
/// `value` must already be TOML (e.g. `"\"nord\""`).
pub fn set_key(key: &str, value: &str) -> std::io::Result<PathBuf> {
    let p = Config::path();
    std::fs::create_dir_all(p.parent().unwrap())?;
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let first_table = lines.iter().position(|l| l.trim_start().starts_with('[')).unwrap_or(lines.len());
    let is_key = |l: &str| {
        let l = l.trim_start();
        l.strip_prefix(key).map(|r| r.trim_start().starts_with('=')).unwrap_or(false)
    };
    let new = format!("{key} = {value}");
    match lines[..first_table].iter().position(|l| is_key(l)) {
        Some(i) => lines[i] = new,
        None => lines.insert(0, new),
    }
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(&p, out)?;
    Ok(p)
}

/// One-time move of files from the app's old name (mailtui → termpost).
pub fn migrate_old_name() {
    let pairs = [
        (dirs::home_dir().map(|h| h.join(".config/mailtui")), dirs::home_dir().map(|h| h.join(".config/termpost"))),
        (dirs::data_dir().map(|d| d.join("mailtui")), dirs::data_dir().map(|d| d.join("termpost"))),
        (dirs::cache_dir().map(|d| d.join("mailtui")), dirs::cache_dir().map(|d| d.join("termpost"))),
    ];
    for (old, new) in pairs {
        if let (Some(old), Some(new)) = (old, new) {
            if old.is_dir() && !new.exists() {
                let _ = std::fs::rename(&old, &new);
                let _ = std::fs::remove_file(new.join("mailtui-calhelper"));
            }
        }
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = crate::demo::dir() {
        return d.join("data");
    }
    let d = dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("termpost");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn cache_dir() -> PathBuf {
    if let Some(d) = crate::demo::dir() {
        return d.join("cache");
    }
    let d = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("termpost");
    let _ = std::fs::create_dir_all(&d);
    d
}
