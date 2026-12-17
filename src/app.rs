use crate::{
    cal::{self, CalClient, CalMsg, Calendar, Event, template::EventDraft},
    config::Config,
    editor::{Completer, Editor, Ex, Resp, VMode},
    mail::{
        actions::{self, Account, MsgRef, Outgoing},
        compose::{self, Draft, Template},
        db::{self, Mailbox, MsgRow, Role, Scope},
        msg::{self, Parsed},
        outbox,
    },
    theme::Theme,
    util::{self, Icons},
};
use chrono::{Datelike, Duration as CDuration, Local, NaiveDate, Timelike};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::Rect,
};
use rusqlite::Connection;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, Instant},
};

// ---------------------------------------------------------------------------
// Messages from background threads

pub enum AppMsg {
    Cal(CalMsg),
    DbChanged,
    Body { id: i64, parsed: Option<Parsed> },
    Action { label: String, result: Result<String, String> },
    Accounts(Vec<Account>),
    /// Messages' database changed.
    ChatChanged,
    /// The actions Messages offers on a message (for the emoji tapback picker).
    ChatActions(Result<Vec<String>, String>),
}

// ---------------------------------------------------------------------------
// UI state

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    Mail,
    Cal,
    Split,
    Chat,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Sidebar,
    List,
    Reader,
    Cal,
    Compose,
    Chat,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Normal,
    Search,
    Command,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CalView {
    Day,
    Week,
    Month,
    Year,
    Agenda,
}

impl CalView {
    pub fn parse(s: &str) -> Option<CalView> {
        Some(match s.to_ascii_lowercase().as_str() {
            "day" | "d" => CalView::Day,
            "week" | "w" => CalView::Week,
            "month" | "m" => CalView::Month,
            "year" | "y" => CalView::Year,
            "agenda" | "a" | "list" | "schedule" => CalView::Agenda,
            _ => return None,
        })
    }
    pub fn label(&self) -> &'static str {
        match self {
            CalView::Day => "Day",
            CalView::Week => "Week",
            CalView::Month => "Month",
            CalView::Year => "Year",
            CalView::Agenda => "Agenda",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
}

/// A mail action that `u` can take back.
#[derive(Clone, Debug)]
pub enum UndoOp {
    /// rows with their read state before
    Read(Vec<(MsgRow, bool)>),
    /// rows with their flag before
    Flag(Vec<(MsgRow, bool)>),
    /// delete / archive / junk / move: what moved, from where to where
    Moved { what: String, items: Vec<Moved> },
}

#[derive(Clone, Debug)]
pub struct Moved {
    pub old_id: i64,
    pub message_id: i64,
    pub conversation: i64,
    /// where it was (account name, path), to move it back to
    pub from: (String, String),
    /// where it went: account name, path and mailbox id
    pub to: (String, String, i64),
}

#[derive(Clone, Debug)]
pub enum SideKind {
    Header,
    Scope(Scope),
    /// "Attachments": show only messages with attachments, in any mailbox.
    AttFilter,
}

#[derive(Clone, Debug)]
pub struct SideItem {
    pub kind: SideKind,
    pub label: String,
    pub icon: &'static str,
    pub unread: i64,
}

pub struct Reader {
    pub rows: Vec<MsgRow>, // conversation, newest first
    pub focus: usize,
    pub scroll: usize,
    pub unfolded: HashSet<i64>,
    pub card_offsets: Vec<usize>,
    pub total_lines: usize,
    pub height: usize,
    pub follow_focus: bool,
    /// Links in the conversation, in reading order: (url, link text).
    pub links: Vec<(String, String)>,
    /// The link chosen with Tab / S-Tab (an index into `links`).
    pub link_sel: Option<usize>,
    /// Scroll the chosen link into view on the next draw.
    pub link_follow: bool,
    /// Choose the first attachment once the conversation is drawn (Tab from the list).
    pub want_att: bool,
    /// Where links are on screen: (x0, x1, y, link index).
    pub hits: Vec<(u16, u16, u16, usize)>,
    /// Attachment download buttons on screen: (x0, x1, y, message id, attachment index).
    pub saves: Vec<(u16, u16, u16, i64, usize)>,
    /// The text of every line as drawn, for selecting and copying.
    pub plain: Vec<String>,
    /// Screen position of the first drawn line's text: (x, y).
    pub origin: (u16, u16),
    /// A visual-mode (v / V) or mouse selection.
    pub sel: Option<crate::readsel::Sel>,
    /// Where the left button went down, on screen and in the text (a click
    /// acts on release, a drag selects).
    pub press: Option<(u16, u16, crate::readsel::Pos)>,
    /// `s` in cursor mode: a flash jump in progress.
    pub flash: Option<crate::readsel::Flash>,
}

#[derive(Clone)]
pub enum PickValue {
    Scope(Scope),
    MoveTo(String, String),
    Draft(PathBuf),
    Attachment(i64, usize),
    Calendar(String),
    Theme(String),
    Outbox(String),
    MailDraft(i64),
    Link(String),
    /// Save these attachments (message id, index) to the downloads folder.
    SaveAttachments(Vec<(i64, usize)>),
    /// Messages: a tapback (by the name Messages gives it), more emoji, a
    /// recipient for a new message, a file to open, a chat to go to.
    ChatReact(String),
    ChatMoreReactions,
    ChatTo(String),
    ChatFile(PathBuf),
    ChatGo(String),
}

pub struct PickItem {
    pub label: String,
    pub detail: String,
    pub icon: &'static str,
    pub value: PickValue,
    pub checked: Option<bool>,
}

pub struct Picker {
    pub title: String,
    pub items: Vec<PickItem>,
    pub query: String,
    pub sel: usize,
    /// Keep the picker open after choosing (toggle lists).
    pub sticky: bool,
}

impl Picker {
    pub fn filtered(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        let mut v: Vec<(i64, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| fuzzy(&q, &format!("{} {}", it.label, it.detail).to_lowercase()).map(|s| (s, i)))
            .collect();
        if !q.is_empty() {
            v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        v.into_iter().map(|x| x.1).collect()
    }
}

/// Tiny subsequence matcher; higher score = tighter match.
fn fuzzy(q: &str, s: &str) -> Option<i64> {
    if q.is_empty() {
        return Some(0);
    }
    if let Some(p) = s.find(q) {
        return Some(1000 - p as i64);
    }
    let mut it = s.chars();
    let mut gaps = 0;
    for qc in q.chars() {
        let mut found = false;
        for c in it.by_ref() {
            if c == qc {
                found = true;
                break;
            }
            gaps += 1;
        }
        if !found {
            return None;
        }
    }
    Some(500 - gaps)
}

pub enum Confirm {
    Send(Draft),
    /// Unsend one of my messages in Messages.
    Unsend { chat: crate::chat::db::Chat, text: String, nth: usize, preview: String },
    DeleteEvent(Event),
    Quit,
}

pub enum Popup {
    None,
    Help(usize),
    Picker(Picker),
    Confirm(Confirm),
    EventDetail(Event),
}

pub enum EditorJob {
    Mail(Draft),
    Event(EventDraft),
}

impl EditorJob {
    pub fn path(&self) -> &std::path::Path {
        match self {
            EditorJob::Mail(d) => &d.path,
            EditorJob::Event(d) => &d.path,
        }
    }
}

/// The compose pane: a draft (mail or event) open in the built-in editor.
pub struct Composer {
    pub ed: Editor,
    pub job: EditorJob,
    /// Where focus goes back to when the pane closes.
    pub return_focus: Focus,
}

impl Composer {
    pub fn title(&self) -> &'static str {
        match &self.job {
            EditorJob::Mail(d) => match d.meta.kind.as_str() {
                "reply" => "Reply",
                "replyall" => "Reply All",
                "forward" => "Forward",
                _ => "New Message",
            },
            EditorJob::Event(d) => {
                if d.editing.is_some() {
                    "Edit Event"
                } else {
                    "New Event"
                }
            }
        }
    }

    /// The value of a header line ("Subject", "Title"), as currently typed.
    pub fn header(&self, key: &str) -> String {
        let he = self.ed.header_end();
        self.ed.lines[..he]
            .iter()
            .map(|l| l.iter().collect::<String>())
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(key)).map(|(_, v)| v.trim().to_string()))
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------

pub struct MailState {
    pub conn: Connection,
    pub boxes: Vec<Mailbox>,
    pub box_idx: HashMap<i64, usize>,
    pub accounts: Vec<Account>,
    pub sidebar: Vec<SideItem>,
    pub side_sel: usize,
    pub scope: Scope,
    pub filter: String,
    /// Only messages with attachments (`gA`, or "Attachments" in the sidebar).
    pub att_only: bool,
    pub rows: Vec<MsgRow>,
    pub raw_count: usize,
    pub sel: usize,
    pub offset: usize,
    pub limit: usize,
    pub threads: bool,
    pub reader: Option<Reader>,
    pub show_sidebar: bool,
    pub sel_since: Instant,
    /// The selection (by its `sel_since`) that was already auto-marked read:
    /// each selection is marked once, so `u` (mark unread) sticks while you
    /// keep looking at the message.
    pub auto_read_for: Option<Instant>,
    pub bodies: HashMap<i64, Option<Parsed>>,
    pub loading: HashSet<i64>,
    pub pending_removed: HashMap<i64, Instant>,
    /// After an undo: put the cursor on this message (Message-ID hash,
    /// conversation) once it is back in the list.
    pub select_after: Option<(i64, i64, Instant)>,
    pub pending_flags: HashMap<i64, (Option<bool>, Option<bool>, Instant)>, // (read, flagged)
    pub preview_due: Option<Instant>,
    pub reload_due: Option<Instant>,
    pub list_height: usize,
    pub render_cache: HashMap<(i64, u16, bool), msg::Rendered>,
}

pub struct CalState {
    pub client: Option<CalClient>,
    pub granted: Option<bool>,
    pub error: Option<String>,
    pub calendars: Vec<Calendar>,
    pub default_cal: String,
    pub hidden: HashSet<String>,
    pub events: Vec<Event>,
    pub loaded: (i64, i64),
    pub requested: (i64, i64),
    pub view: CalView,
    pub cursor: NaiveDate,
    pub slot: u32, // minutes from midnight
    pub scroll_min: u32,
    pub sel_event: Option<(String, i64)>,
    pub agenda_sel: usize,
    pub show_sidebar: bool,
    pub refresh_due: Option<Instant>,
    pub grid_rows: usize,
    pub rows_per_hour: u32,
}

pub struct UiRects {
    pub sidebar: Rect,
    pub list: Rect,
    pub reader: Rect,
    pub cal: Rect,
    pub compose: Rect,
    /// The text area inside the compose pane (for mouse clicks).
    pub compose_text: Rect,
    /// How far the help (`?`) can scroll at the current size.
    pub help_max: usize,
    /// Messages: the chat list and the conversation.
    pub chat_list: Rect,
    pub chat_thread: Rect,
}

pub struct App {
    pub cfg: Config,
    pub theme: Theme,
    pub icons: Icons,
    pub tx: Sender<AppMsg>,
    pub rx: Receiver<AppMsg>,
    pub layout: Layout,
    pub focus: Focus,
    pub last_mail_focus: Focus,
    pub mode: Mode,
    pub input: String,
    pub pending: String,
    pub pending_at: Instant,
    pub count: Option<usize>,
    pub popup: Popup,
    pub status: Option<(String, Level, Instant)>,
    pub busy: usize,
    pub quit: bool,
    pub editor_job: Option<EditorJob>,
    pub composer: Option<Composer>,
    /// The draft file this termpost has marked open (so `delete-draft` leaves it alone).
    draft_lock: Option<PathBuf>,
    pub mail: Option<MailState>,
    pub cal: CalState,
    pub chat: Option<crate::chat::pane::ChatState>,
    pub rects: UiRects,
    pub dirty: bool,
    pub last_clock: u32,
    pub cmd_history: Vec<String>,
    /// `:` line completion: the chosen entry, and what was typed before cycling.
    pub cmd_sel: Option<usize>,
    pub cmd_typed: String,
    /// Position while walking `:` history with Up/Down.
    pub hist_pos: Option<usize>,
    /// Set after the first key/mouse input; auto mark-as-read waits for it.
    pub interacted: bool,
    /// Theme to restore if the theme picker is cancelled.
    pub theme_before: Option<String>,
    /// Sends started here that are still counting down / in flight.
    pub outbox_watch: Vec<OutWatch>,
    /// Mail actions to undo with `u`, newest last.
    pub undo: Vec<UndoOp>,
    last_outbox_poll: Instant,
    /// Formatted addresses for To/Cc/Bcc completion, and when they were read.
    addr_cache: Option<(Instant, Vec<String>)>,
}

pub struct OutWatch {
    pub id: String,
    pub due: i64,
    pub subject: String,
    pub sending: bool,
}

const PAGE: usize = 400;

impl App {
    pub fn new(cfg: Config, layout: Layout, cfg_err: Option<String>) -> App {
        let (tx, rx) = channel();
        let theme = Theme::by_name(&cfg.theme, cfg.transparent);
        let icons = Icons { on: cfg.icons };
        let today = Local::now().date_naive();
        let now_min = Local::now().hour() * 60;
        let mut app = App {
            theme,
            icons,
            tx,
            rx,
            layout,
            focus: match layout {
                Layout::Cal => Focus::Cal,
                Layout::Chat => Focus::Chat,
                _ => Focus::List,
            },
            last_mail_focus: Focus::List,
            mode: Mode::Normal,
            input: String::new(),
            pending: String::new(),
            pending_at: Instant::now(),
            count: None,
            popup: Popup::None,
            status: None,
            busy: 0,
            quit: false,
            editor_job: None,
            composer: None,
            draft_lock: None,
            mail: None,
            chat: None,
            cal: CalState {
                client: None,
                granted: None,
                error: None,
                calendars: vec![],
                default_cal: String::new(),
                hidden: load_hidden(),
                events: vec![],
                loaded: (0, 0),
                requested: (0, 0),
                view: CalView::parse(&cfg.calendar_view).unwrap_or(CalView::Week),
                cursor: today,
                slot: now_min,
                scroll_min: cfg.day_start_hour * 60,
                sel_event: None,
                agenda_sel: 0,
                show_sidebar: true,
                refresh_due: None,
                grid_rows: 30,
                rows_per_hour: 2,
            },
            rects: UiRects {
                sidebar: Rect::default(),
                list: Rect::default(),
                reader: Rect::default(),
                cal: Rect::default(),
                compose: Rect::default(),
                compose_text: Rect::default(),
                help_max: usize::MAX,
                chat_list: Rect::default(),
                chat_thread: Rect::default(),
            },
            dirty: true,
            last_clock: 0,
            cmd_history: vec![],
            cmd_sel: None,
            cmd_typed: String::new(),
            hist_pos: None,
            interacted: false,
            theme_before: None,
            outbox_watch: Vec::new(),
            undo: Vec::new(),
            last_outbox_poll: Instant::now(),
            addr_cache: None,
            cfg,
        };
        if let Some(e) = cfg_err {
            app.notify(e, Level::Error);
        }
        match layout {
            Layout::Chat => app.init_chat(),
            Layout::Mail => app.init_mail(),
            Layout::Cal => app.init_cal(),
            Layout::Split => {
                app.init_mail();
                app.init_cal();
            }
        }
        app
    }

    pub fn notify(&mut self, s: impl Into<String>, lvl: Level) {
        self.status = Some((s.into(), lvl, Instant::now()));
        self.dirty = true;
    }

    // -----------------------------------------------------------------------
    // Initialisation

    pub fn init_mail(&mut self) {
        if self.mail.is_some() {
            return;
        }
        let conn = match db::open() {
            Ok(c) => c,
            Err(e) => {
                self.notify(format!("{e:#}"), Level::Error);
                return;
            }
        };
        let boxes = db::load_mailboxes(&conn).unwrap_or_default();
        let accounts = actions::cached_accounts();
        let mut m = MailState {
            conn,
            box_idx: HashMap::new(),
            boxes,
            accounts,
            sidebar: vec![],
            side_sel: 1,
            scope: Scope::AllInboxes,
            filter: String::new(),
            att_only: false,
            rows: vec![],
            raw_count: 0,
            sel: 0,
            offset: 0,
            limit: PAGE,
            threads: self.cfg.threads,
            reader: None,
            show_sidebar: true,
            sel_since: Instant::now(),
            auto_read_for: None,
            bodies: HashMap::new(),
            loading: HashSet::new(),
            pending_removed: HashMap::new(),
            select_after: None,
            pending_flags: HashMap::new(),
            preview_due: Some(Instant::now()),
            reload_due: None,
            list_height: 30,
            render_cache: HashMap::new(),
        };
        m.box_idx = m.boxes.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
        self.mail = Some(m);
        self.rebuild_sidebar();
        self.reload_list(false);

        // Account names (needed for actions) come from Mail.app; cache them.
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Ok(a) = actions::list_accounts() {
                let _ = tx.send(AppMsg::Accounts(a));
            }
        });

        // Watch the database for changes made by Mail.app.
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let Ok(c) = db::open() else { return };
            let mut last = db::data_version(&c);
            let mut last_wal = wal_mtime();
            loop {
                std::thread::sleep(Duration::from_millis(1200));
                let v = db::data_version(&c);
                let w = wal_mtime();
                if v != last || w != last_wal {
                    last = v;
                    last_wal = w;
                    if tx.send(AppMsg::DbChanged).is_err() {
                        break;
                    }
                }
            }
        });
    }

    pub fn init_cal(&mut self) {
        if self.cal.client.is_some() {
            return;
        }
        match CalClient::spawn(self.tx.clone()) {
            Ok(mut c) => {
                c.calendars();
                self.cal.client = Some(c);
                self.ensure_cal_range(true);
            }
            Err(e) => self.cal.error = Some(format!("{e:#}")),
        }
    }

    // -----------------------------------------------------------------------
    // Mail: data

    fn mbox(&self, id: i64) -> Option<&Mailbox> {
        let m = self.mail.as_ref()?;
        m.box_idx.get(&id).map(|&i| &m.boxes[i])
    }

    pub fn account_name(&self, uuid: &str) -> String {
        self.mail
            .as_ref()
            .and_then(|m| m.accounts.iter().find(|a| a.id == uuid).map(|a| a.name.clone()))
            .unwrap_or_else(|| if self.mbox_scheme(uuid) == "local" { "On My Mac".into() } else { uuid[..8.min(uuid.len())].to_string() })
    }

    fn mbox_scheme(&self, uuid: &str) -> String {
        self.mail
            .as_ref()
            .and_then(|m| m.boxes.iter().find(|b| b.account == uuid).map(|b| b.scheme.clone()))
            .unwrap_or_default()
    }

    fn rebuild_sidebar(&mut self) {
        let hidden = self.cfg.hidden_mailboxes.clone();
        let icon = |n: &str| self.icons.get(n);
        let Some(m) = self.mail.as_ref() else { return };
        let sum = |r: Role| m.boxes.iter().filter(|b| b.role == r).map(|b| b.unread).sum::<i64>();
        let mut items = vec![
            SideItem { kind: SideKind::Header, label: "Favorites".into(), icon: "", unread: 0 },
            SideItem { kind: SideKind::Scope(Scope::AllInboxes), label: "All Inboxes".into(), icon: icon("allinbox"), unread: sum(Role::Inbox) },
            SideItem { kind: SideKind::Scope(Scope::Unread), label: "Unread".into(), icon: icon("unread"), unread: 0 },
            SideItem { kind: SideKind::Scope(Scope::Flagged), label: "Flagged".into(), icon: icon("flag"), unread: 0 },
            SideItem { kind: SideKind::Scope(Scope::AllDrafts), label: "Drafts".into(), icon: icon("drafts"), unread: 0 },
            SideItem { kind: SideKind::Scope(Scope::AllSent), label: "Sent".into(), icon: icon("sent"), unread: 0 },
            SideItem { kind: SideKind::AttFilter, label: "Attachments".into(), icon: icon("attach"), unread: 0 },
        ];
        // Accounts in a stable order: the ones Mail knows about first.
        let mut accts: Vec<String> = Vec::new();
        for a in &m.accounts {
            accts.push(a.id.clone());
        }
        for b in &m.boxes {
            if !accts.contains(&b.account) {
                accts.push(b.account.clone());
            }
        }
        for acct in accts {
            let mut bs: Vec<&Mailbox> = m
                .boxes
                .iter()
                .filter(|b| b.account == acct)
                .filter(|b| {
                    let last = b.path.rsplit('/').next().unwrap_or(&b.path);
                    !last.starts_with("__") && !b.path.starts_with("__") && !hidden.iter().any(|h| h == last || h == &b.path)
                })
                .filter(|b| b.total > 0 || b.role != Role::Other)
                .collect();
            if bs.is_empty() {
                continue;
            }
            bs.sort_by(|a, b| a.role.cmp(&b.role).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            let name = m
                .accounts
                .iter()
                .find(|a| a.id == acct)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| if bs[0].scheme == "local" { "On My Mac".into() } else { acct[..8].to_string() });
            items.push(SideItem { kind: SideKind::Header, label: name, icon: "", unread: 0 });
            for b in bs {
                let ic = match b.role {
                    Role::Inbox => icon("inbox"),
                    Role::Drafts => icon("drafts"),
                    Role::Sent => icon("sent"),
                    Role::Junk => icon("junk"),
                    Role::Trash => icon("trash"),
                    Role::Archive | Role::AllMail => icon("archive"),
                    Role::Other => if b.is_label() { icon("label") } else { icon("folder") },
                };
                let unread = if matches!(b.role, Role::Trash | Role::Sent | Role::Drafts | Role::AllMail) { 0 } else { b.unread };
                items.push(SideItem { kind: SideKind::Scope(Scope::Mailbox(b.id)), label: b.name.clone(), icon: ic, unread });
            }
        }
        let m = self.mail.as_mut().unwrap();
        m.sidebar = items;
        if let Some(i) = m.sidebar.iter().position(|s| matches!(&s.kind, SideKind::Scope(sc) if *sc == m.scope)) {
            m.side_sel = i;
        }
    }

    pub fn scope_title(&self) -> String {
        let Some(m) = self.mail.as_ref() else { return "Mail".into() };
        match &m.scope {
            Scope::AllInboxes => "All Inboxes".into(),
            Scope::Unread => "Unread".into(),
            Scope::Flagged => "Flagged".into(),
            Scope::AllDrafts => "Drafts".into(),
            Scope::AllSent => "Sent".into(),
            Scope::Everywhere => "All Mail".into(),
            Scope::Mailbox(id) => match self.mbox(*id) {
                Some(b) => format!("{} — {}", b.name, self.account_name(&b.account)),
                None => "Mailbox".into(),
            },
        }
    }

    /// Reload the message list, keeping the selection on the same message.
    pub fn reload_list(&mut self, keep: bool) {
        let Some(m) = self.mail.as_mut() else { return };
        let keep_id = if keep { m.rows.get(m.sel).map(|r| r.id) } else { None };
        let raw = match db::load_messages_with(&m.conn, &m.scope, &m.boxes, &m.filter, m.limit, m.att_only) {
            Ok(r) => r,
            Err(e) => {
                let s = format!("query failed: {e}");
                self.notify(s, Level::Error);
                return;
            }
        };
        let m = self.mail.as_mut().unwrap();
        m.raw_count = raw.len();
        let mut raw = raw;
        msg::fix_attachments(&mut raw, &m.boxes);
        if m.att_only {
            raw.retain(|r| r.att > 0);
        }
        let now = Instant::now();
        m.pending_removed.retain(|_, t| now.duration_since(*t) < Duration::from_secs(20));
        m.pending_flags.retain(|_, t| now.duration_since(t.2) < Duration::from_secs(20));
        let mut raw: Vec<MsgRow> = raw.into_iter().filter(|r| !m.pending_removed.contains_key(&r.id)).collect();
        for r in raw.iter_mut() {
            if let Some((rd, fl, _)) = m.pending_flags.get(&r.id) {
                if let Some(rd) = rd {
                    r.read = *rd;
                    r.thread_unread = !*rd;
                }
                if let Some(fl) = fl {
                    r.flagged = *fl;
                }
            }
        }
        m.rows = if m.threads { db::thread(raw) } else { raw };
        if let Some(id) = keep_id {
            if let Some(i) = m.rows.iter().position(|r| r.id == id) {
                m.sel = i;
            }
        }
        if let Some((mid, conv, t)) = m.select_after {
            let found = m.rows.iter().position(|r| (mid != 0 && r.message_id == mid) || (conv != 0 && r.conversation == conv));
            if let Some(i) = found {
                if m.sel != i {
                    m.sel = i;
                    m.reader = None;
                    m.preview_due = Some(Instant::now());
                }
                m.select_after = None;
            } else if t.elapsed() > Duration::from_secs(30) {
                m.select_after = None;
            }
        }
        if m.sel >= m.rows.len() {
            m.sel = m.rows.len().saturating_sub(1);
        }
        self.dirty = true;
    }

    fn refresh_boxes(&mut self) {
        if let Some(m) = self.mail.as_mut() {
            if let Ok(b) = db::load_mailboxes(&m.conn) {
                m.boxes = b;
                m.box_idx = m.boxes.iter().enumerate().map(|(i, b)| (b.id, i)).collect();
            }
        }
        self.rebuild_sidebar();
    }

    /// Show only messages with attachments (in whatever mailbox is open), or all again.
    pub fn toggle_att_filter(&mut self) {
        let Some(m) = self.mail.as_mut() else { return };
        m.att_only = !m.att_only;
        let on = m.att_only;
        m.sel = 0;
        m.offset = 0;
        m.reader = None;
        m.preview_due = Some(Instant::now());
        self.reload_list(false);
        let title = self.scope_title();
        self.notify(if on { format!("Only messages with attachments in {title} — gA shows all") } else { format!("All messages in {title}") }, Level::Info);
    }

    pub fn set_scope(&mut self, s: Scope) {
        if let Some(m) = self.mail.as_mut() {
            m.scope = s;
            m.sel = 0;
            m.offset = 0;
            m.limit = PAGE;
            m.filter.clear();
            m.reader = None;
            m.preview_due = Some(Instant::now());
        }
        self.rebuild_sidebar();
        self.reload_list(false);
    }

    /// Rows the next action applies to: the focused message in the reader, or
    /// the whole conversation for a threaded list row.
    fn target_rows(&self, whole_thread: bool) -> Vec<MsgRow> {
        let Some(m) = self.mail.as_ref() else { return vec![] };
        if self.focus == Focus::Reader {
            if let Some(r) = &m.reader {
                if let Some(row) = r.rows.get(r.focus) {
                    return vec![row.clone()];
                }
            }
        }
        let Some(row) = m.rows.get(m.sel) else { return vec![] };
        if whole_thread && m.threads && row.thread_count > 1 {
            if let Ok(conv) = db::conversation(&m.conn, row.conversation, &self.trash_ids(), row.id) {
                // Only the conversation members that live in the current scope.
                let (w, args) = db::scope_sql(&m.scope, &m.boxes);
                let sql = format!("SELECT m.ROWID FROM messages m WHERE m.conversation_id = ? AND m.deleted = 0 AND {w}");
                let mut vals: Vec<rusqlite::types::Value> = vec![row.conversation.into()];
                vals.extend(args.into_iter().map(rusqlite::types::Value::from));
                let ids: HashSet<i64> = m
                    .conn
                    .prepare(&sql)
                    .and_then(|mut st| st.query_map(rusqlite::params_from_iter(vals.iter()), |r| r.get::<_, i64>(0)).map(|it| it.flatten().collect()))
                    .unwrap_or_default();
                let v: Vec<MsgRow> = conv.into_iter().filter(|c| ids.contains(&c.id)).collect();
                if !v.is_empty() {
                    return v;
                }
            }
        }
        vec![row.clone()]
    }

    /// Mailboxes whose messages are left out of a conversation view.
    fn trash_ids(&self) -> Vec<i64> {
        self.mail
            .as_ref()
            .map(|m| m.boxes.iter().filter(|b| matches!(b.role, Role::Trash | Role::Junk | Role::Drafts)).map(|b| b.id).collect())
            .unwrap_or_default()
    }

    /// Shared reply/addressing logic (also used by the CLI).
    pub fn ctx(&self) -> Option<crate::mail::reply::Ctx<'_>> {
        let m = self.mail.as_ref()?;
        Some(crate::mail::reply::Ctx { conn: &m.conn, boxes: &m.boxes, accounts: &m.accounts, cfg: &self.cfg })
    }

    fn msg_ref(&self, row: &MsgRow, prefer_inbox: bool) -> Option<MsgRef> {
        self.ctx()?.msg_ref(row, prefer_inbox)
    }

    fn ensure_accounts(&mut self) -> bool {
        if self.mail.as_ref().map(|m| m.accounts.is_empty()).unwrap_or(true) {
            self.notify("Still asking Mail.app for account names — try again in a second", Level::Warn);
            return false;
        }
        true
    }

    pub(crate) fn spawn_action<F>(&mut self, label: &str, f: F)
    where
        F: FnOnce() -> anyhow::Result<String> + Send + 'static,
    {
        self.busy += 1;
        let tx = self.tx.clone();
        let label = label.to_string();
        std::thread::spawn(move || {
            let result = f().map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppMsg::Action { label, result });
        });
        self.dirty = true;
    }

    fn remove_rows_optimistic(&mut self, ids: &[i64]) {
        let focus_reader = self.focus == Focus::Reader;
        let Some(m) = self.mail.as_mut() else { return };
        let now = Instant::now();
        for id in ids {
            m.pending_removed.insert(*id, now);
        }
        let set: HashSet<i64> = ids.iter().copied().collect();
        if let Some(r) = m.reader.as_mut() {
            r.rows.retain(|x| !set.contains(&x.id));
            if r.focus >= r.rows.len() {
                r.focus = r.rows.len().saturating_sub(1);
            }
        }
        let reader_empty = m.reader.as_ref().map(|r| r.rows.is_empty()).unwrap_or(true);
        let sel_row_gone = m.rows.get(m.sel).map(|r| set.contains(&r.id) || (reader_empty && focus_reader)).unwrap_or(false);
        if sel_row_gone || !focus_reader {
            let cur = m.rows.get(m.sel).map(|r| r.conversation);
            m.rows.retain(|r| !set.contains(&r.id));
            if reader_empty {
                if let Some(c) = cur {
                    m.rows.retain(|r| r.conversation != c || c == 0);
                }
            }
            if m.sel >= m.rows.len() {
                m.sel = m.rows.len().saturating_sub(1);
            }
            m.reader = None;
            m.preview_due = Some(Instant::now());
        }
        if focus_reader && m.reader.is_none() {
            self.focus = Focus::List;
        }
        self.dirty = true;
    }

    fn set_flags_optimistic(&mut self, ids: &[i64], read: Option<bool>, flagged: Option<bool>) {
        let Some(m) = self.mail.as_mut() else { return };
        let now = Instant::now();
        let set: HashSet<i64> = ids.iter().copied().collect();
        for id in ids {
            let e = m.pending_flags.entry(*id).or_insert((None, None, now));
            if read.is_some() {
                e.0 = read;
            }
            if flagged.is_some() {
                e.1 = flagged;
            }
            e.2 = now;
        }
        let apply = |r: &mut MsgRow| {
            if let Some(rd) = read {
                r.read = rd;
                r.thread_unread = !rd;
            }
            if let Some(f) = flagged {
                r.flagged = f;
            }
        };
        for r in m.rows.iter_mut() {
            if set.contains(&r.id) {
                apply(r);
            }
        }
        if let Some(rd) = m.reader.as_mut() {
            for r in rd.rows.iter_mut() {
                if set.contains(&r.id) {
                    apply(r);
                }
            }
            // The list row stands for the whole conversation: its dot follows
            // every message in it, not just the one it shows.
            if let Some(conv) = rd.rows.first().map(|r| r.conversation).filter(|c| *c != 0) {
                let any_unread = rd.rows.iter().any(|r| !r.read);
                for r in m.rows.iter_mut().filter(|r| r.conversation == conv) {
                    r.thread_unread = any_unread || !r.read;
                }
            }
        }
        self.dirty = true;
    }

    // -- mail actions ---------------------------------------------------------

    pub fn act_toggle_read(&mut self) {
        if !self.ensure_accounts() {
            return;
        }
        let mut rows = self.target_rows(true);
        if rows.is_empty() {
            return;
        }
        // Mail may keep several copies of a message (Gmail Inbox + All Mail,
        // Sent + Inbox): read state is shown from all of them, so set them all.
        if let Some(m) = self.mail.as_ref() {
            let extra: Vec<MsgRow> = rows.iter().flat_map(|r| db::copies(&m.conn, r.message_id)).collect();
            let mut seen = HashSet::new();
            rows.extend(extra);
            rows.retain(|r| seen.insert(r.id));
        }
        let make_read = rows.iter().any(|r| !r.read);
        self.push_undo(UndoOp::Read(rows.iter().map(|r| (r.clone(), r.read)).collect()));
        self.mark_read(&rows, make_read);
    }

    fn mark_read(&mut self, rows: &[MsgRow], read: bool) {
        self.mark_read_as(rows, read, if read { "Marked read" } else { "Marked unread" });
    }

    fn mark_read_as(&mut self, rows: &[MsgRow], read: bool, label: &str) {
        let refs: Vec<MsgRef> = rows.iter().filter_map(|r| self.msg_ref(r, false)).collect();
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        self.set_flags_optimistic(&ids, Some(read), None);
        if refs.is_empty() {
            return;
        }
        self.spawn_action(label, move || actions::set_read(&refs, read));
    }

    pub fn act_toggle_flag(&mut self) {
        if !self.ensure_accounts() {
            return;
        }
        let rows = self.target_rows(false);
        let Some(first) = rows.first() else { return };
        let f = !first.flagged;
        self.push_undo(UndoOp::Flag(rows.iter().map(|r| (r.clone(), r.flagged)).collect()));
        self.set_flag(&rows, f, if f { "Flagged" } else { "Unflagged" });
    }

    fn set_flag(&mut self, rows: &[MsgRow], f: bool, label: &str) {
        let refs: Vec<MsgRef> = rows.iter().filter_map(|r| self.msg_ref(r, false)).collect();
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        self.set_flags_optimistic(&ids, None, Some(f));
        self.spawn_action(label, move || actions::set_flag(&refs, f));
    }

    fn push_undo(&mut self, op: UndoOp) {
        self.undo.push(op);
        if self.undo.len() > 50 {
            self.undo.remove(0);
        }
    }

    /// What a move of `rows` to (account name, path) can be undone with.
    fn moved_items(&self, rows: &[MsgRow], to: &[(String, String)]) -> Vec<Moved> {
        let Some(m) = self.mail.as_ref() else { return vec![] };
        let mut out = Vec::new();
        for r in rows {
            let Some(mb) = self.mbox(r.mailbox) else { continue };
            // where it showed (the Inbox for a Gmail message in All Mail)
            let Some(from) = self.msg_ref(r, true) else { continue };
            let Some((acct, path)) = to.iter().find(|(a, _)| a.is_empty() || *a == from.account || to.len() == 1).cloned() else { continue };
            let dest = m.boxes.iter().find(|b| b.account == mb.account && b.path == path).or_else(|| m.boxes.iter().find(|b| b.path == path));
            let Some(dest) = dest else { continue };
            out.push(Moved { old_id: r.id, message_id: r.message_id, conversation: r.conversation, from: (from.account, from.mailbox), to: (acct, path, dest.id) });
        }
        out
    }

    /// `u`: take back the last delete, archive, move, flag or read change.
    pub fn undo_last(&mut self) {
        let Some(op) = self.undo.pop() else {
            return self.notify("Nothing to undo", Level::Info);
        };
        match op {
            UndoOp::Read(prev) => {
                for state in [true, false] {
                    let rows: Vec<MsgRow> = prev.iter().filter(|(_, s)| *s == state).map(|(r, _)| r.clone()).collect();
                    if !rows.is_empty() {
                        self.mark_read_as(&rows, state, "Undone: read / unread");
                    }
                }
            }
            UndoOp::Flag(prev) => {
                for state in [true, false] {
                    let rows: Vec<MsgRow> = prev.iter().filter(|(_, s)| *s == state).map(|(r, _)| r.clone()).collect();
                    if !rows.is_empty() {
                        self.set_flag(&rows, state, "Undone: flag");
                    }
                }
            }
            UndoOp::Moved { what, items } => {
                if let Some(m) = self.mail.as_mut() {
                    for it in &items {
                        m.pending_removed.remove(&it.old_id);
                    }
                    m.select_after = items.first().map(|it| (it.message_id, it.conversation, Instant::now()));
                }
                let n = items.len();
                let back = items.first().map(|i| i.from.1.rsplit('/').next().unwrap_or(&i.from.1).to_string()).unwrap_or_default();
                let label = format!("Undone: {what} — {n} message{} back in {back}", if n == 1 { "" } else { "s" });
                self.spawn_action(&label, move || {
                    // The move may still be under way (Mail files the copy in a
                    // moment): wait for each message to show up where it went.
                    let c = db::open()?;
                    let mut left = items;
                    let mut done = 0;
                    for _ in 0..80 {
                        let mut wait = Vec::new();
                        for it in left {
                            match db::moved_copy(&c, it.message_id, it.old_id, it.to.2) {
                                Some(id) => {
                                    let r = MsgRef { id, account: it.to.0.clone(), mailbox: it.to.1.clone() };
                                    actions::move_to(&[r], &it.from.0, &it.from.1)?;
                                    done += 1;
                                }
                                None => wait.push(it),
                            }
                        }
                        left = wait;
                        if left.is_empty() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    if done == 0 {
                        anyhow::bail!("couldn't find the message{} in {}", if left.len() == 1 { "" } else { "s" }, left[0].to.1);
                    }
                    Ok(done.to_string())
                });
            }
        }
        self.reload_list(false);
    }

    pub fn act_delete(&mut self) {
        if !self.ensure_accounts() {
            return;
        }
        let rows = self.target_rows(true);
        if rows.is_empty() {
            return;
        }
        let refs: Vec<MsgRef> = rows.iter().filter_map(|r| self.msg_ref(r, false)).collect();
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        // each account's Trash, for undo
        let trash: Vec<(String, String)> = rows
            .iter()
            .filter_map(|r| self.mbox(r.mailbox).map(|b| b.account.clone()))
            .filter_map(|a| self.special_box(&a, &[Role::Trash]))
            .collect();
        let items = self.moved_items(&rows, &trash);
        if !items.is_empty() {
            self.push_undo(UndoOp::Moved { what: "delete".into(), items });
        }
        self.remove_rows_optimistic(&ids);
        let n = refs.len();
        self.spawn_action(&format!("Deleted {n} message{} — u to undo", if n == 1 { "" } else { "s" }), move || actions::delete(&refs));
    }

    fn special_box(&self, account: &str, roles: &[Role]) -> Option<(String, String)> {
        let m = self.mail.as_ref()?;
        let acct_name = m.accounts.iter().find(|a| a.id == account).map(|a| a.name.clone())?;
        for role in roles {
            if let Some(b) = m.boxes.iter().find(|b| b.account == account && b.role == *role && !b.is_label()) {
                return Some((acct_name, b.path.clone()));
            }
        }
        None
    }

    pub fn act_archive(&mut self) {
        self.act_move_role(&[Role::Archive, Role::AllMail], "Archived", true);
    }

    pub fn act_junk(&mut self) {
        self.act_move_role(&[Role::Junk], "Moved to Junk", false);
    }

    fn act_move_role(&mut self, roles: &[Role], label: &str, prefer_inbox: bool) {
        if !self.ensure_accounts() {
            return;
        }
        let rows = self.target_rows(true);
        if rows.is_empty() {
            return;
        }
        // Group by account, since each account has its own archive folder.
        let mut jobs: Vec<(Vec<MsgRef>, String, String)> = Vec::new();
        let mut ids = Vec::new();
        for r in &rows {
            let Some(mb) = self.mbox(r.mailbox).cloned() else { continue };
            let Some((acct, path)) = self.special_box(&mb.account, roles) else {
                self.notify(format!("No {} mailbox for this account", label.to_lowercase()), Level::Warn);
                return;
            };
            if mb.path == path && !prefer_inbox {
                continue;
            }
            let Some(rf) = self.msg_ref(r, prefer_inbox) else { continue };
            if rf.mailbox == path {
                continue; // already there
            }
            ids.push(r.id);
            match jobs.iter_mut().find(|j| j.1 == acct && j.2 == path) {
                Some(j) => j.0.push(rf),
                None => jobs.push((vec![rf], acct, path)),
            }
        }
        if jobs.is_empty() {
            self.notify("Nothing to move", Level::Info);
            return;
        }
        let moved: Vec<MsgRow> = rows.iter().filter(|r| ids.contains(&r.id)).cloned().collect();
        let dests: Vec<(String, String)> = jobs.iter().map(|j| (j.1.clone(), j.2.clone())).collect();
        let items = self.moved_items(&moved, &dests);
        if !items.is_empty() {
            let what = if label == "Archived" { "archive" } else { "move to Junk" };
            self.push_undo(UndoOp::Moved { what: what.into(), items });
        }
        self.remove_rows_optimistic(&ids);
        let label = format!("{label} — u to undo");
        self.spawn_action(&label, move || {
            let mut n = 0;
            for (refs, acct, path) in jobs {
                actions::move_to(&refs, &acct, &path)?;
                n += refs.len();
            }
            Ok(n.to_string())
        });
    }

    pub fn open_move_picker(&mut self) {
        let Some(row) = self.target_rows(false).into_iter().next() else { return };
        let Some(mb) = self.mbox(row.mailbox).cloned() else { return };
        let Some(m) = self.mail.as_ref() else { return };
        let acct_name = self.account_name(&mb.account);
        let items = m
            .boxes
            .iter()
            .filter(|b| b.account == mb.account && b.id != mb.id && !b.path.starts_with("__"))
            .map(|b| PickItem {
                label: b.name.clone(),
                detail: acct_name.clone(),
                icon: self.icons.get("folder"),
                value: PickValue::MoveTo(if b.scheme == "local" { String::new() } else { acct_name.clone() }, b.path.clone()),
                checked: None,
            })
            .collect();
        self.popup = Popup::Picker(Picker { title: "Move to".into(), items, query: String::new(), sel: 0, sticky: false });
    }

    fn do_move(&mut self, account: String, path: String) {
        if !self.ensure_accounts() {
            return;
        }
        let rows = self.target_rows(true);
        let refs: Vec<MsgRef> = rows.iter().filter_map(|r| self.msg_ref(r, true)).collect();
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        let items = self.moved_items(&rows, &[(account.clone(), path.clone())]);
        if !items.is_empty() {
            self.push_undo(UndoOp::Moved { what: "move".into(), items });
        }
        self.remove_rows_optimistic(&ids);
        let label = format!("Moved to {} — u to undo", path.rsplit('/').next().unwrap_or(&path));
        self.spawn_action(&label, move || actions::move_to(&refs, &account, &path));
    }

    pub fn open_in_mail(&mut self) {
        let Some(row) = self.target_rows(false).into_iter().next() else { return };
        let mid = self.mail.as_ref().and_then(|m| db::message_id_header(&m.conn, row.id)).or_else(|| {
            self.mail.as_ref().and_then(|m| m.bodies.get(&row.id).cloned().flatten()).map(|p| p.message_id)
        });
        match mid {
            Some(id) if !id.is_empty() => {
                let _ = actions::open_in_mail(&id);
                self.notify("Opened in Mail.app", Level::Info);
            }
            _ => self.notify("No Message-ID for this message", Level::Warn),
        }
    }

    pub fn open_html(&mut self) {
        let Some(row) = self.target_rows(false).into_iter().next() else { return };
        let Some(p) = self.load_body_sync(&row) else {
            self.notify("Message body not available", Level::Warn);
            return;
        };
        let html = p.html.clone().unwrap_or_else(|| format!("<pre>{}</pre>", p.text.clone().unwrap_or_default().replace('<', "&lt;")));
        let path = crate::config::cache_dir().join(format!("message-{}.html", row.id));
        let doc = format!("<!doctype html><meta charset=\"utf-8\"><title>{}</title>{}", p.subject.replace('<', "&lt;"), html);
        if std::fs::write(&path, doc).is_ok() {
            let _ = actions::open_path(&path);
            self.notify("Opened HTML in your browser", Level::Info);
        }
    }

    /// Open a link from a message: web links in the browser, mail links as
    /// a new draft in termpost.
    pub fn open_link(&mut self, url: &str) {
        let u = url.trim();
        if let Some((id, idx)) = attachment_ref(u) {
            return self.open_attachment(id, idx);
        }
        if u.len() > 7 && u[..7].eq_ignore_ascii_case("mailto:") {
            let addr = util::percent_decode(u[7..].split('?').next().unwrap_or(""), false);
            return self.compose_new(&addr);
        }
        let lower = u.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return self.notify("Only web and mail links can be opened", Level::Warn);
        }
        if crate::demo::active() {
            return self.notify(format!("Would open {}", util::link_display(u)), Level::Info);
        }
        match std::process::Command::new("open").arg(u).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
            Ok(_) => self.notify(format!("Opened {}", util::trunc(&util::link_display(u), 70)), Level::Info),
            Err(e) => self.notify(format!("Can't open the link: {e}"), Level::Error),
        }
    }

    fn reader_mut(&mut self) -> Option<&mut Reader> {
        self.mail.as_mut().and_then(|m| m.reader.as_mut())
    }

    fn selected_link(&self) -> Option<String> {
        let r = self.mail.as_ref()?.reader.as_ref()?;
        r.links.get(r.link_sel?).map(|l| l.0.clone())
    }

    /// Tab / S-Tab in the reader: choose the next or previous link.
    fn link_step(&mut self, d: i64) {
        let Some(r) = self.reader_mut() else { return };
        let n = r.links.len();
        if n == 0 {
            return self.notify("No links in this conversation", Level::Info);
        }
        let next = match r.link_sel {
            // start from the first link on screen
            None => match r.hits.iter().min_by_key(|h| (h.2, h.0)) {
                Some(h) if d > 0 => h.3,
                _ if d > 0 => 0,
                _ => r.hits.iter().max_by_key(|h| (h.2, h.0)).map(|h| h.3).unwrap_or(n - 1),
            },
            Some(i) => (i as i64 + d).rem_euclid(n as i64) as usize,
        };
        r.link_sel = Some(next);
        r.link_follow = true;
        r.want_att = false;
        let url = r.links[next].0.clone();
        if attachment_ref(&url).is_some() {
            return self.att_notify();
        }
        self.notify(format!("{}/{}  {}   ⏎ open · Y copy · gl all links", next + 1, n, util::trunc(&util::link_display(&url), 80)), Level::Info);
    }

    /// `]a` / `[a`: choose the next or previous attachment (links skipped).
    fn att_step(&mut self, d: i64) {
        let Some(r) = self.reader_mut() else { return };
        let atts: Vec<usize> = r.links.iter().enumerate().filter(|(_, (u, _))| attachment_ref(u).is_some()).map(|(i, _)| i).collect();
        if atts.is_empty() {
            return self.notify("No attachments here (A lists the conversation's)", Level::Info);
        }
        let k = match r.link_sel.and_then(|s| atts.iter().position(|&i| i == s)) {
            Some(k) => (k as i64 + d).rem_euclid(atts.len() as i64) as usize,
            None if d > 0 => 0,
            None => atts.len() - 1,
        };
        r.link_sel = Some(atts[k]);
        r.link_follow = true;
        r.want_att = false;
        self.att_notify();
    }

    /// "Attachment 2/3  report.pdf  ⏎ open · D save" for the chosen attachment.
    pub fn att_notify(&mut self) {
        let Some(r) = self.mail.as_ref().and_then(|m| m.reader.as_ref()) else { return };
        let Some(sel) = r.link_sel else { return };
        let atts: Vec<usize> = r.links.iter().enumerate().filter(|(_, (u, _))| attachment_ref(u).is_some()).map(|(i, _)| i).collect();
        let Some(k) = atts.iter().position(|&i| i == sel) else { return };
        let name = util::trunc(&r.links[sel].1, 60);
        let ic = self.icons.get("attach");
        self.notify(format!("Attachment {}/{}  {ic} {name}   ⏎ open · D save to Downloads · ]a next", k + 1, atts.len()), Level::Info);
    }

    /// Whether the reader's chosen link is an attachment.
    pub fn attachment_chosen(&self) -> bool {
        self.selected_link().as_deref().and_then(attachment_ref).is_some()
    }

    fn copy_link(&mut self) {
        let Some(u) = self.selected_link().filter(|u| attachment_ref(u).is_none()) else {
            return self.notify("Choose a link first: Tab moves between links", Level::Info);
        };
        let ok = util::copy_to_clipboard(&u);
        if ok {
            self.notify(format!("Copied {}", util::trunc(&util::link_display(&u), 70)), Level::Ok);
        }
    }

    /// `gl`: every link in the open conversation, to pick one.
    fn open_link_picker(&mut self) {
        let Some(r) = self.mail.as_ref().and_then(|m| m.reader.as_ref()) else {
            return self.notify("Open a message first", Level::Info);
        };
        if r.links.iter().all(|(u, _)| attachment_ref(u).is_some()) {
            return self.notify("No links in this conversation", Level::Info);
        }
        let icon = self.icons.get("link");
        let sel = r.link_sel.and_then(|g| r.links.get(g)).filter(|(u, _)| attachment_ref(u).is_none()).and_then(|(u, _)| r.links.iter().filter(|(x, _)| attachment_ref(x).is_none()).position(|(x, _)| x == u));
        let items = r
            .links
            .iter()
            .filter(|(u, _)| attachment_ref(u).is_none())
            .map(|(u, text)| {
                let shown = util::link_display(u);
                PickItem {
                    label: if text.trim().is_empty() { shown.clone() } else { text.clone() },
                    detail: shown,
                    icon,
                    value: PickValue::Link(u.clone()),
                    checked: None,
                }
            })
            .collect();
        self.popup = Popup::Picker(Picker { title: "Open link".into(), items, query: String::new(), sel: sel.unwrap_or(0), sticky: false });
    }

    /// Attachments of the open conversation (or the selected message):
    /// (message id, attachment, sender, date), in reading order.
    fn conversation_attachments(&mut self) -> Vec<(i64, msg::Attachment, String, i64)> {
        let rows: Vec<MsgRow> = match self.mail.as_ref().and_then(|m| m.reader.as_ref()) {
            Some(r) if self.focus == Focus::Reader || self.target_rows(false).first().map(|t| r.rows.iter().any(|x| x.id == t.id)).unwrap_or(false) => r.rows.clone(),
            _ => self.target_rows(false).into_iter().take(1).collect(),
        };
        let mut out = Vec::new();
        for row in rows {
            if let Some(p) = self.load_body_sync(&row) {
                for a in p.attachments {
                    out.push((row.id, a, row.from_display().to_string(), row.date));
                }
            }
        }
        out
    }

    /// `A`: the conversation's attachments; ⏎ opens one, ^S saves it.
    pub fn open_attachments(&mut self) {
        let atts = self.conversation_attachments();
        if atts.is_empty() {
            return self.notify("No attachments", Level::Info);
        }
        let icon = self.icons.get("attach");
        let mut items: Vec<PickItem> = atts
            .iter()
            .map(|(id, a, who, date)| PickItem {
                label: a.name.clone(),
                detail: format!("{} · {} · {}", util::att_size(a.size), util::trunc(who, 24), util::list_date(*date)),
                icon,
                value: PickValue::Attachment(*id, a.index),
                checked: None,
            })
            .collect();
        if atts.len() > 1 {
            items.push(PickItem {
                label: format!("Save all {} to Downloads", atts.len()),
                detail: util::home_short(&msg::downloads_dir(&self.cfg)),
                icon: self.icons.get("download"),
                value: PickValue::SaveAttachments(atts.iter().map(|(id, a, ..)| (*id, a.index)).collect()),
                checked: None,
            });
        }
        self.popup = Popup::Picker(Picker { title: "Attachments  ⏎ open · ^S save to Downloads".into(), items, query: String::new(), sel: 0, sticky: false });
    }

    fn attachment(&mut self, id: i64, idx: usize) -> Option<(msg::Attachment, db::Mailbox)> {
        let m = self.mail.as_ref()?;
        let row = db::load_row(&m.conn, id).ok()?;
        let p = self.load_body_sync(&row)?;
        let att = p.attachments.into_iter().find(|a| a.index == idx)?;
        let mb = self.mbox(row.mailbox).cloned()?;
        Some((att, mb))
    }

    fn open_attachment(&mut self, id: i64, idx: usize) {
        let Some((att, mb)) = self.attachment(id, idx) else { return };
        if crate::demo::active() {
            return self.notify(format!("Would open {}", att.name), Level::Info);
        }
        match msg::materialize_attachment(id, &mb, &att) {
            Some(path) => {
                let _ = actions::open_path(&path);
                self.notify(format!("Opened {}", att.name), Level::Info);
            }
            // not downloaded yet: Mail fetches it in the background
            None => {
                let Some(r) = self.mail_ref(id) else { return };
                let dir = crate::config::cache_dir().join("attachments").join(id.to_string());
                let name = att.name.clone();
                self.notify(format!("Downloading {name}…"), Level::Info);
                self.spawn_action(&format!("Opened {name}"), move || {
                    std::fs::create_dir_all(&dir)?;
                    let dest = msg::free_path(&dir, &name, None);
                    actions::save_attachment_via_mail(&r, &name, &dest)?;
                    actions::open_path(&dest)?;
                    Ok(String::new())
                });
            }
        }
    }

    fn mail_ref(&mut self, id: i64) -> Option<MsgRef> {
        if !self.ensure_accounts() {
            return None;
        }
        let row = db::load_row(&self.mail.as_ref()?.conn, id).ok()?;
        let r = self.msg_ref(&row, false);
        if r.is_none() {
            self.notify("Can't find that message in Mail.app", Level::Error);
        }
        r
    }

    /// Save attachments to the downloads folder and say where they went.
    fn save_attachments(&mut self, which: &[(i64, usize)]) {
        let dir = msg::downloads_dir(&self.cfg);
        let (mut saved, mut failed): (Vec<PathBuf>, Vec<String>) = (vec![], vec![]);
        // attachments Mail hasn't downloaded: it fetches them in the background
        let mut fetch: Vec<(MsgRef, String)> = vec![];
        for &(id, idx) in which {
            let Some((att, mb)) = self.attachment(id, idx) else { continue };
            if msg::materialize_attachment(id, &mb, &att).is_none() && !crate::demo::active() {
                match self.mail_ref(id) {
                    Some(r) => fetch.push((r, att.name.clone())),
                    None => return,
                }
                continue;
            }
            match msg::save_attachment(id, &mb, &att, &dir) {
                Ok(p) => saved.push(p),
                Err(e) => failed.push(format!("{e:#}")),
            }
        }
        let place = util::home_short(&dir);
        if !fetch.is_empty() {
            let n = fetch.len() + saved.len();
            let label = if n == 1 { format!("Saved {} to {place}", fetch[0].1) } else { format!("Saved {n} attachments to {place}") };
            let dir = dir.clone();
            self.notify(format!("Downloading {} from the server…", if fetch.len() == 1 { fetch[0].1.clone() } else { format!("{} attachments", fetch.len()) }), Level::Info);
            return self.spawn_action(&label, move || {
                std::fs::create_dir_all(&dir)?;
                for (r, name) in fetch {
                    let dest = msg::free_path(&dir, &name, None);
                    actions::save_attachment_via_mail(&r, &name, &dest)?;
                }
                Ok(String::new())
            });
        }
        match (saved.as_slice(), failed.first()) {
            ([], Some(e)) => self.notify(e.clone(), Level::Warn),
            ([], None) => self.notify("No attachments", Level::Info),
            ([one], None) => self.notify(format!("Saved {} to {place}", one.file_name().unwrap_or_default().to_string_lossy()), Level::Ok),
            (many, None) => self.notify(format!("Saved {} attachments to {place}", many.len()), Level::Ok),
            (some, Some(e)) => self.notify(format!("Saved {} to {place}; {} not: {e}", some.len(), failed.len()), Level::Warn),
        }
    }

    /// `D`: save the chosen attachment, or every attachment in the conversation.
    fn save_attachments_key(&mut self) {
        if let Some((id, idx)) = self.selected_link().as_deref().and_then(attachment_ref) {
            return self.save_attachments(&[(id, idx)]);
        }
        let all: Vec<(i64, usize)> = self.conversation_attachments().iter().map(|(id, a, ..)| (*id, a.index)).collect();
        self.save_attachments(&all);
    }

    pub fn check_mail(&mut self) {
        self.spawn_action("Checked for new mail", actions::check_mail);
    }

    // -- bodies ------------------------------------------------------------------

    fn load_body_sync(&mut self, row: &MsgRow) -> Option<Parsed> {
        if let Some(Some(p)) = self.mail.as_ref()?.bodies.get(&row.id) {
            return Some(p.clone());
        }
        let mb = self.mbox(row.mailbox)?.clone();
        let p = msg::load(row.id, &mb);
        self.mail.as_mut()?.bodies.insert(row.id, p.clone());
        p
    }

    fn request_bodies(&mut self, rows: &[MsgRow]) {
        let todo: Vec<(i64, Mailbox)> = {
            let Some(m) = self.mail.as_ref() else { return };
            rows.iter()
                .filter(|r| !m.bodies.contains_key(&r.id) && !m.loading.contains(&r.id))
                .filter_map(|r| m.box_idx.get(&r.mailbox).map(|&i| (r.id, m.boxes[i].clone())))
                .collect()
        };
        if todo.is_empty() {
            return;
        }
        let m = self.mail.as_mut().unwrap();
        for (id, _) in &todo {
            m.loading.insert(*id);
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for (id, mb) in todo {
                let parsed = msg::load(id, &mb);
                if tx.send(AppMsg::Body { id, parsed }).is_err() {
                    break;
                }
            }
        });
    }

    /// Open (or refresh) the conversation for the selected row in the reader.
    pub fn open_reader(&mut self) {
        let trash = self.trash_ids();
        let Some(m) = self.mail.as_mut() else { return };
        let Some(row) = m.rows.get(m.sel).cloned() else {
            m.reader = None;
            return;
        };
        let mut rows = if m.threads && row.conversation != 0 {
            db::conversation(&m.conn, row.conversation, &trash, row.id).unwrap_or_default()
        } else {
            vec![]
        };
        if rows.is_empty() {
            rows = vec![row.clone()];
        }
        if let Some(old) = &m.reader {
            if old.rows.first().map(|r| r.conversation) == rows.first().map(|r| r.conversation) && old.rows.len() == rows.len() {
                return;
            }
        }
        let focus = rows.iter().position(|r| r.id == row.id).unwrap_or(0);
        m.reader = Some(Reader {
            rows: rows.clone(),
            focus,
            scroll: 0,
            unfolded: HashSet::new(),
            card_offsets: vec![],
            total_lines: 0,
            height: 20,
            follow_focus: focus != 0,
            links: vec![],
            link_sel: None,
            link_follow: false,
            want_att: false,
            hits: vec![],
            saves: vec![],
            plain: vec![],
            origin: (0, 0),
            sel: None,
            press: None,
            flash: None,
        });
        // all of them (newest first, so the top card appears at once): the
        // attachment list and links span the whole conversation
        self.request_bodies(&rows);
        self.dirty = true;
    }

    // -- compose --------------------------------------------------------------

    fn from_for_account(&self, uuid: Option<&str>) -> String {
        self.ctx().map(|c| c.from_for_account(uuid)).unwrap_or_default()
    }

    fn signature_for(&self, from: &str) -> Option<String> {
        self.ctx().and_then(|c| c.signature_for(from))
    }

    fn current_account(&self) -> Option<String> {
        let m = self.mail.as_ref()?;
        if let Scope::Mailbox(id) = m.scope {
            return self.mbox(id).map(|b| b.account.clone());
        }
        None
    }

    /// Write ~/.cache/termpost/addresses.txt for <C-x><C-k> completion in the editor.
    fn refresh_address_book(&self) {
        let p = crate::config::cache_dir().join("addresses.txt");
        let fresh = std::fs::metadata(&p).and_then(|m| m.modified()).map(|t| t.elapsed().map(|e| e.as_secs() < 86400).unwrap_or(false)).unwrap_or(false);
        if fresh {
            return;
        }
        if let Some(m) = self.mail.as_ref() {
            let list: Vec<String> = db::address_book(&m.conn).into_iter().map(|(a, _)| a).collect();
            let _ = std::fs::write(&p, list.join("\n"));
        }
    }

    pub fn compose_new(&mut self, to: &str) {
        self.refresh_address_book();
        let from = self.from_for_account(self.current_account().as_deref());
        let mut t = Template::new("new", from);
        t.to = compose::parse_list(to);
        t.signature = self.signature_for(&t.from);
        match compose::write_draft(t) {
            Ok(d) => self.open_editor(EditorJob::Mail(d)),
            Err(e) => self.notify(format!("{e:#}"), Level::Error),
        }
    }

    /// kind: "reply" | "replyall" | "forward"
    pub fn compose_reply(&mut self, kind: &str) {
        if !self.ensure_accounts() {
            return;
        }
        self.refresh_address_book();
        let Some(row) = self.target_rows(false).into_iter().next() else { return };
        let parsed = self.load_body_sync(&row).unwrap_or_default();
        let prepared = match self.ctx().map(|c| c.prepare(&row, &parsed, kind)) {
            Some(Ok(p)) => p,
            Some(Err(e)) => return self.notify(format!("{e:#}"), Level::Error),
            None => return,
        };
        let mut t = Template::new(kind, prepared.from);
        t.meta = prepared.meta;
        t.to = prepared.to;
        t.cc = prepared.cc;
        t.subject = prepared.subject;
        t.body = prepared.quoted;
        t.signature = self.signature_for(&t.from);
        match compose::write_draft(t) {
            Ok(mut d) => {
                if kind == "forward" {
                    d.cursor_line = 2;
                }
                self.open_editor(EditorJob::Mail(d));
            }
            Err(e) => self.notify(format!("{e:#}"), Level::Error),
        }
    }

    /// Switch colour scheme; `save` also writes it to config.toml.
    pub fn set_theme(&mut self, name: &str, save: bool) {
        let Some(canon) = crate::theme::canonical(name) else {
            self.notify(format!("Unknown theme '{name}' — :theme opens the list"), Level::Warn);
            return;
        };
        if let Some(t) = Theme::lookup(canon, self.cfg.transparent) {
            self.theme = t;
            self.cfg.theme = canon.to_string();
            self.dirty = true;
        }
        if save {
            match crate::config::set_key("theme", &format!("\"{canon}\"")) {
                Ok(_) => self.notify(format!("Theme: {canon} (saved)"), Level::Ok),
                Err(e) => self.notify(format!("Theme: {canon} (not saved: {e})"), Level::Warn),
            }
        }
    }

    pub fn open_theme_picker(&mut self) {
        let current = self.cfg.theme.clone();
        let items: Vec<PickItem> = crate::theme::THEMES
            .iter()
            .map(|(name, desc)| PickItem {
                label: name.to_string(),
                detail: desc.to_string(),
                icon: self.icons.get("theme"),
                value: PickValue::Theme(name.to_string()),
                checked: None,
            })
            .collect();
        let sel = crate::theme::THEMES.iter().position(|t| Some(t.0) == crate::theme::canonical(&current)).unwrap_or(0);
        self.theme_before = Some(current);
        self.popup = Popup::Picker(Picker { title: "Theme (live preview)".into(), items, query: String::new(), sel, sticky: false });
    }

    /// While the theme picker is open, show the highlighted theme.
    fn preview_theme(&mut self) {
        if self.theme_before.is_none() {
            return;
        }
        let Popup::Picker(p) = &self.popup else {
            return;
        };
        let name = p.filtered().get(p.sel).and_then(|&i| match &p.items[i].value {
            PickValue::Theme(n) => Some(n.clone()),
            _ => None,
        });
        if let Some(n) = name {
            if n != self.cfg.theme {
                self.set_theme(&n, false);
            }
        }
    }

    pub fn open_drafts_picker(&mut self) {
        let mail = self.mail.as_ref().map(|m| compose::MailDrafts::load(&m.conn, &m.boxes));
        let mut items: Vec<PickItem> = compose::list_drafts()
            .into_iter()
            .map(|(p, subj, to, _)| {
                let st = mail.as_ref().zip(compose::load_meta(&p)).map(|(md, meta)| md.state(&meta, &p, &subj)).unwrap_or(compose::CopyState::Local);
                let detail = match st {
                    compose::CopyState::Local => format!("termpost · {to}"),
                    compose::CopyState::Live => format!("termpost (copy of a Mail draft) · {to}"),
                    compose::CopyState::Replaced(_) => format!("⚠ out of date: replaced in Mail · {to}"),
                    compose::CopyState::Sent(_) => format!("⚠ out of date: already sent · {to}"),
                    compose::CopyState::Gone => format!("⚠ out of date: its Mail draft is gone · {to}"),
                };
                PickItem {
                    label: if subj.is_empty() { "(no subject)".into() } else { subj },
                    detail,
                    icon: self.icons.get("drafts"),
                    value: PickValue::Draft(p),
                    checked: None,
                }
            })
            .collect();
        if let Some(m) = self.mail.as_ref() {
            for r in db::load_messages(&m.conn, &Scope::AllDrafts, &m.boxes, "", 100).unwrap_or_default() {
                let acct = self.mbox(r.mailbox).map(|b| self.account_name(&b.account)).unwrap_or_default();
                items.push(PickItem {
                    label: if r.subject.is_empty() { "(no subject)".into() } else { r.subject.clone() },
                    detail: format!("Mail · {acct} · {}", util::list_date(r.date)),
                    icon: self.icons.get("mail"),
                    value: PickValue::MailDraft(r.id),
                    checked: None,
                });
            }
        }
        if items.is_empty() {
            self.notify("No drafts", Level::Info);
            return;
        }
        self.popup = Popup::Picker(Picker { title: "Drafts — termpost and Mail.app".into(), items, query: String::new(), sel: 0, sticky: false });
    }

    /// The selected message, if it lives in a Drafts mailbox.
    pub fn draft_under_cursor(&self) -> Option<MsgRow> {
        let m = self.mail.as_ref()?;
        let row = if self.focus == Focus::Reader {
            m.reader.as_ref().and_then(|r| r.rows.get(r.focus)).cloned()
        } else {
            m.rows.get(m.sel).cloned()
        }?;
        (self.mbox(row.mailbox)?.role == Role::Drafts).then_some(row)
    }

    /// The event the calendar's cursor is on (the agenda's selection in Agenda).
    pub fn cal_current_event(&self) -> Option<Event> {
        if self.cal.view == CalView::Agenda {
            self.agenda_list().get(self.cal.agenda_sel).map(|x| x.1.clone())
        } else {
            self.selected_event().cloned()
        }
    }

    /// Opens the event's video meeting (in its app when installed). false if it has none.
    fn join_meeting(&mut self, e: &Event) -> bool {
        let Some(m) = e.meeting.clone() else { return false };
        match cal::meeting::join(&m, self.cfg.meetings_in_app) {
            Ok(msg) => self.notify(format!("{msg} · {}", e.title), Level::Info),
            Err(err) => self.notify(format!("Can't open the meeting: {err}"), Level::Error),
        }
        true
    }

    /// Joins the event's meeting, or opens its first link. false if it has neither.
    fn open_event_link(&mut self, e: &Event) -> bool {
        if self.join_meeting(e) {
            return true;
        }
        let url = if !e.url.is_empty() { Some(e.url.clone()) } else { find_url(&format!("{} {}", e.location, e.notes)) };
        match url {
            Some(u) => {
                self.open_link(&u);
                true
            }
            None => false,
        }
    }

    /// `<Space>j`: the meeting on now, or starting within 15 minutes.
    fn join_now(&mut self) {
        let now = Local::now().timestamp();
        let ok = |e: &&Event| e.meeting.is_some() && !e.all_day && !self.cal.hidden.contains(&e.cal) && e.my_status() != Some("declined");
        let cur = self.cal.events.iter().filter(ok).filter(|e| e.start_ts() - 15 * 60 <= now && e.end_ts() > now).max_by(|a, b| a.start.partial_cmp(&b.start).unwrap()).cloned();
        if let Some(e) = cur {
            self.join_meeting(&e);
            return;
        }
        if self.cal.granted != Some(true) {
            return self.notify("Calendar isn't available, so there is no meeting to join", Level::Warn);
        }
        let (lo, hi) = self.cal.loaded;
        if now < lo || now >= hi {
            return self.notify("Today's events aren't loaded: press t in the calendar, then <Space>j", Level::Info);
        }
        let next = self.cal.events.iter().filter(ok).filter(|e| e.start_ts() > now).min_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
        let msg = match next {
            Some(e) if util::local(e.start_ts()).date_naive() == Local::now().date_naive() => {
                format!("No meeting now · next: {} at {} (<Space>j works from 15 min before)", e.title, util::short_time(e.start_ts()))
            }
            _ => "No meeting with a video link now or later today".into(),
        };
        self.notify(msg, Level::Info)
    }

    fn quit_hint(&mut self) {
        self.notify("To quit termpost: <Space>qq (or :q)", Level::Info);
    }

    /// `S` on a Mail.app draft: ask to send it as it is, without the editor.
    /// The send popup shows its recipients, subject and first lines; `e` there
    /// still opens it for editing.
    fn send_mail_draft(&mut self, row: MsgRow) {
        if !self.ensure_accounts() {
            return;
        }
        let sigs = actions::mail_signatures();
        let has_copy = Self::postponed_copy_of(row.id).is_some();
        match self.ctx().map(|c| c.import_mail_draft(&row, &sigs)) {
            Some(Ok(t)) => match compose::write_draft(t) {
                Ok(mut d) => {
                    if has_copy {
                        d.stale = Some("You have a postponed copy of this draft with edits made in termpost (<Space>d); this sends Mail's version without them".into());
                    }
                    self.popup = Popup::Confirm(Confirm::Send(d))
                }
                Err(e) => self.notify(format!("{e:#}"), Level::Error),
            },
            Some(Err(e)) => self.notify(format!("Can't open draft: {e:#}"), Level::Error),
            None => {}
        }
    }

    /// Why a termpost copy of a Mail draft is out of date (None if it isn't one, or isn't).
    fn draft_stale(&self, d: &compose::Draft) -> Option<String> {
        d.meta.mail_draft.as_ref()?;
        let m = self.mail.as_ref()?;
        let subj = compose::parse_draft(d).map(|o| o.subject).unwrap_or_default();
        let st = compose::MailDrafts::load(&m.conn, &m.boxes).state(&d.meta, &d.path, &subj);
        if !st.stale() {
            return None;
        }
        let mut why = format!("Out of date: {}", st.why());
        if let compose::CopyState::Replaced(n) = st {
            if let Some((to, cc)) = self.draft_recipients(n) {
                why.push_str(&format!(". The newer one goes To {}", to.join(", ")));
                if !cc.is_empty() {
                    why.push_str(&format!(" · Cc {}", cc.join(", ")));
                }
            }
        }
        Some(why)
    }

    /// A Mail draft's To and Cc addresses (from its own headers: Mail's index files Cc under To).
    fn draft_recipients(&self, id: i64) -> Option<(Vec<String>, Vec<String>)> {
        let m = self.mail.as_ref()?;
        let row = db::load_row(&m.conn, id).ok()?;
        let mb = self.mbox(row.mailbox)?;
        let (to, cc) = match msg::load(id, mb).filter(|p| !p.to.is_empty() || !p.cc.is_empty()) {
            Some(p) => (p.to, p.cc),
            None => {
                let rc = db::recipients(&m.conn, id).ok()?;
                (rc.to, rc.cc)
            }
        };
        Some((to.into_iter().map(|x| x.1).collect(), cc.into_iter().map(|x| x.1).collect()))
    }

    /// Opens a postponed draft, saying first if it's out of date.
    fn open_postponed(&mut self, p: &std::path::Path) {
        match compose::load_draft(p) {
            Ok(d) => {
                if let Some(why) = self.draft_stale(&d) {
                    self.notify(format!("⚠ {why}"), Level::Warn);
                }
                self.open_editor(EditorJob::Mail(d))
            }
            Err(e) => self.notify(format!("{e:#}"), Level::Error),
        }
    }

    /// A postponed termpost copy of Mail draft `id`.
    fn postponed_copy_of(id: i64) -> Option<PathBuf> {
        compose::list_drafts().into_iter().map(|x| x.0).find(|p| compose::load_meta(p).and_then(|m| m.mail_draft).is_some_and(|d| d.id == id))
    }

    /// Copy a Mail.app draft into a termpost draft and open it in the editor
    /// (or the copy postponed earlier). When it is sent, the Mail.app draft is deleted.
    pub fn resume_mail_draft(&mut self, row: MsgRow) {
        if !self.ensure_accounts() {
            return;
        }
        // already being written here (postponed): continue that copy, with its edits
        if let Some(p) = Self::postponed_copy_of(row.id) {
            self.notify("Continuing your postponed copy of this draft", Level::Info);
            return self.open_postponed(&p);
        }
        self.refresh_address_book();
        let sigs = actions::mail_signatures();
        match self.ctx().map(|c| c.import_mail_draft(&row, &sigs)) {
            Some(Ok(t)) => match compose::write_draft(t) {
                Ok(d) => self.open_editor(EditorJob::Mail(d)),
                Err(e) => self.notify(format!("{e:#}"), Level::Error),
            },
            Some(Err(e)) => self.notify(format!("Can't open draft: {e:#}"), Level::Error),
            None => {}
        }
    }

    pub fn editor_done(&mut self, job: EditorJob, ok: bool) {
        self.dirty = true;
        match job {
            EditorJob::Mail(d) => {
                if !ok {
                    self.notify("Editor exited with an error — draft kept", Level::Warn);
                    return;
                }
                if d.fresh && compose::unchanged(&d) && d.meta.kind == "new" && d.meta.mail_draft.is_none() {
                    compose::discard(&d.path);
                    self.notify("Draft discarded (no changes)", Level::Info);
                    return;
                }
                let mut d = d;
                d.stale = self.draft_stale(&d);
                d.stale_ok = false;
                self.popup = Popup::Confirm(Confirm::Send(d));
            }
            EditorJob::Event(d) => {
                if !ok || cal::template::unchanged(&d) && d.editing.is_some() {
                    self.notify("Event unchanged", Level::Info);
                    let _ = std::fs::remove_file(&d.path);
                    return;
                }
                match cal::template::parse(&d, &self.cal.calendars) {
                    Ok(fields) => {
                        if let Some(c) = self.cal.client.as_mut() {
                            match &d.editing {
                                Some(ev) => c.update(ev, fields, false),
                                None => c.create(fields),
                            }
                            self.busy += 1;
                        }
                        let _ = std::fs::remove_file(&d.path);
                    }
                    Err(e) => {
                        self.notify(format!("Event not saved: {e} (file kept at {})", d.path.display()), Level::Error);
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Compose pane

    /// Open a draft for writing: in the compose pane, or the external editor.
    pub fn open_editor(&mut self, job: EditorJob) {
        if !self.cfg.inline_editor {
            self.editor_job = Some(job);
            return;
        }
        if let Some(c) = &self.composer {
            if c.ed.modified() || c.job.path() == job.path() {
                self.focus = Focus::Compose;
                if c.job.path() != job.path() {
                    self.notify("Finish the open draft first: :w saves it, :wq sends, :q! closes", Level::Warn);
                    discard_unused(job);
                }
                return;
            }
            self.close_composer(false);
        }
        let text = compose::read_text(job.path()).unwrap_or_default();
        let mut ed = Editor::new(&text);
        let insert = match &job {
            EditorJob::Mail(d) => {
                ed.set_cursor(d.cursor_line.saturating_sub(1), usize::MAX);
                let addrs = self.completion_addresses();
                for k in ["to", "cc", "bcc"] {
                    ed.completers.insert(k.into(), Completer { items: addrs.clone(), list: true, paths: false });
                }
                let froms: Vec<String> = self
                    .mail
                    .as_ref()
                    .map(|m| m.accounts.iter().flat_map(|a| a.emails.iter().map(|e| compose::fmt_addr(&a.full_name, e))).collect())
                    .unwrap_or_default();
                ed.completers.insert("from".into(), Completer { items: froms, list: false, paths: false });
                ed.completers.insert("attach".into(), Completer { items: vec![], list: true, paths: true });
                // mail opens in Normal mode, like vim, unless the user asks otherwise
                d.fresh && self.cfg.compose_insert
            }
            EditorJob::Event(d) => {
                ed.set_cursor(0, usize::MAX);
                let cals: Vec<String> = self.cal.calendars.iter().filter(|c| c.writable).map(cal::template::cal_label).collect();
                ed.completers.insert("calendar".into(), Completer { items: cals, list: false, paths: false });
                ed.completers.insert("all-day".into(), Completer { items: vec!["yes".into(), "no".into()], list: false, paths: false });
                d.editing.is_none()
            }
        };
        if insert {
            ed.start_insert_at_eol();
        }
        let return_focus = if self.focus == Focus::Compose { Focus::List } else { self.focus };
        self.composer = Some(Composer { ed, job, return_focus });
        self.focus = Focus::Compose;
        if self.layout == Layout::Cal && matches!(self.composer.as_ref().map(|c| &c.job), Some(EditorJob::Mail(_))) && self.mail.is_none() {
            self.init_mail();
        }
        self.dirty = true;
    }

    fn completion_addresses(&mut self) -> Vec<String> {
        if let Some((at, v)) = &self.addr_cache {
            if at.elapsed() < Duration::from_secs(600) {
                return v.clone();
            }
        }
        let v: Vec<String> = self
            .mail
            .as_ref()
            .map(|m| db::address_book(&m.conn).into_iter().map(|(a, n)| compose::fmt_addr(&n, &a)).collect())
            .unwrap_or_default();
        self.addr_cache = Some((Instant::now(), v.clone()));
        v
    }

    fn composer_restore_focus(&mut self, f: Focus) {
        if self.focus != Focus::Compose {
            return;
        }
        self.focus = match (self.layout, f) {
            (Layout::Cal, _) => Focus::Cal,
            (Layout::Mail, Focus::Cal) => self.last_mail_focus,
            (_, Focus::Compose) => Focus::List,
            (_, f) => f,
        };
    }

    /// Close the pane. A fresh draft that was never changed is thrown away;
    /// anything saved stays in the drafts folder.
    fn close_composer(&mut self, say: bool) {
        let Some(c) = self.composer.take() else { return };
        self.composer_restore_focus(c.return_focus);
        match c.job {
            EditorJob::Mail(d) => {
                if d.fresh && compose::unchanged(&d) {
                    compose::discard(&d.path);
                    if say {
                        self.notify("Draft discarded", Level::Info);
                    }
                } else if say {
                    self.notify("Draft saved: <Space>d to resume it", Level::Info);
                }
            }
            EditorJob::Event(d) => {
                let _ = std::fs::remove_file(&d.path);
                if say {
                    self.notify("Event not saved", Level::Info);
                }
            }
        }
        self.dirty = true;
    }

    fn save_composer(&mut self) -> bool {
        let Some(c) = self.composer.as_mut() else { return false };
        let existed = c.job.path().exists();
        match std::fs::write(c.job.path(), c.ed.text()) {
            Ok(()) => {
                c.ed.mark_saved();
                // deleted outside termpost while open: write its meta back too, so
                // the copy keeps its link to the Mail draft and the original
                if let EditorJob::Mail(d) = &c.job {
                    let json = d.path.with_extension("json");
                    if !json.exists() {
                        let _ = std::fs::write(&json, serde_json::to_string(&d.meta).unwrap_or_default());
                    }
                    if !existed {
                        self.notify("This draft had been deleted outside termpost; saved it again (:q then D discards it)", Level::Warn);
                    }
                }
                true
            }
            Err(e) => {
                self.notify(format!("Can't save: {e}"), Level::Error);
                false
            }
        }
    }

    /// Keep unsaved writing when termpost quits.
    pub fn save_composer_on_exit(&mut self) {
        if self.composer.as_ref().map(|c| c.ed.modified() && matches!(c.job, EditorJob::Mail(_))).unwrap_or(false) {
            self.save_composer();
        }
    }

    fn composer_ex(&mut self, ex: Ex) {
        match ex {
            Ex::Write => {
                if self.save_composer() {
                    let mail = matches!(self.composer.as_ref().map(|c| &c.job), Some(EditorJob::Mail(_)));
                    self.notify(if mail { "Draft saved — :wq to send" } else { "Saved — :wq to add it to the calendar" }, Level::Ok);
                }
            }
            Ex::WriteQuit => {
                if !self.save_composer() {
                    return;
                }
                let Some(c) = self.composer.take() else { return };
                self.composer_restore_focus(c.return_focus);
                self.editor_done(c.job, true);
            }
            Ex::Quit | Ex::QuitForce => self.close_composer(true),
            Ex::Reload => {
                if let Some(c) = self.composer.as_mut() {
                    let text = compose::read_text(c.job.path()).unwrap_or_default();
                    let (y, x) = (c.ed.cur.y, c.ed.cur.x);
                    let completers = std::mem::take(&mut c.ed.completers);
                    c.ed = Editor::new(&text);
                    c.ed.completers = completers;
                    c.ed.set_cursor(y, x);
                }
            }
            Ex::External => {
                if !self.save_composer() {
                    return;
                }
                let Some(c) = self.composer.take() else { return };
                self.composer_restore_focus(c.return_focus);
                let mut job = c.job;
                if let EditorJob::Mail(d) = &mut job {
                    d.cursor_line = c.ed.cur.y + 1;
                }
                self.editor_job = Some(job);
            }
            Ex::App(cmd) => self.run_command(&cmd),
        }
        self.dirty = true;
    }

    /// Bracketed paste: into the compose pane, a prompt, or a picker.
    pub fn on_paste(&mut self, s: String) {
        self.dirty = true;
        if self.mode != Mode::Normal {
            self.input.push_str(&s.replace(['\n', '\r'], " "));
            self.live_search();
        } else if let Popup::Picker(p) = &mut self.popup {
            p.query.push_str(s.lines().next().unwrap_or(""));
            p.sel = 0;
        } else if self.focus == Focus::Compose {
            if let Some(c) = self.composer.as_mut() {
                c.ed.paste(&s);
            }
        }
    }

    /// Terminal cursor shape for the compose pane (None = hidden).
    pub fn cursor_shape(&self) -> Option<VMode> {
        if self.focus == Focus::Chat {
            let c = self.chat.as_ref()?;
            return (c.focus == crate::chat::pane::ChatFocus::Input && matches!(self.popup, Popup::None) && self.mode == Mode::Normal).then_some(c.input.mode);
        }
        let c = self.composer.as_ref()?;
        (self.focus == Focus::Compose && matches!(self.popup, Popup::None) && self.mode == Mode::Normal).then_some(c.ed.mode)
    }

    fn send_draft(&mut self, d: Draft, visible: bool) {
        let o = match compose::parse_draft(&d) {
            Ok(o) => o,
            Err(e) => {
                self.notify(format!("Can't send: {e}"), Level::Error);
                self.popup = Popup::Confirm(Confirm::Send(d));
                return;
            }
        };
        if visible {
            let mut o = o;
            o.visible = true;
            let path = d.path.clone();
            self.notify("Opening in Mail.app…", Level::Info);
            let native = self.cfg.native_send();
            self.spawn_action("Opened draft in Mail.app", move || {
                let r = actions::send(&o as &Outgoing, native)?;
                compose::discard(&path);
                Ok(r)
            });
            return;
        }
        // Real sends wait in the outbox for the undo delay (Mail's own setting).
        let delay = outbox::default_delay(&self.cfg) as i64;
        let due = chrono::Utc::now().timestamp() + delay;
        match outbox::enqueue(o, Some(d.path.clone()), due, "tui") {
            Ok(q) => {
                let msg = if delay > 0 { format!("Sending in {delay}s — u to undo") } else { "Sending…".to_string() };
                self.outbox_watch.push(OutWatch { id: q.id, due: q.due, subject: q.out.subject, sending: false });
                self.notify(msg, Level::Info);
            }
            Err(e) => {
                self.notify(format!("Can't queue message: {e:#}"), Level::Error);
                self.popup = Popup::Confirm(Confirm::Send(d));
            }
        }
    }

    /// Undo the most recent send that hasn't left yet; reopens its draft.
    fn undo_send(&mut self) -> bool {
        let Some(w) = self.outbox_watch.iter().rev().find(|w| !w.sending) else { return false };
        let id = w.id.clone();
        match outbox::cancel(&id) {
            Ok(q) => {
                self.outbox_watch.retain(|w| w.id != id);
                self.notify("Send cancelled — draft reopened", Level::Ok);
                if let Some(p) = q.draft.filter(|p| p.exists()) {
                    if let Ok(d) = compose::load_draft(&p) {
                        self.open_editor(EditorJob::Mail(d));
                    }
                }
            }
            Err(e) => self.notify(format!("Too late to undo: {e:#}"), Level::Warn),
        }
        true
    }

    /// Follow queued sends: countdown, then "sent" or the error.
    fn poll_outbox(&mut self) {
        if self.outbox_watch.is_empty() {
            return;
        }
        self.dirty = true; // countdown in the statusline
        if self.last_outbox_poll.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_outbox_poll = Instant::now();
        let mut done = Vec::new();
        for w in self.outbox_watch.iter_mut() {
            match outbox::state(&w.id) {
                outbox::State::Queued => {}
                outbox::State::Sending => w.sending = true,
                st => done.push((w.id.clone(), w.subject.clone(), st)),
            }
        }
        for (id, subject, st) in done {
            self.outbox_watch.retain(|w| w.id != id);
            match st {
                outbox::State::Sent => self.notify(format!("Sent “{subject}”"), Level::Ok),
                outbox::State::Failed(e) => {
                    self.notify(format!("Send failed: {e} — draft kept (<Space>d), :outbox to retry"), Level::Error)
                }
                _ => {}
            }
        }
    }

    pub fn open_outbox_picker(&mut self) {
        let now = chrono::Utc::now().timestamp();
        let items: Vec<PickItem> = outbox::list()
            .into_iter()
            .map(|(q, st)| {
                let to = q.out.to.iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join(", ");
                let when = match &st {
                    outbox::State::Queued if q.due > now => format!("in {}", util::human_secs(q.due - now)),
                    outbox::State::Failed(e) => format!("failed: {e}"),
                    st => st.label(),
                };
                PickItem {
                    label: if q.out.subject.is_empty() { "(no subject)".into() } else { q.out.subject.clone() },
                    detail: format!("{when} · {to} · {}", q.source),
                    icon: self.icons.get("outbox"),
                    value: PickValue::Outbox(q.id),
                    checked: None,
                }
            })
            .collect();
        if items.is_empty() {
            self.notify("Outbox is empty", Level::Info);
            return;
        }
        self.popup = Popup::Picker(Picker { title: "Outbox — Enter cancels & reopens the draft".into(), items, query: String::new(), sel: 0, sticky: false });
    }

    // -----------------------------------------------------------------------
    // Calendar

    pub fn visible_range(&self) -> (NaiveDate, NaiveDate) {
        let c = self.cal.cursor;
        let mon = self.cfg.week_starts_monday();
        match self.cal.view {
            CalView::Day => (c, c),
            CalView::Week => {
                let s = util::week_start(c, mon);
                (s, s + CDuration::days(6))
            }
            CalView::Month => {
                let f = util::first_of_month(c);
                let s = util::week_start(f, mon);
                (s, s + CDuration::days(41))
            }
            CalView::Year => (
                NaiveDate::from_ymd_opt(c.year(), 1, 1).unwrap(),
                NaiveDate::from_ymd_opt(c.year(), 12, 31).unwrap(),
            ),
            CalView::Agenda => (c, c + CDuration::days(45)),
        }
    }

    pub fn ensure_cal_range(&mut self, force: bool) {
        let (s, e) = self.visible_range();
        let (s, e) = (util::day_start_ts(s), util::day_start_ts(e) + 86400);
        let (ls, le) = self.cal.loaded;
        let (rs, re) = self.cal.requested;
        let covered = s >= ls && e <= le;
        let pending = s >= rs && e <= re;
        if force || (!covered && !pending) {
            // Load generously so small moves never wait.
            let pad = 86400 * 45;
            let (qs, qe) = (s - pad, e + pad);
            if let Some(c) = self.cal.client.as_mut() {
                c.events(qs, qe);
                self.cal.requested = (qs, qe);
            }
        }
    }

    pub fn cal_by_id(&self, id: &str) -> Option<&Calendar> {
        self.cal.calendars.iter().find(|c| c.id == id)
    }

    /// Visible events touching `day`, all-day first then by start time.
    pub fn events_on(&self, day: NaiveDate) -> Vec<&Event> {
        let ds = util::day_start_ts(day);
        let mut v: Vec<&Event> = self.cal.events.iter().filter(|e| !self.cal.hidden.contains(&e.cal) && e.on_day(ds)).collect();
        v.sort_by(|a, b| b.all_day.cmp(&a.all_day).then(a.start.partial_cmp(&b.start).unwrap()).then(a.title.cmp(&b.title)));
        v
    }

    pub fn selected_event(&self) -> Option<&Event> {
        let (id, occ) = self.cal.sel_event.as_ref()?;
        self.cal.events.iter().find(|e| &e.id == id && e.occurrence as i64 == *occ)
    }

    fn select_event(&mut self, e: Option<&Event>) {
        self.cal.sel_event = e.map(|e| (e.id.clone(), e.occurrence as i64));
    }

    fn agenda_list(&self) -> Vec<(NaiveDate, Event)> {
        let mut out = Vec::new();
        let start = self.cal.cursor;
        for i in 0..45 {
            let d = start + CDuration::days(i);
            for e in self.events_on(d) {
                // Show multi-day events only on their first visible day.
                let first = util::local(e.start_ts()).date_naive();
                if first == d || (i == 0 && first < d) {
                    out.push((d, e.clone()));
                }
            }
        }
        out
    }

    pub fn agenda(&self) -> Vec<(NaiveDate, Event)> {
        self.agenda_list()
    }

    fn slot_step(&self) -> u32 {
        (60 / self.cal.rows_per_hour.max(1)).max(15)
    }

    /// After moving the slot cursor, select the event under it.
    fn sync_slot_selection(&mut self) {
        let ds = util::day_start_ts(self.cal.cursor);
        let t = ds + self.cal.slot as i64 * 60;
        let step = self.slot_step() as i64 * 60;
        let hit = self
            .events_on(self.cal.cursor)
            .into_iter()
            .filter(|e| !e.all_day)
            .find(|e| e.start_ts() < t + step && e.end_ts() > t)
            .cloned();
        self.select_event(hit.as_ref());
        self.keep_slot_visible();
    }

    /// j / k on a selected event: the slot right below its end (or right
    /// above its start), instead of a step that stays inside it.
    fn slot_past_event(&self, dir: i32) -> Option<u32> {
        let e = self.selected_event().filter(|e| !e.all_day)?;
        let step = self.slot_step();
        let ds = util::day_start_ts(self.cal.cursor);
        let to_min = |ts: i64| ((ts - ds) / 60).clamp(0, 24 * 60) as u32;
        if dir > 0 {
            let end = to_min(e.end_ts()).div_ceil(step) * step;
            (end > self.cal.slot + step).then_some(end)
        } else {
            let start = to_min(e.start_ts()) / step * step;
            (start < self.cal.slot).then(|| start.saturating_sub(step))
        }
    }

    fn keep_slot_visible(&mut self) {
        let rph = self.cal.rows_per_hour.max(1);
        let visible_min = (self.cal.grid_rows as u32 * 60 / rph).max(60);
        let step = self.slot_step();
        if self.cal.slot < self.cal.scroll_min {
            self.cal.scroll_min = self.cal.slot - self.cal.slot % 60;
        } else if self.cal.slot + step > self.cal.scroll_min + visible_min {
            let want = (self.cal.slot + step).saturating_sub(visible_min);
            self.cal.scroll_min = want.div_ceil(60) * 60;
        }
        let max_scroll = (24 * 60u32).saturating_sub(visible_min);
        self.cal.scroll_min = self.cal.scroll_min.min(max_scroll);
    }

    fn cal_move_days(&mut self, n: i64) {
        self.cal.cursor += CDuration::days(n);
        self.after_cal_move();
    }

    fn after_cal_move(&mut self) {
        if matches!(self.cal.view, CalView::Day | CalView::Week) {
            self.sync_slot_selection();
        } else if self.cal.view == CalView::Agenda {
            self.cal.agenda_sel = 0;
        } else {
            self.cal.sel_event = None;
        }
        self.ensure_cal_range(false);
        self.dirty = true;
    }

    fn cal_period(&mut self, dir: i32) {
        let c = self.cal.cursor;
        self.cal.cursor = match self.cal.view {
            CalView::Day => c + CDuration::days(dir as i64),
            CalView::Week => c + CDuration::days(7 * dir as i64),
            CalView::Month => util::add_months(c, dir),
            CalView::Year => util::add_months(c, 12 * dir),
            CalView::Agenda => c + CDuration::days(7 * dir as i64),
        };
        self.after_cal_move();
    }

    pub fn set_cal_view(&mut self, v: CalView) {
        self.cal.view = v;
        self.after_cal_move();
    }

    fn cycle_event(&mut self, dir: i32) {
        let evs: Vec<Event> = self.events_on(self.cal.cursor).into_iter().cloned().collect();
        if evs.is_empty() {
            return;
        }
        let cur = self.selected_event().and_then(|s| evs.iter().position(|e| e.id == s.id && e.occurrence == s.occurrence));
        let n = evs.len() as i32;
        let i = match cur {
            Some(i) => (i as i32 + dir).rem_euclid(n) as usize,
            None => if dir > 0 { 0 } else { evs.len() - 1 },
        };
        let e = evs[i].clone();
        if !e.all_day && matches!(self.cal.view, CalView::Day | CalView::Week) {
            let st = util::local(e.start_ts());
            if st.date_naive() == self.cal.cursor {
                self.cal.slot = st.hour() * 60 + st.minute() - st.minute() % self.slot_step();
                self.keep_slot_visible();
            }
        }
        self.select_event(Some(&e));
        self.dirty = true;
    }

    fn writable_default_cal(&self) -> Option<Calendar> {
        self.cal_by_id(&self.cal.default_cal)
            .filter(|c| c.writable)
            .or_else(|| self.cal.calendars.iter().find(|c| c.writable && !c.subscribed))
            .cloned()
    }

    pub fn new_event(&mut self, all_day: bool, title: &str, notes: &str) {
        if self.cal.client.is_none() {
            self.init_cal();
        }
        let Some(cal) = self.writable_default_cal() else {
            self.notify("No writable calendar (still loading?)", Level::Warn);
            return;
        };
        let ds = util::day_start_ts(self.cal.cursor);
        let (s, e) = if all_day || matches!(self.cal.view, CalView::Month | CalView::Year) && title.is_empty() && !all_day && false {
            (ds, ds)
        } else if matches!(self.cal.view, CalView::Day | CalView::Week) && self.layout != Layout::Mail {
            let s = ds + self.cal.slot as i64 * 60;
            (s, s + 3600)
        } else {
            // next full hour today, or 9 AM on another day
            let now = Local::now();
            let s = if self.cal.cursor == now.date_naive() && self.focus == Focus::Cal || self.focus != Focus::Cal {
                let base = now.date_naive();
                util::day_start_ts(base) + ((now.hour() + 1).min(23) as i64) * 3600
            } else {
                ds + 9 * 3600
            };
            (s, s + 3600)
        };
        match cal::template::write(None, s, e, all_day, &cal, title, notes, &self.cal.calendars) {
            Ok(d) => self.open_editor(EditorJob::Event(d)),
            Err(e) => self.notify(format!("{e:#}"), Level::Error),
        }
    }

    pub fn edit_event(&mut self, ev: Event) {
        let Some(cal) = self.cal_by_id(&ev.cal).cloned() else { return };
        if !cal.writable {
            self.notify("This calendar is read-only", Level::Warn);
            return;
        }
        if ev.recurring {
            self.notify("Editing this occurrence only", Level::Info);
        }
        match cal::template::write(Some(&ev), 0, 0, false, &cal, "", "", &self.cal.calendars) {
            Ok(d) => self.open_editor(EditorJob::Event(d)),
            Err(e) => self.notify(format!("{e:#}"), Level::Error),
        }
    }

    pub fn event_from_mail(&mut self) {
        let Some(row) = self.target_rows(false).into_iter().next() else { return };
        let p = self.load_body_sync(&row).unwrap_or_default();
        let title = row.subject.trim_start_matches("Re: ").trim_start_matches("RE: ").trim_start_matches("Fwd: ").to_string();
        let text = msg::body_text(&p, 80);
        let snippet: String = text.lines().filter(|l| !l.starts_with('>')).take(25).collect::<Vec<_>>().join("\n");
        let notes = format!("From: {} <{}>\nDate: {}\n\n{}", row.sender_name, row.sender_addr, util::long_date(row.date), snippet.trim());
        self.new_event(false, &title, &notes);
    }

    pub fn open_calendar_picker(&mut self) {
        let items = self
            .cal
            .calendars
            .iter()
            .map(|c| PickItem {
                label: c.title.clone(),
                detail: c.source.clone(),
                icon: "●",
                value: PickValue::Calendar(c.id.clone()),
                checked: Some(!self.cal.hidden.contains(&c.id)),
            })
            .collect();
        self.popup = Popup::Picker(Picker { title: "Calendars (Enter toggles)".into(), items, query: String::new(), sel: 0, sticky: true });
    }

    // -----------------------------------------------------------------------
    // Background messages

    pub fn handle_msg(&mut self, msg: AppMsg) {
        self.dirty = true;
        match msg {
            AppMsg::DbChanged => {
                if let Some(m) = self.mail.as_mut() {
                    m.reload_due = Some(Instant::now() + Duration::from_millis(250));
                }
            }
            AppMsg::Body { id, parsed } => {
                if let Some(m) = self.mail.as_mut() {
                    m.loading.remove(&id);
                    m.bodies.insert(id, parsed);
                    if m.bodies.len() > 400 {
                        let keep: HashSet<i64> = m.reader.as_ref().map(|r| r.rows.iter().map(|x| x.id).collect()).unwrap_or_default();
                        m.bodies.retain(|k, _| keep.contains(k));
                    }
                }
            }
            AppMsg::Accounts(a) => {
                actions::save_accounts(&a);
                if let Some(m) = self.mail.as_mut() {
                    m.accounts = a;
                }
                self.rebuild_sidebar();
            }
            AppMsg::Action { label, result } => {
                self.busy = self.busy.saturating_sub(1);
                if let Some(c) = self.chat.as_mut() {
                    c.reload_due = Some(Instant::now() + Duration::from_millis(300));
                }
                match result {
                    Ok(_) => self.notify(label, Level::Ok),
                    Err(e) => {
                        self.notify(format!("{label} failed: {e}"), Level::Error);
                        if let Some(m) = self.mail.as_mut() {
                            m.pending_removed.clear();
                            m.pending_flags.clear();
                        }
                        self.reload_list(true);
                    }
                }
            }
            AppMsg::Cal(c) => self.handle_cal(c),
            AppMsg::ChatChanged => {
                if let Some(c) = self.chat.as_mut() {
                    c.reload_due = Some(Instant::now() + Duration::from_millis(200));
                }
            }
            AppMsg::ChatActions(r) => match r {
                Ok(a) => self.chat_emoji_picker(a),
                Err(e) => self.notify(format!("Messages: {e}"), Level::Error),
            },
        }
    }

    fn handle_cal(&mut self, c: CalMsg) {
        match c {
            CalMsg::Ready { granted, error } => {
                self.cal.granted = Some(granted);
                if !granted {
                    self.cal.error = Some(if error.is_empty() {
                        "Calendar access denied. Allow it in System Settings → Privacy & Security → Calendars.".into()
                    } else {
                        error
                    });
                } else if let Some(cl) = self.cal.client.as_mut() {
                    cl.calendars();
                    self.ensure_cal_range(true);
                }
            }
            CalMsg::Changed => self.cal.refresh_due = Some(Instant::now() + Duration::from_millis(300)),
            CalMsg::Calendars { calendars, default } => {
                self.cal.calendars = calendars;
                self.cal.calendars.sort_by(|a, b| a.source.cmp(&b.source).then(a.title.cmp(&b.title)));
                self.cal.default_cal = default;
            }
            CalMsg::Events { start, end, events } => {
                self.cal.events = events;
                self.cal.loaded = (start, end);
                if matches!(self.cal.view, CalView::Day | CalView::Week) && self.cal.sel_event.is_none() {
                    self.sync_slot_selection();
                }
            }
            CalMsg::Done { cmd, ok, error } => {
                self.busy = self.busy.saturating_sub(1);
                if ok {
                    let verb = match cmd.as_str() {
                        "create" => "Event created",
                        "update" => "Event updated",
                        "delete" => "Event deleted",
                        _ => "Done",
                    };
                    self.notify(verb, Level::Ok);
                    self.ensure_cal_range(true);
                } else {
                    self.notify(format!("Calendar {cmd} failed: {error}"), Level::Error);
                }
            }
            CalMsg::Died(e) => {
                self.cal.client = None;
                self.cal.error = Some(e);
            }
        }
    }

    /// Timers: debounced reloads, mark-as-read, clock.
    /// Keep the "open in the compose pane" mark on the draft being edited.
    pub fn sync_draft_lock(&mut self) {
        let want = self.composer.as_ref().and_then(|c| match &c.job {
            EditorJob::Mail(d) => Some(d.path.clone()),
            _ => None,
        });
        if want != self.draft_lock {
            if let Some(p) = self.draft_lock.take() {
                compose::set_open(&p, false);
            }
            if let Some(p) = &want {
                compose::set_open(p, true);
            }
            self.draft_lock = want;
        }
    }

    pub fn tick(&mut self) {
        self.sync_draft_lock();
        self.poll_outbox();
        self.chat_tick();
        let now = Instant::now();
        if let Some(m) = self.mail.as_mut() {
            if m.reload_due.map(|t| now >= t).unwrap_or(false) {
                m.reload_due = None;
                self.refresh_boxes();
                self.reload_list(true);
                if self.mail.as_ref().map(|m| m.reader.is_some()).unwrap_or(false) {
                    // refresh conversation (new replies)
                    let m = self.mail.as_mut().unwrap();
                    let keep_focus = m.reader.as_ref().map(|r| (r.focus, r.scroll));
                    let conv_len = m.reader.as_ref().map(|r| r.rows.len()).unwrap_or(0);
                    let trash = self.trash_ids();
                    let m = self.mail.as_mut().unwrap();
                    // a draft the reader was opened on stays in view
                    let opened = m.reader.as_ref().and_then(|r| r.rows.iter().find(|x| trash.contains(&x.mailbox))).map(|x| x.id).unwrap_or(0);
                    if let Some(r) = m.reader.as_ref() {
                        let conv = r.rows.first().map(|x| x.conversation).unwrap_or(0);
                        if conv != 0 {
                            if let Ok(rows) = db::conversation(&m.conn, conv, &trash, opened) {
                                if rows.len() != conv_len {
                                    let r = m.reader.as_mut().unwrap();
                                    r.rows = rows.clone();
                                    if let Some((f, s)) = keep_focus {
                                        r.focus = f.min(rows.len().saturating_sub(1));
                                        r.scroll = s;
                                    }
                                    self.request_bodies(&rows);
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(m) = self.mail.as_mut() {
            if m.preview_due.map(|t| now >= t).unwrap_or(false) {
                m.preview_due = None;
                let show_preview = self.rects.reader.width > 0 || self.focus == Focus::Reader;
                if show_preview {
                    self.open_reader();
                }
            }
        }
        // mark read after the selection rests (once per selection, so `u`
        // — mark unread — sticks while you keep looking at the message)
        let delay = self.cfg.mark_read_delay_ms;
        let accounts_ready = !self.mail.as_ref().map(|m| m.accounts.is_empty()).unwrap_or(true);
        if delay >= 0 && self.layout != Layout::Cal && self.interacted && accounts_ready {
            let visible = self.rects.reader.width > 0 || self.focus == Focus::Reader;
            let target = self.mail.as_mut().and_then(|m| {
                if !visible || now.duration_since(m.sel_since) < Duration::from_millis(delay as u64) || m.auto_read_for == Some(m.sel_since) {
                    return None;
                }
                let r = m.reader.as_ref()?;
                let shown = r.rows.get(r.focus)?;
                if !m.bodies.contains_key(&shown.id) {
                    return None;
                }
                m.auto_read_for = Some(m.sel_since);
                // Like Apple Mail: viewing a conversation marks all of it read,
                // not just the message the list row stands for. Straight from
                // the database, because the reader shows one copy of each
                // message while Mail may keep an unread duplicate elsewhere.
                let mut unread: Vec<MsgRow> = match shown.conversation {
                    0 => r.rows.iter().flat_map(|x| db::unread_copies(&m.conn, x.message_id)).collect(),
                    conv => db::unread_in_conversation(&m.conn, conv),
                };
                unread.extend(r.rows.iter().filter(|x| !x.read).cloned());
                let mut seen = HashSet::new();
                unread.retain(|x| seen.insert(x.id));
                (!unread.is_empty()).then_some(unread)
            });
            if let Some(rows) = target {
                self.mark_read(&rows, true);
            }
        }
        if self.cal.refresh_due.map(|t| now >= t).unwrap_or(false) {
            self.cal.refresh_due = None;
            if let Some(c) = self.cal.client.as_mut() {
                c.calendars();
            }
            self.ensure_cal_range(true);
        }
        if let Some((_, lvl, t)) = &self.status {
            let ttl = if *lvl == Level::Error { 8 } else { 4 };
            if now.duration_since(*t) > Duration::from_secs(ttl) {
                self.status = None;
                self.dirty = true;
            }
        }
        let minute = Local::now().minute();
        if minute != self.last_clock {
            self.last_clock = minute;
            self.dirty = true;
        }
        if !self.pending.is_empty() && now.duration_since(self.pending_at) > Duration::from_millis(400) {
            self.dirty = true; // show which-key
        }
    }

    // -----------------------------------------------------------------------
    // Input

    pub fn on_mouse(&mut self, ev: MouseEvent) {
        if !matches!(ev.kind, MouseEventKind::Moved) {
            self.interacted = true;
        }
        let (x, y) = (ev.column, ev.row);
        let inside = |r: Rect| r.width > 0 && x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        let dir = match ev.kind {
            MouseEventKind::ScrollDown => 1,
            MouseEventKind::ScrollUp => -1,
            _ => 0,
        };
        if dir != 0 && (inside(self.rects.chat_list) || inside(self.rects.chat_thread)) {
            self.focus = Focus::Chat;
            if inside(self.rects.chat_list) {
                self.chat_move(dir);
            } else {
                self.chat_scroll(-dir * 3);
            }
            self.dirty = true;
            return;
        }
        if let MouseEventKind::Down(MouseButton::Left) = ev.kind {
            if inside(self.rects.chat_list) || inside(self.rects.chat_thread) {
                self.focus = Focus::Chat;
                self.chat_click(x, y);
                self.dirty = true;
                return;
            }
        }
        if dir != 0 {
            if inside(self.rects.compose) {
                self.focus = Focus::Compose;
                if let Some(c) = self.composer.as_mut() {
                    c.ed.scroll_by(dir * 3);
                }
            } else if inside(self.rects.list) {
                self.focus = Focus::List;
                self.move_list(dir * 3);
            } else if inside(self.rects.reader) {
                self.focus = Focus::Reader;
                self.scroll_reader(dir * 3);
            } else if inside(self.rects.sidebar) {
                self.focus = Focus::Sidebar;
                self.move_sidebar(dir);
            } else if inside(self.rects.cal) {
                self.focus = Focus::Cal;
                match self.cal.view {
                    CalView::Day | CalView::Week => {
                        let max = (24 * 60u32).saturating_sub(self.cal.grid_rows as u32 * 60 / self.cal.rows_per_hour.max(1));
                        self.cal.scroll_min = if dir > 0 { (self.cal.scroll_min + 60).min(max) } else { self.cal.scroll_min.saturating_sub(60) };
                    }
                    _ => self.cal_period(dir as i32),
                }
            }
            self.dirty = true;
            return;
        }
        if let MouseEventKind::Down(MouseButton::Left) = ev.kind {
            if inside(self.rects.compose) {
                self.focus = Focus::Compose;
                let tr = self.rects.compose_text;
                if let Some(c) = self.composer.as_mut() {
                    if inside(tr) {
                        c.ed.click((y - tr.y) as usize, (x - tr.x) as usize);
                    }
                }
            } else if inside(self.rects.list) {
                self.focus = Focus::List;
                let rh = if self.cfg.list_density == "compact" { 1 } else { 4 };
                let row = (y - self.rects.list.y).saturating_sub(1) as usize / rh;
                if let Some(m) = self.mail.as_mut() {
                    let i = m.offset + row;
                    if i < m.rows.len() {
                        m.sel = i;
                        m.sel_since = Instant::now();
                        m.preview_due = Some(Instant::now());
                    }
                }
            } else if inside(self.rects.sidebar) {
                let i = (y - self.rects.sidebar.y) as usize;
                if let Some(m) = self.mail.as_mut() {
                    match m.sidebar.get(i).map(|s| s.kind.clone()) {
                        Some(SideKind::Scope(s)) => {
                            m.side_sel = i;
                            self.set_scope(s);
                        }
                        Some(SideKind::AttFilter) => {
                            m.side_sel = i;
                            self.toggle_att_filter();
                        }
                        _ => {}
                    }
                }
            } else if inside(self.rects.reader) {
                // a click acts on release; a drag selects text (see below)
                self.focus = Focus::Reader;
                if let Some(r) = self.reader_mut() {
                    let at = reader_pos(r, x, y);
                    match r.sel.as_mut().filter(|s| !s.mouse) {
                        // v is on: a click moves its cursor
                        Some(s) => {
                            s.cur = at;
                            s.want = at.col;
                            if !s.active {
                                s.anchor = at;
                            }
                        }
                        None => {
                            r.sel = None;
                            r.press = Some((x, y, at));
                        }
                    }
                }
            } else if inside(self.rects.cal) {
                self.focus = Focus::Cal;
            }
            self.dirty = true;
            return;
        }
        if let MouseEventKind::Drag(MouseButton::Left) = ev.kind {
            let area = self.rects.reader;
            if let Some(r) = self.reader_mut() {
                if let Some(p) = r.press {
                    // past the top or bottom edge: scroll along
                    if y < area.y && r.scroll > 0 {
                        r.scroll -= 1;
                    } else if y >= area.y + area.height {
                        r.scroll += 1;
                    }
                    let y = y.clamp(area.y, (area.y + area.height).saturating_sub(1));
                    let a = p.2;
                    let b = reader_pos(r, x, y);
                    if r.sel.is_some() || a != b {
                        let mut s = crate::readsel::Sel::new(a, false, true);
                        s.cur = b;
                        r.sel = Some(s);
                    }
                    self.dirty = true;
                }
            }
            return;
        }
        if let MouseEventKind::Up(MouseButton::Left) = ev.kind {
            let Some(r) = self.reader_mut() else { return };
            let Some(p) = r.press.take() else { return };
            match r.sel.as_ref().filter(|s| s.mouse).map(|s| s.text(&r.plain)) {
                Some(text) => self.copy_text(&text),
                None => self.reader_click(p.0, p.1),
            }
            self.dirty = true;
            return;
        }
    }

    // -----------------------------------------------------------------------
    // Visual mode in the reader (v / V)

    /// Keys while a flash jump is on in the reader: letters search, a label jumps.
    fn reader_flash_key(&mut self, key: &str) {
        let Some(r) = self.reader_mut() else { return };
        let Some(mut f) = r.flash.take() else { return };
        let jump = match key {
            "<Esc>" | "<C-c>" => None,
            "<BS>" => {
                if f.pat.pop().is_some() {
                    f.matches = crate::readsel::flash_matches(&r.plain, r.scroll, r.scroll + r.height, r.sel.as_ref().map(|s| s.cur).unwrap_or_default(), &f.pat);
                    r.flash = Some(f);
                }
                None
            }
            "<CR>" => f.matches.first().map(|m| m.0),
            k => {
                let c = if k == "<Space>" { Some(' ') } else { Some(k).filter(|k| k.chars().count() == 1).and_then(|k| k.chars().next()) };
                let Some(c) = c else {
                    r.flash = Some(f);
                    return;
                };
                if let Some(m) = (!f.pat.is_empty()).then(|| f.matches.iter().find(|m| m.1 == Some(c))).flatten() {
                    Some(m.0)
                } else {
                    f.pat.push(c);
                    f.matches = crate::readsel::flash_matches(&r.plain, r.scroll, r.scroll + r.height, r.sel.as_ref().map(|s| s.cur).unwrap_or_default(), &f.pat);
                    if f.matches.is_empty() {
                        let pat: String = f.pat.iter().collect();
                        return self.notify(format!("No match for “{pat}” on screen"), Level::Warn);
                    }
                    r.flash = Some(f);
                    None
                }
            }
        };
        if let Some(p) = jump {
            if let Some(s) = r.sel.as_mut() {
                s.cur = p;
                s.want = p.col;
                if !s.active {
                    s.anchor = p;
                }
            }
        }
    }

    fn reader_visual_on(&self) -> bool {
        self.mail.as_ref().and_then(|m| m.reader.as_ref()).and_then(|r| r.sel.as_ref()).map(|s| !s.mouse).unwrap_or(false)
    }

    /// `v` / `V` in the reader: show a cursor to move to where the selection
    /// should start; a second `v` / `V` starts it.
    fn reader_visual_start(&mut self) {
        use crate::readsel;
        let Some(r) = self.reader_mut() else { return };
        if r.plain.is_empty() {
            return;
        }
        // start at the first line of text on screen (skipping blank ones)
        let mut l = r.scroll.min(r.plain.len() - 1);
        while l + 1 < r.plain.len() && l < r.scroll + r.height && r.plain[l].trim().is_empty() {
            l += 1;
        }
        let col = readsel::first_nonblank(&r.plain, l);
        r.link_sel = None;
        r.sel = Some(readsel::Sel::cursor(readsel::Pos { line: l, col }));
        self.notify("Move to the start (h j k l w b e { } …), then v to select, V for lines · Esc done", Level::Info);
    }

    fn reader_visual_key(&mut self, seq: &str, count: usize) {
        use crate::readsel::{self, Pos};
        let mut yank = false;
        let mut hint = false;
        {
            let Some(r) = self.reader_mut() else { return };
            let h = r.height.max(2);
            let lines = std::mem::take(&mut r.plain);
            let Some(s) = r.sel.as_mut() else {
                r.plain = lines;
                return;
            };
            let n = count.max(1);
            let last = lines.len().saturating_sub(1);
            let mut cur = s.cur;
            let mut keep_want = false;
            let mut vertical = |cur: &mut Pos, d: i64| {
                cur.line = (cur.line as i64 + d).clamp(0, last as i64) as usize;
                cur.col = s.want.min(readsel::line_end(&lines, cur.line));
                keep_want = true;
            };
            match seq {
                "h" | "<Left>" => cur.col = cur.col.saturating_sub(n),
                "l" | "<Right>" => cur.col = (cur.col + n).min(readsel::line_end(&lines, cur.line)),
                "j" | "<Down>" => vertical(&mut cur, n as i64),
                "k" | "<Up>" => vertical(&mut cur, -(n as i64)),
                "<C-d>" => vertical(&mut cur, (h / 2) as i64),
                "<C-u>" => vertical(&mut cur, -((h / 2) as i64)),
                "<C-f>" | "<PageDown>" => vertical(&mut cur, (h - 2) as i64),
                "<C-b>" | "<PageUp>" => vertical(&mut cur, -((h - 2) as i64)),
                "w" | "W" => (0..n).for_each(|_| cur = readsel::word_forward(&lines, cur)),
                "e" | "E" => (0..n).for_each(|_| cur = readsel::word_end(&lines, cur)),
                "b" | "B" => (0..n).for_each(|_| cur = readsel::word_back(&lines, cur)),
                "0" | "<Home>" => cur.col = 0,
                "^" => cur.col = readsel::first_nonblank(&lines, cur.line),
                "$" | "<End>" => cur.col = readsel::line_end(&lines, cur.line),
                "gg" => cur = Pos { line: 0, col: 0 },
                "G" => cur = Pos { line: last, col: 0 },
                "}" => (0..n).for_each(|_| cur = Pos { line: readsel::paragraph(&lines, cur.line, 1), col: 0 }),
                "{" => (0..n).for_each(|_| cur = Pos { line: readsel::paragraph(&lines, cur.line, -1), col: 0 }),
                "o" | "O" if s.active => std::mem::swap(&mut s.anchor, &mut cur),
                "ip" | "ap" if s.active => {
                    // the paragraph under the cursor, as whole lines
                    let blank = |i: usize| lines[i].trim().is_empty();
                    let (mut a, mut b) = (cur.line, cur.line);
                    while a > 0 && !blank(a - 1) {
                        a -= 1;
                    }
                    while b < last && !blank(b + 1) {
                        b += 1;
                    }
                    s.anchor = Pos { line: a, col: 0 };
                    cur = Pos { line: b, col: 0 };
                    s.linewise = true;
                }
                // v / V start selecting at the cursor; the same key again
                // goes back to the cursor alone
                "v" | "V" => {
                    let lw = seq == "V";
                    if !s.active {
                        s.active = true;
                        s.linewise = lw;
                        s.anchor = cur;
                    } else if s.linewise == lw {
                        s.active = false;
                    } else {
                        s.linewise = lw;
                    }
                }
                "y" | "Y" | "<CR>" | "\"+y" | "\"*y" if s.active => yank = true,
                "y" | "Y" | "<CR>" => hint = true,
                "<Esc>" | "<C-c>" if s.active => s.active = false,
                "<Esc>" | "q" | "<C-c>" => r.sel = None,
                _ => {}
            }
            if let Some(s) = r.sel.as_mut() {
                s.cur = readsel::clamp(&lines, cur);
                if !keep_want {
                    s.want = s.cur.col;
                }
                if !s.active {
                    s.anchor = s.cur;
                    s.linewise = false;
                }
            }
            r.plain = lines;
        }
        if hint {
            self.notify("Nothing selected yet: v starts the selection here, V whole lines", Level::Info);
        }
        if yank {
            // copy, then back to the cursor at the start of what was copied (as in vim)
            let Some(r) = self.reader_mut() else { return };
            let Some(s) = r.sel.as_mut() else { return };
            let text = s.text(&r.plain);
            let start = s.range().0;
            *s = crate::readsel::Sel::cursor(start);
            self.copy_text(&text);
        }
    }

    /// Copy reader text to the system clipboard and say so.
    fn copy_text(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let n = text.lines().count();
        if util::copy_to_clipboard(text) {
            let what = if n > 1 { format!("{n} lines") } else { format!("“{}”", util::trunc(text.trim(), 50)) };
            self.notify(format!("Copied {what}"), Level::Ok);
        } else {
            self.notify("Couldn't copy to the clipboard (pbcopy failed)", Level::Error);
        }
    }

    /// A click (not a drag) in the reader: a link or an attachment's save button.
    fn reader_click(&mut self, x: u16, y: u16) {
        let ev = MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE };
        let save = self.mail.as_ref().and_then(|m| m.reader.as_ref()).and_then(|r| r.saves.iter().find(|h| ev.row == h.2 && ev.column >= h.0 && ev.column < h.1).map(|h| (h.3, h.4)));
        if let Some(which) = save {
            self.save_attachments(&[which]);
            self.dirty = true;
            return;
        }
        let hit = self.mail.as_ref().and_then(|m| m.reader.as_ref()).and_then(|r| r.hits.iter().find(|h| ev.row == h.2 && ev.column >= h.0 && ev.column < h.1).map(|h| (h.3, r.links.get(h.3).map(|l| l.0.clone()))));
        if let Some((i, Some(url))) = hit {
            if let Some(r) = self.reader_mut() {
                r.link_sel = Some(i);
            }
            self.open_link(&url);
        }
    }

    pub fn on_key(&mut self, k: KeyEvent) {
        self.dirty = true;
        self.interacted = true;
        if let Some(r) = self.reader_mut() {
            if r.sel.as_ref().map(|s| s.mouse).unwrap_or(false) {
                r.sel = None;
            }
        }
        let key = key_name(&k);
        if key.is_empty() {
            return;
        }
        match self.mode {
            Mode::Search | Mode::Command => return self.on_input_key(&key),
            Mode::Normal => {}
        }
        if !matches!(self.popup, Popup::None) {
            // the event popup's gx: wait for the key after g
            if matches!(self.popup, Popup::EventDetail(_)) {
                if self.pending == "g" {
                    self.pending.clear();
                    self.on_popup_key(&format!("g{key}"));
                    return;
                }
                if key == "g" {
                    self.pending = "g".into();
                    return;
                }
            }
            self.on_popup_key(&key);
            self.preview_theme();
            return;
        }
        if self.focus == Focus::Reader && self.mail.as_ref().and_then(|m| m.reader.as_ref()).is_some_and(|r| r.flash.is_some()) {
            return self.reader_flash_key(&key);
        }
        if self.focus == Focus::Compose && self.pending.is_empty() {
            let Some(c) = self.composer.as_mut() else {
                self.focus = Focus::List;
                return;
            };
            let r = c.ed.key(&key);
            if let Some((m, err)) = c.ed.msg.take() {
                self.notify(m, if err { Level::Error } else { Level::Info });
            }
            match r {
                Resp::Handled => return,
                Resp::Ex(ex) => return self.composer_ex(ex),
                // leader, pane moves: the app's keys
                Resp::Unhandled => {}
            }
        }
        if self.focus == Focus::Chat && self.pending.is_empty() && self.chat_input_key(&key) {
            return;
        }
        if key == "u" && self.pending.is_empty() && self.outbox_watch.iter().any(|w| !w.sending) && self.undo_send() {
            return;
        }
        // Enter / e on a message in a Drafts mailbox: continue writing it here;
        // S: send it as it is (after the usual confirmation).
        let link_chosen = self.focus == Focus::Reader && self.selected_link().is_some();
        let cursor_mode = self.focus == Focus::Reader && self.reader_visual_on();
        if (key == "<CR>" || key == "e" || key == "S") && self.pending.is_empty() && matches!(self.focus, Focus::List | Focus::Reader) && !(key == "<CR>" && link_chosen) && !cursor_mode {
            if let Some(row) = self.draft_under_cursor() {
                return if key == "S" { self.send_mail_draft(row) } else { self.resume_mail_draft(row) };
            }
            if key == "S" {
                return self.notify("S sends a draft: choose one in Drafts (gd)", Level::Info);
            }
        }
        // counts (mail only; calendar uses digits for views)
        if self.pending.is_empty() && self.focus != Focus::Cal {
            if let Some(d) = key.chars().next().filter(|c| c.is_ascii_digit() && key.len() == 1) {
                if d != '0' || self.count.is_some() {
                    self.count = Some(self.count.unwrap_or(0) * 10 + d.to_digit(10).unwrap() as usize);
                    return;
                }
            }
        }
        if !self.pending.is_empty() && key == "<Esc>" {
            self.pending.clear();
            self.count = None;
            return;
        }
        let seq = format!("{}{}", self.pending, key);
        let visual_prefix = self.focus == Focus::Reader && self.reader_visual_on() && matches!(seq.as_str(), "i" | "a" | "\"" | "\"+" | "\"*");
        if visual_prefix || is_prefix(&seq) {
            self.pending = seq;
            self.pending_at = Instant::now();
            return;
        }
        self.pending.clear();
        let count = self.count.take().unwrap_or(1);
        if self.focus == Focus::Reader && self.reader_visual_on() {
            // leader keys, tabs, panes and : still work, and end the selection
            let global = seq.starts_with("<Space>") || seq.starts_with("<C-w>") || matches!(seq.as_str(), ":" | "?" | "gt" | "gT" | "<C-h>" | "<C-l>");
            if seq == "s" && crate::editor::FLASH.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(r) = self.reader_mut() {
                    r.flash = Some(crate::readsel::Flash::default());
                }
                return self.notify("flash: type where to jump, then its label · Esc cancel", Level::Info);
            }
            if !global {
                return self.reader_visual_key(&seq, count);
            }
            if let Some(r) = self.reader_mut() {
                r.sel = None;
            }
        }
        if self.global_key(&seq) {
            return;
        }
        match self.focus {
            Focus::Cal => self.cal_key(&seq),
            Focus::Compose => {}
            Focus::Chat => self.chat_key(&seq, count),
            _ => self.mail_key(&seq, count),
        }
    }

    fn global_key(&mut self, seq: &str) -> bool {
        match seq {
            ":" => {
                self.mode = Mode::Command;
                self.input.clear();
            }
            "?" | "<Space>?" => self.popup = Popup::Help(0),
            "<C-c>" => self.popup = Popup::Confirm(Confirm::Quit),
            "ZZ" | "ZQ" => self.quit = true,
            "<C-w>v" | "<Space>s" | "<Space>|" => self.set_layout(Layout::Split),
            "<C-w>o" | "<C-w>q" => self.set_layout(if self.focus == Focus::Cal { Layout::Cal } else { Layout::Mail }),
            "<Space>m" => self.set_layout(Layout::Mail),
            "<Space>k" | "<Space>c" => self.set_layout(Layout::Cal),
            "<Space>i" => self.set_layout(Layout::Chat),
            "gt" => {
                let next = match self.layout {
                    Layout::Mail => Layout::Cal,
                    Layout::Cal => Layout::Split,
                    Layout::Split => Layout::Chat,
                    Layout::Chat => Layout::Mail,
                };
                self.set_layout(next);
            }
            "gT" => {
                let prev = match self.layout {
                    Layout::Mail => Layout::Chat,
                    Layout::Cal => Layout::Mail,
                    Layout::Split => Layout::Cal,
                    Layout::Chat => Layout::Split,
                };
                self.set_layout(prev);
            }
            "<C-w>h" | "<C-h>" if self.focus == Focus::Chat => self.chat_focus(crate::chat::pane::ChatFocus::List),
            "<C-w>l" | "<C-l>" if self.focus == Focus::Chat => self.chat_focus(crate::chat::pane::ChatFocus::Thread),
            "<C-w>h" | "<C-h>" => self.focus_dir(-1),
            "<C-w>l" | "<C-l>" => self.focus_dir(1),
            "<C-w>w" => self.focus_dir(2),
            "<Space>e" => {
                if self.focus == Focus::Cal {
                    self.cal.show_sidebar = !self.cal.show_sidebar;
                } else if let Some(m) = self.mail.as_mut() {
                    m.show_sidebar = !m.show_sidebar;
                    if !m.show_sidebar && self.focus == Focus::Sidebar {
                        self.focus = Focus::List;
                    } else if m.show_sidebar {
                        self.focus = Focus::Sidebar;
                    }
                }
            }
            "<Space>w" => {
                if self.mail.is_none() {
                    self.init_mail();
                }
                self.compose_new("");
            }
            "<Space>n" => self.new_event(false, "", ""),
            "<Space>d" => self.open_drafts_picker(),
            "<Space>S" if matches!(self.focus, Focus::List | Focus::Reader) => match self.draft_under_cursor() {
                Some(row) => self.send_mail_draft(row),
                None => self.notify("<Space>S sends a draft: choose one in Drafts (gd)", Level::Info),
            },
            "<Space>r" => {
                if self.chat.is_some() {
                    self.chat_reload();
                    self.chat_load_thread();
                }
                if self.mail.is_some() {
                    self.check_mail();
                }
                if self.cal.client.is_some() {
                    self.cal.refresh_due = Some(Instant::now());
                }
            }
            "<Space>C" => self.open_calendar_picker(),
            "<Space>t" => self.open_theme_picker(),
            "<Space>/" => {
                if self.mail.is_some() {
                    if self.layout == Layout::Cal {
                        self.set_layout(Layout::Mail);
                    }
                    self.focus = Focus::List;
                    self.set_scope(Scope::Everywhere);
                    self.mode = Mode::Search;
                    self.input.clear();
                }
            }
            "<Space>qq" => self.quit = true,
            "<Space>j" => self.join_now(),
            "<Space><Space>" | "<Space>f" if self.layout == Layout::Chat => self.open_chat_picker(),
            "<Space><Space>" | "<Space>f" => self.open_mailbox_picker(),
            _ => return false,
        }
        self.dirty = true;
        true
    }

    pub fn set_layout(&mut self, l: Layout) {
        self.layout = l;
        match l {
            Layout::Mail => {
                self.init_mail();
                if matches!(self.focus, Focus::Cal | Focus::Chat) {
                    self.focus = self.last_mail_focus;
                }
            }
            Layout::Cal => {
                self.init_cal();
                if !matches!(self.focus, Focus::Cal | Focus::Chat | Focus::Compose) {
                    self.last_mail_focus = self.focus;
                }
                self.focus = Focus::Cal;
            }
            Layout::Split => {
                self.init_mail();
                self.init_cal();
                if self.focus == Focus::Chat {
                    self.focus = self.last_mail_focus;
                }
            }
            Layout::Chat => {
                self.init_chat();
                if !matches!(self.focus, Focus::Cal | Focus::Chat | Focus::Compose) {
                    self.last_mail_focus = self.focus;
                }
                self.focus = Focus::Chat;
            }
        }
        if let Some(m) = self.mail.as_mut() {
            m.preview_due = Some(Instant::now());
        }
        self.dirty = true;
    }

    /// Move focus across panes, like <C-w>h / <C-w>l in Neovim.
    fn focus_dir(&mut self, dir: i32) {
        let mut panes = Vec::new();
        for (r, f) in [
            (self.rects.sidebar, Focus::Sidebar),
            (self.rects.list, Focus::List),
            (self.rects.reader, Focus::Reader),
            (self.rects.cal, Focus::Cal),
            (self.rects.compose, Focus::Compose),
        ] {
            if r.width > 0 {
                panes.push(f);
            }
        }
        if panes.is_empty() {
            return;
        }
        let cur = panes.iter().position(|p| *p == self.focus).unwrap_or(0) as i32;
        let n = panes.len() as i32;
        let next = if dir == 2 { (cur + 1).rem_euclid(n) } else { (cur + dir).clamp(0, n - 1) };
        let f = panes[next as usize];
        if f == Focus::Reader {
            self.open_reader();
        }
        if !matches!(f, Focus::Cal | Focus::Compose) {
            self.last_mail_focus = f;
        }
        self.focus = f;
    }

    fn open_mailbox_picker(&mut self) {
        let Some(m) = self.mail.as_ref() else { return };
        let mut items = Vec::new();
        let mut header = String::new();
        for s in &m.sidebar {
            match &s.kind {
                SideKind::Header => header = s.label.clone(),
                SideKind::Scope(sc) => items.push(PickItem {
                    label: s.label.clone(),
                    detail: header.clone(),
                    icon: s.icon,
                    value: PickValue::Scope(sc.clone()),
                    checked: None,
                }),
                SideKind::AttFilter => {}
            }
        }
        self.popup = Popup::Picker(Picker { title: "Go to mailbox".into(), items, query: String::new(), sel: 0, sticky: false });
    }

    fn move_list(&mut self, d: i64) {
        let Some(m) = self.mail.as_mut() else { return };
        if m.rows.is_empty() {
            return;
        }
        let n = m.rows.len() as i64;
        m.sel = (m.sel as i64 + d).clamp(0, n - 1) as usize;
        m.sel_since = Instant::now();
        m.preview_due = Some(Instant::now() + Duration::from_millis(40));
        // load more when nearing the end
        if m.sel + 40 >= m.rows.len() && m.raw_count >= m.limit {
            m.limit += PAGE;
            self.reload_list(true);
        }
    }

    fn move_sidebar(&mut self, d: i64) {
        let Some(m) = self.mail.as_mut() else { return };
        let n = m.sidebar.len() as i64;
        let mut i = m.side_sel as i64;
        loop {
            i += d.signum();
            if i < 0 || i >= n {
                return;
            }
            if !matches!(m.sidebar[i as usize].kind, SideKind::Header) {
                break;
            }
        }
        m.side_sel = i as usize;
    }

    fn scroll_reader(&mut self, d: i64) {
        if let Some(r) = self.mail.as_mut().and_then(|m| m.reader.as_mut()) {
            let max = r.total_lines.saturating_sub(r.height / 2) as i64;
            r.scroll = (r.scroll as i64 + d).clamp(0, max.max(0)) as usize;
            r.follow_focus = false;
            // focus follows the card at the top of the view
            if let Some(i) = r.card_offsets.iter().rposition(|&o| o <= r.scroll + 1) {
                r.focus = i;
            }
        }
    }

    fn mail_key(&mut self, seq: &str, count: usize) {
        if self.mail.is_none() {
            return;
        }
        let c = count as i64;
        // keys shared by list and reader
        match seq {
            "r" => return self.compose_reply("reply"),
            "R" | "a" => return self.compose_reply("replyall"),
            "f" => return self.compose_reply("forward"),
            // w: write a message;  c: the calendar
            "w" => return self.compose_new(""),
            "c" => return self.set_layout(Layout::Cal),
            "gA" => return self.toggle_att_filter(),
            "e" | "y" => return self.act_archive(),
            "dd" | "#" | "<Del>" => return self.act_delete(),
            "s" | "*" => return self.act_toggle_flag(),
            "u" => return self.undo_last(),
            "U" => return self.act_toggle_read(),
            "!" => return self.act_junk(),
            "m" => return self.open_move_picker(),
            "O" => return self.open_in_mail(),
            "gx" => {
                return match self.selected_link() {
                    Some(u) if self.focus == Focus::Reader => self.open_link(&u),
                    _ => self.open_html(),
                };
            }
            "gl" => return self.open_link_picker(),
            "A" => return self.open_attachments(),
            "D" => return self.save_attachments_key(),
            "ga" => return self.event_from_mail(),
            "gi" => return self.set_scope(Scope::AllInboxes),
            "gu" => return self.set_scope(Scope::Unread),
            "gf" => return self.set_scope(Scope::Flagged),
            "gs" => return self.set_scope(Scope::AllSent),
            "gd" => return self.set_scope(Scope::AllDrafts),
            "gD" => return self.open_drafts_picker(),
            "gm" => return self.open_mailbox_picker(),
            "gr" => return self.check_mail(),
            "zt" => {
                if let Some(m) = self.mail.as_mut() {
                    m.threads = !m.threads;
                    m.reader = None;
                    m.preview_due = Some(Instant::now());
                    let on = m.threads;
                    self.reload_list(true);
                    self.notify(if on { "Organized by conversation" } else { "Conversations off" }, Level::Info);
                }
                return;
            }
            "/" => {
                if self.focus == Focus::Sidebar {
                    self.focus = Focus::List;
                }
                self.mode = Mode::Search;
                self.input = self.mail.as_ref().map(|m| m.filter.clone()).unwrap_or_default();
                return;
            }
            // q alone doesn't quit (too easy to hit by accident)
            "q" if self.focus != Focus::Reader => return self.quit_hint(),
            _ => {}
        }
        match self.focus {
            Focus::Sidebar => match seq {
                "j" | "<Down>" => self.move_sidebar(c),
                "k" | "<Up>" => self.move_sidebar(-c),
                "<CR>" | "l" | "o" => {
                    if let Some(m) = self.mail.as_ref() {
                        match m.sidebar.get(m.side_sel).map(|s| s.kind.clone()) {
                            Some(SideKind::Scope(s)) => {
                                self.set_scope(s);
                                self.focus = Focus::List;
                            }
                            Some(SideKind::AttFilter) => self.toggle_att_filter(),
                            _ => {}
                        }
                    }
                }
                "<Tab>" => self.focus = Focus::List,
                "gg" => {
                    if let Some(m) = self.mail.as_mut() {
                        m.side_sel = 1;
                    }
                }
                "G" => {
                    if let Some(m) = self.mail.as_mut() {
                        m.side_sel = m.sidebar.len() - 1;
                    }
                }
                _ => {}
            },
            Focus::List => match seq {
                "j" | "<Down>" => self.move_list(c),
                "k" | "<Up>" => self.move_list(-c),
                "<C-d>" => self.move_list((self.mail.as_ref().unwrap().list_height as i64 / 2).max(1)),
                "<C-u>" => self.move_list(-(self.mail.as_ref().unwrap().list_height as i64 / 2).max(1)),
                "<C-f>" | "<PageDown>" => self.move_list(self.mail.as_ref().unwrap().list_height as i64),
                "<C-b>" | "<PageUp>" => self.move_list(-(self.mail.as_ref().unwrap().list_height as i64)),
                "gg" | "<Home>" => self.move_list(-1_000_000),
                "G" | "<End>" => {
                    // load everything when jumping to the end
                    if let Some(m) = self.mail.as_mut() {
                        m.limit = 1_000_000;
                    }
                    self.reload_list(true);
                    self.move_list(1_000_000);
                }
                "<CR>" | "l" | "o" | "<Right>" => {
                    self.open_reader();
                    self.focus = Focus::Reader;
                    self.last_mail_focus = Focus::Reader;
                }
                "h" | "<Left>" => {
                    if self.mail.as_ref().map(|m| m.show_sidebar).unwrap_or(false) && self.rects.sidebar.width > 0 {
                        self.focus = Focus::Sidebar;
                    }
                }
                // into the reader, on the first attachment if there is one
                "<Tab>" | "]a" | "[a" => {
                    self.open_reader();
                    self.focus = Focus::Reader;
                    let has_att = self.mail.as_ref().and_then(|m| m.reader.as_ref()).map(|r| r.rows.iter().any(|x| x.att > 0)).unwrap_or(false);
                    if let Some(r) = self.reader_mut() {
                        if r.links.iter().any(|(u, _)| attachment_ref(u).is_some()) {
                            r.want_att = false;
                            let n = if seq == "[a" { -1 } else { 1 };
                            r.link_sel = None;
                            self.att_step(n);
                        } else {
                            r.want_att = has_att;
                        }
                    }
                }
                "<Esc>" => {
                    if let Some(m) = self.mail.as_mut() {
                        if !m.filter.is_empty() {
                            m.filter.clear();
                            self.reload_list(true);
                        }
                    }
                }
                "zz" => {
                    if let Some(m) = self.mail.as_mut() {
                        let per = if self.cfg.list_density == "compact" { 1 } else { 4 };
                        let vis = m.list_height / per;
                        m.offset = m.sel.saturating_sub(vis / 2);
                    }
                }
                _ => {}
            },
            Focus::Reader => match seq {
                "j" | "<Down>" => self.scroll_reader(c),
                "k" | "<Up>" => self.scroll_reader(-c),
                "<C-d>" => {
                    let h = self.mail.as_ref().and_then(|m| m.reader.as_ref()).map(|r| r.height).unwrap_or(20) as i64;
                    self.scroll_reader(h / 2)
                }
                "<C-u>" => {
                    let h = self.mail.as_ref().and_then(|m| m.reader.as_ref()).map(|r| r.height).unwrap_or(20) as i64;
                    self.scroll_reader(-h / 2)
                }
                "<C-f>" | "<PageDown>" => {
                    let h = self.mail.as_ref().and_then(|m| m.reader.as_ref()).map(|r| r.height).unwrap_or(20) as i64;
                    self.scroll_reader(h - 2)
                }
                "<C-b>" | "<PageUp>" => {
                    let h = self.mail.as_ref().and_then(|m| m.reader.as_ref()).map(|r| r.height).unwrap_or(20) as i64;
                    self.scroll_reader(-(h - 2))
                }
                "gg" => self.scroll_reader(-1_000_000),
                "G" => self.scroll_reader(1_000_000),
                "J" | "]]" => self.reader_focus(1),
                "K" | "[[" => self.reader_focus(-1),
                "<Tab>" => self.link_step(1),
                "<S-Tab>" => self.link_step(-1),
                "]a" => self.att_step(1),
                "[a" => self.att_step(-1),
                "Y" => self.copy_link(),
                "v" | "V" => self.reader_visual_start(),
                "<CR>" | "o" if self.selected_link().is_some() => {
                    let u = self.selected_link().unwrap_or_default();
                    self.open_link(&u);
                }
                "<Esc>" if self.selected_link().is_some() => {
                    if let Some(r) = self.reader_mut() {
                        r.link_sel = None;
                        r.want_att = false;
                    }
                }
                "za" | "zo" | "zc" | "<CR>" => {
                    if let Some(r) = self.mail.as_mut().and_then(|m| m.reader.as_mut()) {
                        if let Some(row) = r.rows.get(r.focus) {
                            let id = row.id;
                            if !r.unfolded.insert(id) {
                                r.unfolded.remove(&id);
                            }
                        }
                    }
                }
                "h" | "q" | "<Esc>" | "<Left>" => {
                    self.focus = Focus::List;
                    self.last_mail_focus = Focus::List;
                }
                "n" => {
                    self.move_list(1);
                    self.open_reader();
                }
                "p" | "N" => {
                    self.move_list(-1);
                    self.open_reader();
                }
                _ => {}
            },
            Focus::Cal | Focus::Compose | Focus::Chat => {}
        }
    }

    fn reader_focus(&mut self, d: i32) {
        let ids: Vec<MsgRow> = {
            let Some(r) = self.mail.as_mut().and_then(|m| m.reader.as_mut()) else { return };
            let n = r.rows.len() as i32;
            r.focus = (r.focus as i32 + d).clamp(0, n - 1) as usize;
            r.follow_focus = true;
            if let Some(&o) = r.card_offsets.get(r.focus) {
                r.scroll = o;
            }
            r.rows.iter().skip(r.focus).take(3).cloned().collect()
        };
        if let Some(m) = self.mail.as_mut() {
            m.sel_since = Instant::now();
        }
        self.request_bodies(&ids);
    }

    fn cal_key(&mut self, seq: &str) {
        let step = self.slot_step();
        let view = self.cal.view;
        match seq {
            "1" | "D" => self.set_cal_view(CalView::Day),
            "2" | "W" => self.set_cal_view(CalView::Week),
            "3" | "M" => self.set_cal_view(CalView::Month),
            "4" | "Y" => self.set_cal_view(CalView::Year),
            "5" | "A" => self.set_cal_view(CalView::Agenda),
            "v" => {
                let next = match view {
                    CalView::Day => CalView::Week,
                    CalView::Week => CalView::Month,
                    CalView::Month => CalView::Year,
                    CalView::Year => CalView::Agenda,
                    CalView::Agenda => CalView::Day,
                };
                self.set_cal_view(next);
            }
            "t" | "." => {
                let now = Local::now();
                self.cal.cursor = now.date_naive();
                self.cal.slot = now.hour() * 60 + now.minute() - now.minute() % step;
                self.cal.scroll_min = (now.hour().saturating_sub(2)) * 60;
                self.after_cal_move();
            }
            "H" | "<S-Left>" => self.cal_period(-1),
            "L" | "<S-Right>" => self.cal_period(1),
            "h" | "<Left>" => match view {
                CalView::Agenda => self.cal_move_days(-1),
                _ => self.cal_move_days(-1),
            },
            "l" | "<Right>" => self.cal_move_days(1),
            "j" | "<Down>" => match view {
                CalView::Day | CalView::Week => {
                    self.cal.slot = self.slot_past_event(1).unwrap_or(self.cal.slot + step).min(24 * 60 - step);
                    self.sync_slot_selection();
                }
                CalView::Month | CalView::Year => self.cal_move_days(7),
                CalView::Agenda => {
                    let n = self.agenda_list().len();
                    self.cal.agenda_sel = (self.cal.agenda_sel + 1).min(n.saturating_sub(1));
                }
            },
            "k" | "<Up>" => match view {
                CalView::Day | CalView::Week => {
                    self.cal.slot = self.slot_past_event(-1).unwrap_or(self.cal.slot.saturating_sub(step));
                    self.sync_slot_selection();
                }
                CalView::Month | CalView::Year => self.cal_move_days(-7),
                CalView::Agenda => self.cal.agenda_sel = self.cal.agenda_sel.saturating_sub(1),
            },
            "<C-d>" => {
                if matches!(view, CalView::Day | CalView::Week) {
                    self.cal.slot = (self.cal.slot + 4 * 60).min(24 * 60 - step);
                    self.sync_slot_selection();
                } else {
                    self.cal_period(1);
                }
            }
            "<C-u>" => {
                if matches!(view, CalView::Day | CalView::Week) {
                    self.cal.slot = self.cal.slot.saturating_sub(4 * 60);
                    self.sync_slot_selection();
                } else {
                    self.cal_period(-1);
                }
            }
            "gg" => {
                self.cal.slot = 0;
                self.sync_slot_selection();
            }
            "G" => {
                self.cal.slot = 24 * 60 - step;
                self.sync_slot_selection();
            }
            "zz" => {
                let rph = self.cal.rows_per_hour.max(1);
                let vis = self.cal.grid_rows as u32 * 60 / rph;
                self.cal.scroll_min = self.cal.slot.saturating_sub(vis / 2) / 60 * 60;
            }
            "<Tab>" | "]e" | "n" => self.cycle_event(1),
            "<S-Tab>" | "[e" | "N" => self.cycle_event(-1),
            "o" | "a" => self.new_event(false, "", ""),
            "c" => self.set_layout(Layout::Cal),
            "O" => self.new_event(true, "", ""),
            "<CR>" | "K" | "i" => {
                if let Some(e) = self.cal_current_event() {
                    // Enter joins a video meeting; K and i always show the details
                    if seq != "<CR>" || !self.join_meeting(&e) {
                        self.popup = Popup::EventDetail(e);
                    }
                } else if matches!(view, CalView::Month | CalView::Year) && seq == "<CR>" {
                    self.set_cal_view(CalView::Day);
                }
            }
            "gx" => {
                if let Some(e) = self.cal_current_event() {
                    if !self.open_event_link(&e) {
                        self.notify("No link in this event", Level::Info);
                    }
                }
            }
            "e" => {
                let e = if view == CalView::Agenda { self.agenda_list().get(self.cal.agenda_sel).map(|x| x.1.clone()) } else { self.selected_event().cloned() };
                if let Some(e) = e {
                    self.edit_event(e);
                }
            }
            "dd" | "x" | "<Del>" => {
                let e = if view == CalView::Agenda { self.agenda_list().get(self.cal.agenda_sel).map(|x| x.1.clone()) } else { self.selected_event().cloned() };
                if let Some(e) = e {
                    if self.cal_by_id(&e.cal).map(|c| c.writable).unwrap_or(false) {
                        self.popup = Popup::Confirm(Confirm::DeleteEvent(e));
                    } else {
                        self.notify("This calendar is read-only", Level::Warn);
                    }
                }
            }
            "r" => self.cal.refresh_due = Some(Instant::now()),
            "q" => self.quit_hint(),
            _ => {}
        }
        self.dirty = true;
    }

    fn on_popup_key(&mut self, key: &str) {
        let popup = std::mem::replace(&mut self.popup, Popup::None);
        match popup {
            Popup::None => {}
            Popup::Help(scroll) => {
                // stop at the bottom, so k scrolls back up straight away
                let max = self.rects.help_max;
                let scroll = scroll.min(max);
                self.popup = Popup::Help(match key {
                    "j" | "<Down>" => (scroll + 1).min(max),
                    "k" | "<Up>" => scroll.saturating_sub(1),
                    "<C-d>" => (scroll + 10).min(max),
                    "<C-u>" => scroll.saturating_sub(10),
                    "gg" | "<Home>" => 0,
                    "G" | "<End>" => max,
                    _ => {
                        // any other key closes the help
                        self.popup = Popup::None;
                        return;
                    }
                });
            }
            Popup::EventDetail(e) => match key {
                "e" => self.edit_event(e),
                "x" | "d" | "<Del>" => {
                    if self.cal_by_id(&e.cal).map(|c| c.writable).unwrap_or(false) {
                        self.popup = Popup::Confirm(Confirm::DeleteEvent(e));
                    } else {
                        self.notify("This calendar is read-only", Level::Warn);
                    }
                }
                "gx" | "o" | "J" => {
                    if !self.open_event_link(&e) {
                        self.notify("No link in this event", Level::Info);
                        self.popup = Popup::EventDetail(e);
                    }
                }
                // Enter joins the meeting, if there is one, and closes
                "<CR>" => {
                    self.join_meeting(&e);
                }
                "q" | "<Esc>" | "K" => {}
                _ => self.popup = Popup::EventDetail(e),
            },
            Popup::Confirm(c) => match c {
                Confirm::Unsend { chat, text, nth, preview } => match key {
                    "y" | "<CR>" => self.chat_do_unsend(chat, text, nth),
                    "n" | "q" | "<Esc>" => {}
                    _ => self.popup = Popup::Confirm(Confirm::Unsend { chat, text, nth, preview }),
                },
                Confirm::Quit => {
                    if matches!(key, "y" | "<CR>" | "<C-c>") {
                        self.quit = true;
                    }
                }
                Confirm::DeleteEvent(e) => match key {
                    "y" | "<CR>" => {
                        if let Some(cl) = self.cal.client.as_mut() {
                            cl.delete(&e, false);
                            self.busy += 1;
                            self.cal.sel_event = None;
                        }
                    }
                    "a" if e.recurring => {
                        if let Some(cl) = self.cal.client.as_mut() {
                            cl.delete(&e, true);
                            self.busy += 1;
                            self.cal.sel_event = None;
                        }
                    }
                    "n" | "q" | "<Esc>" => {}
                    _ => self.popup = Popup::Confirm(Confirm::DeleteEvent(e)),
                },
                Confirm::Send(mut d) => match key {
                    // an out-of-date copy: y twice
                    "y" | "s" if d.stale.is_some() && !d.stale_ok => {
                        d.stale_ok = true;
                        self.notify("Check the warning — y again sends it anyway; D discards it", Level::Warn);
                        self.popup = Popup::Confirm(Confirm::Send(d));
                    }
                    "y" | "s" => self.send_draft(d, false),
                    "e" => {
                        let mut d = d;
                        d.original = compose::read_text(&d.path).unwrap_or_default();
                        d.fresh = false;
                        self.open_editor(EditorJob::Mail(d));
                    }
                    "m" => self.send_draft(d, true),
                    // a Mail draft not changed here: it's still in Mail, the copy isn't needed
                    "p" | "q" | "<Esc>" if d.meta.mail_draft.is_some() && compose::unchanged(&d) => {
                        compose::discard(&d.path);
                        self.notify("Not sent — the draft stays in Mail's Drafts", Level::Info);
                    }
                    "p" | "q" | "<Esc>" => self.notify(format!("Draft postponed — <Space>d to resume ({})", d.path.file_name().unwrap_or_default().to_string_lossy()), Level::Info),
                    "D" => {
                        compose::discard(&d.path);
                        let kept = if d.meta.mail_draft.is_some() { " (the Mail.app draft is kept)" } else { "" };
                        self.notify(format!("Draft discarded{kept}"), Level::Info);
                    }
                    _ => self.popup = Popup::Confirm(Confirm::Send(d)),
                },
            },
            Popup::Picker(mut p) => {
                let filtered = p.filtered();
                match key {
                    "<Esc>" | "<C-c>" => {
                        if let Some(name) = self.theme_before.take() {
                            self.set_theme(&name, false);
                        }
                    }
                    "<Down>" | "<C-n>" | "<C-j>" | "<Tab>" => {
                        p.sel = (p.sel + 1).min(filtered.len().saturating_sub(1));
                        self.popup = Popup::Picker(p);
                    }
                    "<Up>" | "<C-p>" | "<C-k>" | "<S-Tab>" => {
                        p.sel = p.sel.saturating_sub(1);
                        self.popup = Popup::Picker(p);
                    }
                    "<BS>" => {
                        p.query.pop();
                        p.sel = 0;
                        self.popup = Popup::Picker(p);
                    }
                    "<C-u>" => {
                        p.query.clear();
                        p.sel = 0;
                        self.popup = Popup::Picker(p);
                    }
                    "<C-s>" => match filtered.get(p.sel).map(|&i| p.items[i].value.clone()) {
                        Some(PickValue::Attachment(id, idx)) => {
                            // stay in the list to save more
                            self.save_attachments(&[(id, idx)]);
                            self.popup = Popup::Picker(p);
                        }
                        Some(PickValue::SaveAttachments(v)) => self.save_attachments(&v),
                        _ => self.popup = Popup::Picker(p),
                    },
                    "<CR>" => {
                        let typed_handle = p.title.starts_with("New message") && !p.query.trim().is_empty() && looks_like_handle(&p.query);
                        if typed_handle && (filtered.is_empty() || p.query.chars().filter(|c| c.is_ascii_digit()).count() >= 7 || p.query.contains('@')) {
                            return self.chat_start_new(&p.query);
                        }
                        let Some(&i) = filtered.get(p.sel) else {
                            self.popup = Popup::Picker(p);
                            return;
                        };
                        let v = p.items[i].value.clone();
                        if p.sticky {
                            if let Some(c) = p.items[i].checked.as_mut() {
                                *c = !*c;
                            }
                        }
                        let sticky = p.sticky;
                        if sticky {
                            self.popup = Popup::Picker(p);
                        }
                        self.pick(v);
                    }
                    k if k.chars().count() == 1 => {
                        p.query.push_str(k);
                        p.sel = 0;
                        self.popup = Popup::Picker(p);
                    }
                    "<Space>" => {
                        p.query.push(' ');
                        self.popup = Popup::Picker(p);
                    }
                    _ => self.popup = Popup::Picker(p),
                }
            }
        }
    }

    fn pick(&mut self, v: PickValue) {
        match v {
            PickValue::ChatReact(_) | PickValue::ChatMoreReactions | PickValue::ChatTo(_) | PickValue::ChatFile(_) | PickValue::ChatGo(_) => {
                self.chat_pick(v)
            }
            PickValue::Scope(s) => {
                if self.layout == Layout::Cal {
                    self.set_layout(Layout::Mail);
                }
                self.set_scope(s);
                self.focus = Focus::List;
            }
            PickValue::MoveTo(a, p) => self.do_move(a, p),
            PickValue::Draft(p) => self.open_postponed(&p),
            PickValue::Attachment(id, i) => self.open_attachment(id, i),
            PickValue::Link(u) => self.open_link(&u),
            PickValue::SaveAttachments(v) => self.save_attachments(&v),
            PickValue::MailDraft(id) => {
                if let Some(row) = self.mail.as_ref().and_then(|m| db::load_row(&m.conn, id).ok()) {
                    self.resume_mail_draft(row);
                }
            }
            PickValue::Outbox(id) => match outbox::cancel(&id) {
                Ok(q) => {
                    self.outbox_watch.retain(|w| w.id != id);
                    self.notify("Removed from outbox — draft reopened", Level::Ok);
                    if let Some(d) = q.draft.filter(|p| p.exists()).and_then(|p| compose::load_draft(&p).ok()) {
                        self.open_editor(EditorJob::Mail(d));
                    }
                }
                Err(e) => self.notify(format!("{e:#}"), Level::Warn),
            },
            PickValue::Theme(name) => {
                self.theme_before = None;
                self.set_theme(&name, true);
            }
            PickValue::Calendar(id) => {
                if !self.cal.hidden.remove(&id) {
                    self.cal.hidden.insert(id);
                }
                save_hidden(&self.cal.hidden);
            }
        }
    }

    fn on_input_key(&mut self, key: &str) {
        if self.mode == Mode::Command {
            match key {
                "<Tab>" | "<C-n>" | "<S-Tab>" | "<C-p>" => {
                    if self.cmd_sel.is_none() {
                        self.cmd_typed = self.input.clone();
                    }
                    let items = self.cmd_completions();
                    if items.is_empty() {
                        return;
                    }
                    let n = items.len();
                    let fwd = matches!(key, "<Tab>" | "<C-n>");
                    let i = match self.cmd_sel {
                        None if fwd => 0,
                        None => n - 1,
                        Some(i) if fwd => (i + 1) % n,
                        Some(i) => (i + n - 1) % n,
                    };
                    self.cmd_sel = Some(i);
                    self.input = items[i].0.clone();
                    return;
                }
                "<Up>" | "<Down>" => {
                    // history, filtered by what was typed
                    if self.hist_pos.is_none() {
                        self.cmd_typed = self.input.clone();
                    }
                    let typed = self.cmd_typed.clone();
                    let matches: Vec<usize> = (0..self.cmd_history.len()).filter(|&i| self.cmd_history[i].starts_with(&typed)).collect();
                    let cur = self.hist_pos.and_then(|p| matches.iter().position(|&i| i == p));
                    let next = match (key, cur) {
                        ("<Up>", None) => matches.last().copied(),
                        ("<Up>", Some(c)) => matches.get(c.saturating_sub(1)).copied(),
                        ("<Down>", Some(c)) if c + 1 < matches.len() => Some(matches[c + 1]),
                        _ => None,
                    };
                    self.hist_pos = next;
                    self.cmd_sel = None;
                    self.input = match next {
                        Some(i) => self.cmd_history[i].clone(),
                        None => typed,
                    };
                    return;
                }
                "<CR>" | "<Esc>" | "<C-c>" => {
                    self.cmd_sel = None;
                    self.hist_pos = None;
                }
                _ => {
                    // editing: start completing afresh
                    self.cmd_sel = None;
                    self.hist_pos = None;
                }
            }
        }
        match key {
            "<Esc>" | "<C-c>" => {
                if self.mode == Mode::Search && self.layout == Layout::Chat {
                    self.chat_live_filter("");
                } else if self.mode == Mode::Search {
                    if let Some(m) = self.mail.as_mut() {
                        m.filter.clear();
                    }
                    self.reload_list(false);
                }
                self.mode = Mode::Normal;
                self.input.clear();
            }
            "<CR>" => {
                let s = std::mem::take(&mut self.input);
                let was = self.mode;
                self.mode = Mode::Normal;
                if was == Mode::Command {
                    if !s.trim().is_empty() {
                        self.cmd_history.push(s.clone());
                    }
                    self.run_command(&s);
                } else if self.layout == Layout::Chat {
                    let n = self.chat.as_ref().map(|c| c.visible().len()).unwrap_or(0);
                    if !s.is_empty() {
                        self.notify(format!("{n} chats match “{s}” — Esc in the list clears"), Level::Info);
                    }
                } else {
                    let n = self.mail.as_ref().map(|m| m.rows.len()).unwrap_or(0);
                    if !s.is_empty() {
                        self.notify(format!("{n} matches for “{s}” — Esc clears"), Level::Info);
                    }
                }
            }
            "<BS>" => {
                if self.input.is_empty() {
                    if self.mode == Mode::Search && self.layout == Layout::Chat {
                        self.chat_live_filter("");
                    } else if self.mode == Mode::Search {
                        if let Some(m) = self.mail.as_mut() {
                            m.filter.clear();
                        }
                        self.reload_list(false);
                    }
                    self.mode = Mode::Normal;
                    return;
                }
                self.input.pop();
                self.live_search();
            }
            "<C-u>" => {
                self.input.clear();
                self.live_search();
            }
            "<C-w>" => {
                let t = self.input.trim_end().rfind(' ').map(|i| i + 1).unwrap_or(0);
                self.input.truncate(t);
                self.live_search();
            }
            "<Space>" => {
                self.input.push(' ');
                self.live_search();
            }
            k if k.chars().count() == 1 => {
                self.input.push_str(k);
                self.live_search();
            }
            _ => {}
        }
    }

    fn live_search(&mut self) {
        if self.mode != Mode::Search {
            return;
        }
        let q = self.input.clone();
        if self.layout == Layout::Chat {
            return self.chat_live_filter(&q);
        }
        if let Some(m) = self.mail.as_mut() {
            m.filter = q;
            m.sel = 0;
            m.offset = 0;
            m.reader = None;
            m.preview_due = Some(Instant::now() + Duration::from_millis(150));
        }
        self.reload_list(false);
    }

    /// What the `:` line could become: commands, or a command's arguments.
    pub fn cmd_completions(&self) -> Vec<(String, String)> {
        let typed = if self.cmd_sel.is_some() { self.cmd_typed.as_str() } else { self.input.as_str() };
        let typed = typed.trim_start();
        let ranked = |items: Vec<(String, String)>, q: &str| -> Vec<(String, String)> {
            let q = q.to_lowercase();
            let mut pre: Vec<_> = items.iter().filter(|(n, _)| n.to_lowercase().starts_with(&q)).cloned().collect();
            if q.is_empty() {
                return pre;
            }
            pre.extend(items.iter().filter(|(n, _)| !n.to_lowercase().starts_with(&q) && n.to_lowercase().contains(&q)).cloned());
            pre
        };
        match typed.split_once(' ') {
            None => ranked(EX_COMMANDS.iter().map(|(n, d)| (n.to_string(), d.to_string())).collect(), typed),
            Some((cmd, arg)) => {
                let args: Vec<(String, String)> = match cmd {
                    "theme" | "colorscheme" | "colo" => crate::theme::THEMES.iter().map(|(n, d)| (n.to_string(), d.to_string())).collect(),
                    "view" | "v" => ["day", "week", "month", "year", "agenda"].iter().map(|v| (v.to_string(), "calendar view".to_string())).collect(),
                    "mailbox" | "mb" | "go" => self
                        .mail
                        .as_ref()
                        .map(|m| m.sidebar.iter().filter(|s| matches!(s.kind, SideKind::Scope(_))).map(|s| (s.label.trim().to_string(), String::new())).collect())
                        .unwrap_or_default(),
                    _ => vec![],
                };
                ranked(args, arg.trim_start()).into_iter().map(|(n, d)| (format!("{cmd} {n}"), d)).collect()
            }
        }
    }

    pub fn run_command(&mut self, line: &str) {
        let line = line.trim();
        let (cmd, arg) = line.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
        match cmd {
            "" => {}
            "q" | "q!" | "qa" | "qa!" | "quit" | "wq" | "x" => self.quit = true,
            "write" | "compose" | "new" | "mail" if cmd != "mail" || !arg.is_empty() => {
                if self.mail.is_none() {
                    self.init_mail();
                }
                self.compose_new(arg)
            }
            "mail" | "m" => self.set_layout(Layout::Mail),
            "messages" | "msgs" | "imessage" | "texts" | "chat" | "chats" | "sms" => self.set_layout(Layout::Chat),
            "text" | "msg" if !arg.is_empty() => self.chat_start_new(arg),
            "attach" | "sendfile" => self.chat_send_file(arg),
            "cal" | "calendar" | "k" => self.set_layout(Layout::Cal),
            "split" | "vs" | "vsplit" | "sp" => self.set_layout(Layout::Split),
            "only" | "on" => self.set_layout(if self.focus == Focus::Cal { Layout::Cal } else { Layout::Mail }),
            "reply" => self.compose_reply("reply"),
            "replyall" => self.compose_reply("replyall"),
            "forward" | "fwd" => self.compose_reply("forward"),
            "sync" | "refresh" | "check" => self.check_mail(),
            "drafts" => self.open_drafts_picker(),
            "archive" => self.act_archive(),
            "delete" => self.act_delete(),
            "mb" | "mailbox" | "go" => {
                if arg.is_empty() {
                    self.open_mailbox_picker();
                } else {
                    let a = arg.to_lowercase();
                    let hit = self.mail.as_ref().and_then(|m| {
                        m.sidebar.iter().find_map(|s| match &s.kind {
                            SideKind::Scope(sc) if s.label.to_lowercase().contains(&a) => Some(sc.clone()),
                            _ => None,
                        })
                    });
                    match hit {
                        Some(s) => self.set_scope(s),
                        None => self.notify(format!("No mailbox matching '{arg}'"), Level::Warn),
                    }
                }
            }
            "s" | "search" | "find" => {
                if self.layout == Layout::Cal {
                    self.set_layout(Layout::Mail);
                }
                self.focus = Focus::List;
                self.set_scope(Scope::Everywhere);
                if let Some(m) = self.mail.as_mut() {
                    m.filter = arg.to_string();
                }
                self.reload_list(false);
            }
            "attachments" | "att" => self.toggle_att_filter(),
            "threads" => {
                if let Some(m) = self.mail.as_mut() {
                    m.threads = !m.threads;
                }
                self.reload_list(true);
            }
            "view" | "v" => match CalView::parse(arg) {
                Some(v) => {
                    if self.layout == Layout::Mail {
                        self.set_layout(Layout::Cal);
                    }
                    self.set_cal_view(v);
                }
                None => self.notify("view: day | week | month | year | agenda", Level::Warn),
            },
            "day" | "week" | "month" | "year" | "agenda" => {
                if self.layout == Layout::Mail {
                    self.set_layout(Layout::Cal);
                }
                self.set_cal_view(CalView::parse(cmd).unwrap());
            }
            "today" => {
                self.cal.cursor = Local::now().date_naive();
                self.after_cal_move();
            }
            "goto" | "date" => match NaiveDate::parse_from_str(arg, "%Y-%m-%d").or_else(|_| NaiveDate::parse_from_str(arg, "%m/%d/%Y")) {
                Ok(d) => {
                    if self.layout == Layout::Mail {
                        self.set_layout(Layout::Cal);
                    }
                    self.cal.cursor = d;
                    self.after_cal_move();
                }
                Err(_) => self.notify("goto YYYY-MM-DD", Level::Warn),
            },
            "event" | "ev" | "newevent" => self.new_event(false, arg, ""),
            "calendars" | "cals" => self.open_calendar_picker(),
            "outbox" => self.open_outbox_picker(),
            "undo" => {
                if !self.undo_send() {
                    self.undo_last();
                }
            }
            "theme" | "colorscheme" | "colo" | "themes" => {
                if arg.is_empty() {
                    self.open_theme_picker();
                } else {
                    self.set_theme(arg, true);
                }
            }
            "transparent" => {
                self.cfg.transparent = !self.cfg.transparent;
                self.theme.transparent = self.cfg.transparent;
            }
            "config" => {
                let p = Config::path();
                if !p.exists() {
                    let _ = std::fs::create_dir_all(p.parent().unwrap());
                    let _ = std::fs::write(&p, include_str!("../config.example.toml"));
                }
                self.editor_job = None;
                let _ = std::process::Command::new("open").arg("-t").arg(&p).status();
                self.notify(format!("Config: {} (restart to apply)", p.display()), Level::Info);
            }
            "herdr" => match crate::spawn_herdr_calendar_pane(&self.cfg) {
                Ok(()) => {
                    self.set_layout(Layout::Mail);
                    self.notify("Calendar opened in a herdr pane to the right", Level::Ok);
                }
                Err(e) => self.notify(format!("{e:#}"), Level::Error),
            },
            "h" | "help" => self.popup = Popup::Help(0),
            _ => self.notify(format!("Not an editor command: {line}"), Level::Error),
        }
        self.dirty = true;
    }
}

// ---------------------------------------------------------------------------

/// Remove the file of a draft that was prepared but never opened.
fn discard_unused(job: EditorJob) {
    match job {
        EditorJob::Mail(d) if d.fresh => compose::discard(&d.path),
        EditorJob::Event(d) => {
            let _ = std::fs::remove_file(&d.path);
        }
        _ => {}
    }
}

/// A phone number or an address, typed as a recipient.
fn looks_like_handle(s: &str) -> bool {
    let s = s.trim();
    if s.contains('@') {
        return s.contains('.') && !s.contains(' ');
    }
    let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
    digits >= 3 && s.chars().all(|c| c.is_ascii_digit() || " +-().".contains(c))
}

fn is_prefix(seq: &str) -> bool {
    matches!(seq, "g" | "d" | "z" | "Z" | "]" | "[" | "<C-w>" | "<Space>" | "<Space>q")
}

fn find_url(s: &str) -> Option<String> {
    let i = s.find("https://").or_else(|| s.find("http://"))?;
    let rest = &s[i..];
    let end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '"' || c == ')').unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

pub fn key_name(k: &KeyEvent) -> String {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
    let base = match k.code {
        KeyCode::Char(' ') => "Space".to_string(),
        KeyCode::Char(c) => {
            if ctrl || alt {
                c.to_ascii_lowercase().to_string()
            } else {
                return c.to_string();
            }
        }
        KeyCode::Enter => "CR".into(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Tab => "Tab".into(),
        KeyCode::BackTab => return "<S-Tab>".into(),
        KeyCode::Backspace => "BS".into(),
        KeyCode::Delete => "Del".into(),
        KeyCode::Up => "Up".into(),
        KeyCode::Down => "Down".into(),
        KeyCode::Left => "Left".into(),
        KeyCode::Right => "Right".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::PageUp => "PageUp".into(),
        KeyCode::PageDown => "PageDown".into(),
        _ => return String::new(),
    };
    let mut p = String::new();
    if ctrl {
        p.push_str("C-");
    }
    if alt {
        p.push_str("M-");
    }
    if shift && !matches!(k.code, KeyCode::Char(_)) {
        p.push_str("S-");
    }
    format!("<{p}{base}>")
}

fn wal_mtime() -> Option<std::time::SystemTime> {
    let p = db::db_path().with_file_name("Envelope Index-wal");
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn hidden_path() -> PathBuf {
    crate::config::data_dir().join("hidden_calendars.json")
}

fn load_hidden() -> HashSet<String> {
    std::fs::read_to_string(hidden_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_hidden(h: &HashSet<String>) {
    if let Ok(s) = serde_json::to_string(h) {
        let _ = std::fs::write(hidden_path(), s);
    }
}

/// `att:<message id>:<index>`, how the reader lists attachments among links.
fn attachment_ref(u: &str) -> Option<(i64, usize)> {
    let mut it = u.strip_prefix("att:")?.split(':');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// `:` commands offered in the command line popup: (name, what it does).
pub const EX_COMMANDS: &[(&str, &str)] = &[
    ("write", "new message (:write ada@example.com)"),
    ("reply", "reply to the selected message"),
    ("replyall", "reply to all"),
    ("forward", "forward the selected message"),
    ("archive", "archive the selected message"),
    ("delete", "delete the selected message"),
    ("drafts", "postponed and Mail drafts"),
    ("outbox", "messages waiting to be sent"),
    ("undo", "undo the last send, delete, archive, move, flag or read change"),
    ("sync", "check for new mail"),
    ("mailbox", "go to a mailbox (:mailbox work)"),
    ("search", "search all mail (:search budget)"),
    ("attachments", "only messages with attachments, on / off"),
    ("threads", "conversations on / off"),
    ("mail", "mail only"),
    ("messages", "Apple Messages"),
    ("text", "new text message (:text +1 555 123 4567)"),
    ("attach", "Messages: send a file to this chat (:attach ~/photo.jpg)"),
    ("cal", "calendar only"),
    ("split", "mail and calendar side by side"),
    ("only", "only the focused pane"),
    ("view", "calendar view: day week month year agenda"),
    ("today", "calendar: today"),
    ("goto", "calendar: a date (:goto 2026-12-25)"),
    ("event", "new event (:event Lunch tomorrow noon)"),
    ("calendars", "show / hide calendars"),
    ("theme", "colour scheme"),
    ("transparent", "terminal background on / off"),
    ("config", "edit the config file"),
    ("herdr", "calendar in a herdr pane"),
    ("help", "keys and commands"),
    ("quit", "quit termpost"),
];


/// The reader text position under screen cell (x, y).
fn reader_pos(r: &Reader, x: u16, y: u16) -> crate::readsel::Pos {
    let line = r.scroll + y.saturating_sub(r.origin.1) as usize;
    let line = line.min(r.plain.len().saturating_sub(1));
    let text = r.plain.get(line).map(|s| s.as_str()).unwrap_or("");
    let col = crate::readsel::col_at(text, x.saturating_sub(r.origin.0) as usize);
    crate::readsel::clamp(&r.plain, crate::readsel::Pos { line, col })
}
