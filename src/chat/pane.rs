//! The Messages pane: state and keys (drawing is in ui/chat.rs).

use super::{
    TAPBACKS,
    actions::{self, Which},
    contacts::{self, Book},
    db::{self, Chat, Msg},
};
use crate::{
    app::{App, AppMsg, Confirm, Layout, Level, Mode, PickItem, PickValue, Picker, Popup},
    editor::{Editor, Resp, VMode},
    mail::msg as mailmsg,
    util,
};
use rusqlite::Connection;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChatFocus {
    List,
    Thread,
    Input,
}

pub struct Thread {
    pub guid: String,
    pub msgs: Vec<Msg>,
    /// The chosen message (j / k); None follows the newest.
    pub sel: Option<usize>,
    pub limit: usize,
    /// Rows scrolled up from the bottom.
    pub scroll: usize,
    /// Bring the chosen message into view on the next draw.
    pub follow: bool,
    /// Set by the UI: the transcript's height and each message's rows.
    pub height: usize,
    pub total: usize,
    pub rows: Vec<(usize, usize)>,
    /// Text of thread originators that aren't loaded: guid → (who, text).
    pub quotes: HashMap<String, (String, String)>,
    pub opened: Instant,
    pub read_sent: bool,
}

pub struct ChatState {
    pub conn: Connection,
    pub book: Arc<Book>,
    pub chats: Vec<Chat>,
    pub sel: usize,
    pub offset: usize,
    pub filter: String,
    pub focus: ChatFocus,
    pub thread: Option<Thread>,
    pub input: Editor,
    /// Editing one of my messages: (its guid, text, nth); Enter applies the edit.
    pub editing: Option<(String, String, usize)>,
    /// A new conversation: the handle it goes to (no chat yet).
    pub new_to: Option<String>,
    pub reload_due: Option<Instant>,
    pub list_height: usize,
    /// Where chats are on screen (for clicks): (y, index into visible()).
    pub hits: Vec<(u16, usize)>,
    /// Conversations deleted with dd, waiting out the undo delay (newest last).
    pub deleting: Vec<(Chat, Instant)>,
}

const THREAD_PAGE: usize = 150;

impl ChatState {
    /// Indices of the chats shown (the `/` filter applied).
    pub fn visible(&self) -> Vec<usize> {
        let q = self.filter.to_lowercase();
        (0..self.chats.len())
            .filter(|&i| !self.deleting.iter().any(|(d, _)| d.guid == self.chats[i].guid))
            .filter(|&i| {
                if q.is_empty() {
                    return true;
                }
                let c = &self.chats[i];
                c.name.to_lowercase().contains(&q)
                    || c.handles.iter().any(|h| h.to_lowercase().contains(&q))
                    || c.last_text.to_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn selected(&self) -> Option<&Chat> {
        self.visible().get(self.sel).map(|&i| &self.chats[i])
    }

    pub fn thread_chat(&self) -> Option<&Chat> {
        let g = &self.thread.as_ref()?.guid;
        self.chats.iter().find(|c| &c.guid == g)
    }

    pub fn unread(&self) -> i64 {
        self.chats.iter().filter(|c| !self.deleting.iter().any(|(d, _)| d.guid == c.guid)).map(|c| c.unread).sum()
    }

    pub fn sender_name(&self, m: &Msg) -> String {
        if m.from_me { "You".into() } else { contacts::short_for(&self.book, &m.handle) }
    }

    pub fn input_text(&self) -> String {
        self.input.text().trim_end_matches('\n').to_string()
    }

    fn clear_input(&mut self) {
        self.input = Editor::new("");
        self.input.mode = VMode::Insert;
    }
}

/// For a message, which bubble it is in Messages' window.
fn which_of(msgs: &[Msg], i: usize) -> (String, usize) {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = norm(&msgs[i].text);
    let nth = msgs[i + 1..].iter().filter(|m| !m.is_system() && !m.unsent && norm(&m.text) == text).count();
    (msgs[i].text.clone(), nth)
}

impl App {
    pub fn init_chat(&mut self) {
        if self.chat.is_some() {
            return;
        }
        let conn = match db::open() {
            Ok(c) => c,
            Err(e) => {
                self.notify(format!("{e:#}"), Level::Error);
                return;
            }
        };
        let mut input = Editor::new("");
        input.mode = VMode::Normal;
        self.chat = Some(ChatState {
            conn,
            book: contacts::book(),
            chats: vec![],
            sel: 0,
            offset: 0,
            filter: String::new(),
            focus: ChatFocus::List,
            thread: None,
            input,
            editing: None,
            new_to: None,
            reload_due: None,
            list_height: 20,
            hits: vec![],
            deleting: vec![],
        });
        self.chat_reload();
        self.chat_load_thread();

        // watch Messages' database
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let Ok(c) = db::open() else { return };
            let wal = || std::fs::metadata(db::db_path().with_file_name("chat.db-wal")).and_then(|m| m.modified()).ok();
            let (mut v0, mut w0) = (db::data_version(&c), wal());
            loop {
                std::thread::sleep(Duration::from_millis(800));
                let (v, w) = (db::data_version(&c), wal());
                if v != v0 || w != w0 {
                    (v0, w0) = (v, w);
                    if tx.send(AppMsg::ChatChanged).is_err() {
                        break;
                    }
                }
            }
        });
    }

    /// Re-read the chat list (keeping the selection on the same chat).
    pub fn chat_reload(&mut self) {
        let Some(c) = self.chat.as_mut() else { return };
        let keep = c.selected().map(|x| x.guid.clone());
        c.book = contacts::book();
        match db::chats(&c.conn, &c.book) {
            Ok(v) => c.chats = v,
            Err(e) => {
                let msg = format!("Messages: {e:#}");
                self.notify(msg, Level::Error);
                return;
            }
        }
        if let Some(g) = keep {
            let vis = c.visible();
            if let Some(p) = vis.iter().position(|&i| c.chats[i].guid == g) {
                c.sel = p;
            }
        }
        let n = c.visible().len();
        c.sel = c.sel.min(n.saturating_sub(1));
        self.dirty = true;
    }

    /// Load (or refresh) the messages of the selected chat.
    pub fn chat_load_thread(&mut self) {
        let Some(c) = self.chat.as_mut() else { return };
        let Some(chat) = c.selected().cloned() else {
            c.thread = None;
            return;
        };
        let same = c.thread.as_ref().map(|t| t.guid == chat.guid).unwrap_or(false);
        let limit = if same { c.thread.as_ref().unwrap().limit } else { THREAD_PAGE };
        let msgs = db::messages(&c.conn, &chat, limit, &c.book).unwrap_or_default();
        // thread originators outside the loaded window
        let mut quotes = HashMap::new();
        for m in &msgs {
            if !m.reply_to.is_empty() && !msgs.iter().any(|x| x.guid == m.reply_to) {
                if let Some((text, me, h)) = db::text_by_guid(&c.conn, &m.reply_to) {
                    let who = if me { "You".to_string() } else { contacts::short_for(&c.book, &h) };
                    quotes.insert(m.reply_to.clone(), (who, text));
                }
            }
        }
        if same {
            let t = c.thread.as_mut().unwrap();
            // keep the chosen message (by guid) if it's still there
            let sel_guid = t.sel.and_then(|i| t.msgs.get(i)).map(|m| m.guid.clone());
            let grew = msgs.len() > t.msgs.len() && msgs.first().map(|m| &m.guid) == t.msgs.first().map(|m| &m.guid);
            t.msgs = msgs;
            t.quotes = quotes;
            t.sel = sel_guid.and_then(|g| t.msgs.iter().position(|m| m.guid == g));
            if grew && t.scroll == 0 {
                t.follow = true;
            }
        } else {
            c.thread = Some(Thread {
                guid: chat.guid.clone(),
                msgs,
                sel: None,
                limit,
                scroll: 0,
                follow: true,
                height: 20,
                total: 0,
                rows: vec![],
                quotes,
                opened: Instant::now(),
                read_sent: false,
            });
            c.editing = None;
        }
    }

    /// A click: a chat in the list, the conversation, or the message field.
    pub fn chat_click(&mut self, x: u16, y: u16) {
        let (list, thread) = (self.rects.chat_list, self.rects.chat_thread);
        let Some(c) = self.chat.as_mut() else { return };
        if list.width > 0 && x >= list.x && x < list.x + list.width {
            if let Some(&(_, k)) = c.hits.iter().find(|(yy, _)| y == *yy || y == *yy + 1) {
                c.sel = k;
                c.new_to = None;
                self.chat_load_thread();
            }
            return self.chat_focus(ChatFocus::List);
        }
        let input_h = (c.input.layout().len().clamp(1, 6) + 2) as u16;
        if y >= thread.y + thread.height.saturating_sub(input_h) {
            self.chat_focus(ChatFocus::Input)
        } else {
            self.chat_focus(ChatFocus::Thread)
        }
    }

    pub(crate) fn chat_move(&mut self, d: i64) {
        let Some(c) = self.chat.as_mut() else { return };
        let n = c.visible().len() as i64;
        if n == 0 {
            return;
        }
        c.sel = (c.sel as i64 + d).clamp(0, n - 1) as usize;
        c.new_to = None;
        self.chat_load_thread();
    }

    fn chat_move_msg(&mut self, d: i64) {
        let Some(t) = self.chat.as_mut().and_then(|c| c.thread.as_mut()) else { return };
        let bubbles: Vec<usize> = (0..t.msgs.len()).filter(|&i| !t.msgs[i].is_system()).collect();
        if bubbles.is_empty() {
            return;
        }
        let cur = t.sel.and_then(|s| bubbles.iter().position(|&i| i == s)).unwrap_or(bubbles.len()) as i64;
        let next = cur + d;
        if next < 0 {
            // at the top: load older messages
            if t.msgs.len() >= t.limit {
                t.limit += THREAD_PAGE;
                let keep = bubbles.first().map(|&i| t.msgs[i].guid.clone());
                self.chat_load_thread();
                if let Some(t) = self.chat.as_mut().and_then(|c| c.thread.as_mut()) {
                    t.sel = keep.and_then(|g| t.msgs.iter().position(|m| m.guid == g));
                    t.follow = true;
                }
            }
            return;
        }
        if next as usize >= bubbles.len() {
            t.sel = None;
            t.scroll = 0;
        } else {
            t.sel = Some(bubbles[next as usize]);
        }
        t.follow = true;
    }

    pub(crate) fn chat_scroll(&mut self, d: i64) {
        let Some(t) = self.chat.as_mut().and_then(|c| c.thread.as_mut()) else { return };
        let max = t.total.saturating_sub(t.height) as i64;
        t.scroll = (t.scroll as i64 + d).clamp(0, max.max(0)) as usize;
        t.follow = false;
    }

    pub fn chat_focus(&mut self, f: ChatFocus) {
        let Some(c) = self.chat.as_mut() else { return };
        if f == ChatFocus::Input && c.input.mode == VMode::Normal && c.input_text().is_empty() {
            c.input.mode = VMode::Insert;
        }
        c.focus = f;
        if f != ChatFocus::List {
            if let Some(t) = c.thread.as_mut() {
                t.opened = t.opened.min(Instant::now());
            }
        }
    }

    /// Keys while the message field has focus; false = not for the field.
    pub fn chat_input_key(&mut self, key: &str) -> bool {
        let Some(c) = self.chat.as_mut() else { return false };
        if c.focus != ChatFocus::Input {
            return false;
        }
        let mode = c.input.mode;
        match key {
            "<CR>" if matches!(mode, VMode::Insert | VMode::Normal) && c.input.prompt.is_none() => {
                self.chat_submit();
                return true;
            }
            "<M-CR>" | "<C-j>" | "<S-CR>" if mode == VMode::Insert => {
                c.input.key("<CR>");
                return true;
            }
            "<Esc>" if mode == VMode::Normal && c.input.prompt.is_none() => {
                let cancelled = c.editing.take().is_some();
                if cancelled {
                    c.clear_input();
                    c.input.mode = VMode::Normal;
                }
                c.focus = ChatFocus::Thread;
                if cancelled {
                    self.notify("Edit cancelled", Level::Info);
                }
                return true;
            }
            "<C-c>" => {
                c.editing = None;
                c.clear_input();
                c.input.mode = VMode::Normal;
                c.focus = ChatFocus::Thread;
                return true;
            }
            ":" if mode == VMode::Normal && c.input.prompt.is_none() => {
                self.mode = Mode::Command;
                self.input.clear();
                return true;
            }
            "<Tab>" if mode == VMode::Normal => {
                c.focus = ChatFocus::List;
                return true;
            }
            _ => {}
        }
        if mode == VMode::Normal && key.starts_with("<Space>") || (mode == VMode::Normal && key == "<Space>") {
            return false;
        }
        match c.input.key(key) {
            Resp::Handled => {}
            Resp::Ex(_) => {}
            Resp::Unhandled => return false,
        }
        if let Some((m, err)) = c.input.msg.take() {
            self.notify(m, if err { Level::Error } else { Level::Info });
        }
        true
    }

    /// Enter in the message field: send, or apply an edit.
    fn chat_submit(&mut self) {
        let Some(c) = self.chat.as_mut() else { return };
        let text = c.input_text();
        if text.trim().is_empty() {
            return;
        }
        if let Some((_, orig, nth)) = c.editing.take() {
            let Some(chat) = c.thread_chat().cloned() else { return };
            c.clear_input();
            return self.spawn_action("Edited", move || {
                actions::edit(&chat, &Which { text: &orig, nth }, &text)?;
                Ok(String::new())
            });
        }
        if let Some(to) = c.new_to.clone() {
            c.clear_input();
            c.new_to = None;
            let label = format!("Sent to {}", contacts::name_for(&c.book, &to));
            return self.spawn_action(&label, move || {
                actions::send_new(&to, &text)?;
                Ok(String::new())
            });
        }
        let Some(chat) = c.selected().cloned() else { return };
        c.clear_input();
        if let Some(t) = c.thread.as_mut() {
            t.sel = None;
            t.scroll = 0;
            t.follow = true;
        }
        let label = format!("Sent to {}", chat.name);
        self.spawn_action(&label, move || {
            actions::send(&chat, &text, false)?;
            Ok(String::new())
        });
    }

    fn chat_selected_msg(&self) -> Option<(Chat, Msg, String, usize)> {
        let c = self.chat.as_ref()?;
        let t = c.thread.as_ref()?;
        let i = t.sel.or_else(|| t.msgs.iter().rposition(|m| !m.is_system()))?;
        let chat = c.thread_chat()?.clone();
        let (text, nth) = which_of(&t.msgs, i);
        Some((chat, t.msgs[i].clone(), text, nth))
    }

    fn chat_react_picker(&mut self) {
        let Some((_, m, ..)) = self.chat_selected_msg() else { return };
        if m.unsent {
            return self.notify("That message was unsent", Level::Info);
        }
        let mine: Vec<&str> = m.reactions.iter().filter(|r| r.from.is_empty()).map(|r| r.emoji.as_str()).collect();
        let mut items: Vec<PickItem> = TAPBACKS
            .iter()
            .map(|(_, emoji, name)| PickItem {
                label: format!("{emoji}  {name}"),
                detail: if mine.contains(emoji) { "yours · choose again to remove".into() } else { String::new() },
                icon: "",
                value: PickValue::ChatReact(name.to_string()),
                checked: None,
            })
            .collect();
        items.push(PickItem {
            label: "Other emoji…".into(),
            detail: "your recent tapback emoji".into(),
            icon: "󰞅",
            value: PickValue::ChatMoreReactions,
            checked: None,
        });
        let who = if m.from_me { "your message".to_string() } else { self.chat.as_ref().map(|c| c.sender_name(&m)).unwrap_or_default() + "'s message" };
        self.popup = Popup::Picker(Picker { title: format!("React to {who}"), items, query: String::new(), sel: 0, sticky: false });
    }

    pub fn chat_pick(&mut self, v: PickValue) {
        match v {
            PickValue::ChatReact(action) => {
                let Some((chat, _, text, nth)) = self.chat_selected_msg() else { return };
                self.spawn_action(&format!("Reacted {}", TAPBACKS.iter().find(|t| t.2 == action).map(|t| t.1).unwrap_or(&action)), move || {
                    actions::react(&chat, &Which { text: &text, nth }, &action)?;
                    Ok(String::new())
                });
            }
            PickValue::ChatMoreReactions => {
                let Some((chat, _, text, nth)) = self.chat_selected_msg() else { return };
                self.notify("Asking Messages for your recent emoji…", Level::Info);
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let r = actions::message_actions(&chat, &Which { text: &text, nth }).map_err(|e| format!("{e:#}"));
                    let _ = tx.send(AppMsg::ChatActions(r));
                });
            }
            PickValue::ChatTo(handle) => self.chat_start_new(&handle),
            PickValue::ChatFile(p) => self.open_path_notify(&p),
            PickValue::ChatGo(guid) => {
                if let Some(c) = self.chat.as_mut() {
                    c.filter.clear();
                    if let Some(p) = c.chats.iter().position(|x| x.guid == guid) {
                        c.sel = p;
                    }
                }
                self.chat_load_thread();
                self.chat_focus(ChatFocus::Thread);
            }
            _ => {}
        }
    }

    /// The emoji Messages offers as tapbacks on the chosen message.
    pub fn chat_emoji_picker(&mut self, acts: Vec<String>) {
        let classic: Vec<&str> = TAPBACKS.iter().map(|t| t.2).collect();
        let items: Vec<PickItem> = acts
            .into_iter()
            .filter(|a| !classic.contains(&a.as_str()) && a.chars().count() <= 3 && !a.chars().all(|c| c.is_ascii()))
            .map(|a| PickItem { label: a.clone(), detail: String::new(), icon: "", value: PickValue::ChatReact(a), checked: None })
            .collect();
        if items.is_empty() {
            return self.notify("Messages offers no other emoji here — add some as tapbacks in Messages first", Level::Info);
        }
        self.popup = Popup::Picker(Picker { title: "React with".into(), items, query: String::new(), sel: 0, sticky: false });
    }

    fn chat_new_picker(&mut self) {
        let Some(c) = self.chat.as_ref() else { return };
        let mut items: Vec<PickItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (h, _) in db::known_handles(&c.conn) {
            if !seen.insert(contacts::key(&h)) {
                continue;
            }
            let Some(p) = c.book.get(&h) else { continue };
            items.push(PickItem { label: p.name.clone(), detail: contacts::pretty_handle(&h), icon: "󰀄", value: PickValue::ChatTo(h), checked: None });
        }
        for p in &c.book.people {
            for h in &p.handles {
                if seen.insert(contacts::key(h)) {
                    items.push(PickItem { label: p.name.clone(), detail: contacts::pretty_handle(h), icon: "󰀄", value: PickValue::ChatTo(h.clone()), checked: None });
                }
            }
        }
        self.popup = Popup::Picker(Picker {
            title: "New message to (name, number or address)".into(),
            items,
            query: String::new(),
            sel: 0,
            sticky: false,
        });
    }

    /// Go to the chat with `handle`, or start a new one.
    pub fn chat_start_new(&mut self, handle: &str) {
        let handle = handle.trim().to_string();
        if handle.is_empty() {
            return;
        }
        if self.layout != Layout::Chat {
            self.set_layout(Layout::Chat);
        }
        let Some(c) = self.chat.as_mut() else { return };
        c.filter.clear();
        let k = contacts::key(&handle);
        if let Some(p) = c.chats.iter().position(|x| !x.group && x.handles.iter().any(|h| contacts::key(h) == k)) {
            c.sel = p;
            c.new_to = None;
            self.chat_load_thread();
        } else {
            c.new_to = Some(handle);
            c.thread = None;
        }
        self.chat_focus(ChatFocus::Input);
    }

    fn chat_attachments(&mut self, save: bool) {
        let Some((_, m, ..)) = self.chat_selected_msg() else { return };
        let mut atts: Vec<_> = m.atts.iter().filter(|a| a.path.exists()).cloned().collect();
        let urls = util::find_urls(&m.text).into_iter().map(|(a, b)| m.text[a..b].to_string()).collect::<Vec<_>>();
        if save {
            if atts.is_empty() {
                return self.notify("No attachments on this message", Level::Info);
            }
            let dir = mailmsg::downloads_dir(&self.cfg);
            let mut n = 0;
            let mut last = String::new();
            for a in &atts {
                let dest = mailmsg::free_path(&dir, &a.name, Some(&a.path));
                if dest.exists() {
                    n += 1; // already there
                    continue;
                }
                if std::fs::create_dir_all(&dir).is_ok() && std::fs::copy(&a.path, &dest).is_ok() {
                    n += 1;
                    last = a.name.clone();
                }
            }
            let place = util::home_short(&dir);
            return match n {
                0 => self.notify("Couldn't save the attachments", Level::Error),
                1 if !last.is_empty() => self.notify(format!("Saved {last} to {place}"), Level::Ok),
                _ => self.notify(format!("Saved {n} attachments to {place}"), Level::Ok),
            };
        }
        match (atts.len(), urls.len()) {
            (0, 0) => {
                if m.atts.is_empty() {
                    self.notify("Nothing to open in this message", Level::Info)
                } else {
                    self.notify("That attachment isn't downloaded — open the chat in Messages to get it", Level::Info)
                }
            }
            (1, 0) => {
                let p = atts.remove(0).path;
                self.open_path_notify(&p)
            }
            (0, 1) => self.open_link(&urls[0]),
            _ => {
                let mut items: Vec<PickItem> = atts
                    .iter()
                    .map(|a| PickItem { label: a.name.clone(), detail: util::human_size(a.size), icon: "󰁦", value: PickValue::ChatFile(a.path.clone()), checked: None })
                    .collect();
                items.extend(urls.iter().map(|u| PickItem { label: util::link_display(u), detail: String::new(), icon: "󰌹", value: PickValue::Link(u.clone()), checked: None }));
                self.popup = Popup::Picker(Picker { title: "Open".into(), items, query: String::new(), sel: 0, sticky: false });
            }
        }
    }

    fn open_path_notify(&mut self, p: &PathBuf) {
        if let Err(e) = crate::mail::actions::open_path(p) {
            self.notify(format!("Couldn't open it: {e:#}"), Level::Error);
        }
    }

    /// dd: take the chat off the list now; Messages deletes it once the undo
    /// delay is over (u brings it back until then).
    fn chat_delete(&mut self) {
        let delay = self.cfg.messages_delete_delay;
        let Some(c) = self.chat.as_mut() else { return };
        let Some(chat) = c.selected().cloned() else { return };
        let name = chat.name.clone();
        c.deleting.push((chat, Instant::now() + Duration::from_secs(delay)));
        let n = c.visible().len();
        c.sel = c.sel.min(n.saturating_sub(1));
        c.thread = None;
        self.chat_load_thread();
        self.notify(format!("Deleting “{}” in {delay}s — u to undo", util::trunc(&name, 40)), Level::Info);
    }

    fn chat_undo_delete(&mut self) {
        let Some(c) = self.chat.as_mut() else { return };
        let Some((chat, _)) = c.deleting.pop() else {
            return self.notify("Nothing to undo", Level::Info);
        };
        let vis = c.visible();
        if let Some(p) = vis.iter().position(|&i| c.chats[i].guid == chat.guid) {
            c.sel = p;
        }
        c.thread = None;
        self.chat_load_thread();
        self.notify(format!("Kept “{}”", util::trunc(&chat.name, 40)), Level::Info);
    }

    /// Seconds until the next pending delete, for the statusline.
    pub fn chat_delete_countdown(&self) -> Option<u64> {
        let c = self.chat.as_ref()?;
        let (_, due) = c.deleting.last()?;
        Some(due.saturating_duration_since(Instant::now()).as_secs() + 1)
    }

    /// Carry out the deletes whose delay is over (all of them when `all`).
    pub fn chat_run_deletes(&mut self, all: bool) {
        let now = Instant::now();
        let Some(c) = self.chat.as_mut() else { return };
        let (due, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut c.deleting).into_iter().partition(|(_, t)| all || *t <= now);
        c.deleting = keep;
        for (chat, _) in due {
            if all {
                // quitting: do it now, before termpost exits
                let _ = actions::delete_chat(&chat);
                continue;
            }
            let label = format!("Deleted “{}” (Messages keeps it in Recently Deleted for 30 days)", util::trunc(&chat.name, 30));
            self.spawn_action(&label, move || {
                actions::delete_chat(&chat)?;
                Ok(String::new())
            });
        }
    }

    fn chat_toggle_read(&mut self) {
        let Some(c) = self.chat.as_mut() else { return };
        let Some(chat) = (if c.focus == ChatFocus::List { c.selected() } else { c.thread_chat() }).cloned() else { return };
        let read = chat.unread > 0;
        // optimistic: the database catches up when Messages has done it
        if let Some(x) = c.chats.iter_mut().find(|x| x.guid == chat.guid) {
            x.unread = if read { 0 } else { x.unread.max(1) };
        }
        if let Some(t) = c.thread.as_mut().filter(|t| t.guid == chat.guid) {
            t.read_sent = true;
        }
        self.spawn_action(if read { "Marked read" } else { "Marked unread" }, move || {
            actions::set_read(&chat, read)?;
            Ok(String::new())
        });
    }

    fn chat_edit(&mut self) {
        let Some((_, m, text, nth)) = self.chat_selected_msg() else { return };
        if !m.from_me || m.unsent || m.text.is_empty() {
            return self.notify("You can edit your own text messages", Level::Info);
        }
        if chrono::Utc::now().timestamp() - m.ts > 15 * 60 {
            return self.notify("Messages only allows edits within 15 minutes of sending", Level::Warn);
        }
        let Some(c) = self.chat.as_mut() else { return };
        c.input = Editor::new(&m.text);
        c.input.mode = VMode::Insert;
        let last = c.input.lines.len() - 1;
        c.input.set_cursor(last, usize::MAX);
        c.input.start_insert_at_eol();
        c.editing = Some((m.guid.clone(), text, nth));
        c.focus = ChatFocus::Input;
        self.notify("Editing — Enter saves the edit, Esc Esc cancels", Level::Info);
    }

    fn chat_unsend(&mut self) {
        let Some((chat, m, text, nth)) = self.chat_selected_msg() else { return };
        if !m.from_me || m.unsent {
            return self.notify("You can unsend your own messages", Level::Info);
        }
        if chrono::Utc::now().timestamp() - m.ts > 2 * 60 {
            return self.notify("Messages only allows unsending within 2 minutes", Level::Warn);
        }
        self.popup = Popup::Confirm(Confirm::Unsend { chat, text, nth, preview: util::trunc(&m.text.replace('\n', " "), 40) });
    }

    pub fn chat_do_unsend(&mut self, chat: Chat, text: String, nth: usize) {
        self.spawn_action("Unsent", move || {
            actions::unsend(&chat, &Which { text: &text, nth })?;
            Ok(String::new())
        });
    }

    /// `:attach <path>`: send a file to the open chat.
    pub fn chat_send_file(&mut self, path: &str) {
        let p = crate::mail::compose::expand(path.trim());
        if !p.is_file() {
            return self.notify(format!("No such file: {path}"), Level::Error);
        }
        let Some(chat) = self.chat.as_ref().and_then(|c| c.selected()).cloned() else {
            return self.notify("Open a chat first", Level::Info);
        };
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.spawn_action(&format!("Sent {name} to {}", chat.name), move || {
            actions::send(&chat, &p.to_string_lossy(), true)?;
            Ok(String::new())
        });
    }

    pub fn chat_key(&mut self, seq: &str, count: usize) {
        let Some(c) = self.chat.as_ref() else { return };
        let focus = c.focus;
        let n = count as i64;
        let half = (c.thread.as_ref().map(|t| t.height).unwrap_or(20) / 2).max(1) as i64;
        // keys that work in both the list and the conversation
        match seq {
            "i" | "a" | "o" | "A" | "I" => return self.chat_focus(ChatFocus::Input),
            "w" | "<C-n>" => return self.chat_new_picker(),
            "U" => return self.chat_toggle_read(),
            "/" => {
                self.mode = Mode::Search;
                self.input = c.filter.clone();
                return;
            }
            "<Tab>" => {
                let next = match focus {
                    ChatFocus::List => ChatFocus::Thread,
                    ChatFocus::Thread => ChatFocus::Input,
                    ChatFocus::Input => ChatFocus::List,
                };
                return self.chat_focus(next);
            }
            "c" => return self.set_layout(Layout::Cal),
            "M" => return self.set_layout(Layout::Mail),
            _ => {}
        }
        match focus {
            ChatFocus::List => match seq {
                "j" | "<Down>" => self.chat_move(n),
                "k" | "<Up>" => self.chat_move(-n),
                "gg" | "<Home>" => self.chat_move(-100_000),
                "G" | "<End>" => self.chat_move(100_000),
                "<C-d>" | "<PageDown>" => self.chat_move(half),
                "<C-u>" | "<PageUp>" => self.chat_move(-half),
                "l" | "<CR>" | "<Right>" => self.chat_focus(ChatFocus::Thread),
                "dd" | "<Del>" => self.chat_delete(),
                "u" => self.chat_undo_delete(),
                "<Esc>" => {
                    if let Some(c) = self.chat.as_mut() {
                        if !c.filter.is_empty() {
                            c.filter.clear();
                            self.chat_reload();
                            self.chat_load_thread();
                        }
                    }
                }
                _ => {}
            },
            ChatFocus::Thread => match seq {
                "j" | "<Down>" => self.chat_move_msg(n),
                "k" | "<Up>" => self.chat_move_msg(-n),
                "G" | "<End>" => self.chat_move_msg(1_000_000),
                "gg" | "<Home>" => {
                    if let Some(t) = self.chat.as_mut().and_then(|c| c.thread.as_mut()) {
                        t.sel = t.msgs.iter().position(|m| !m.is_system());
                        t.follow = true;
                    }
                }
                "<C-d>" | "<PageDown>" => self.chat_scroll(-half),
                "<C-u>" | "<PageUp>" => self.chat_scroll(half),
                "<C-e>" => self.chat_scroll(-1),
                "<C-y>" => self.chat_scroll(1),
                "h" | "<Esc>" | "<Left>" | "q" => self.chat_focus(ChatFocus::List),
                "t" | "+" => self.chat_react_picker(),
                "e" => self.chat_edit(),
                "u" => self.chat_unsend(),
                "<CR>" | "gx" | "O" => self.chat_attachments(false),
                "D" => self.chat_attachments(true),
                "r" | "R" => self.notify(
                    "Replying in a thread isn't possible in the background — press i to reply in the chat, or reply in Messages",
                    Level::Info,
                ),
                _ => {}
            },
            ChatFocus::Input => {}
        }
    }

    pub fn chat_tick(&mut self) {
        let now = Instant::now();
        if self.chat.as_ref().map(|c| c.deleting.iter().any(|(_, t)| *t <= now)).unwrap_or(false) {
            self.chat_run_deletes(false);
        }
        let Some(c) = self.chat.as_mut() else { return };
        if c.reload_due.map(|t| now >= t).unwrap_or(false) {
            c.reload_due = None;
            self.chat_reload();
            self.chat_load_thread();
        }
        // mark read once a conversation has been open (not just previewed)
        let delay = self.cfg.mark_read_delay_ms;
        let Some(c) = self.chat.as_mut() else { return };
        if !self.cfg.messages_mark_read || delay < 0 || self.layout != Layout::Chat || c.focus == ChatFocus::List {
            return;
        }
        let Some(chat) = c.thread_chat().cloned() else { return };
        let Some(t) = c.thread.as_mut() else { return };
        if t.read_sent || chat.unread == 0 || now.duration_since(t.opened) < Duration::from_millis(delay.max(800) as u64) {
            return;
        }
        t.read_sent = true;
        if let Some(x) = c.chats.iter_mut().find(|x| x.guid == chat.guid) {
            x.unread = 0;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Err(e) = actions::set_read(&chat, true) {
                let _ = tx.send(AppMsg::Action { label: "Mark read".into(), result: Err(format!("{e:#}")) });
            }
        });
    }

    /// `<Space><Space>` in Messages: jump to a chat by name.
    pub fn open_chat_picker(&mut self) {
        let Some(c) = self.chat.as_ref() else { return };
        let items = c
            .chats
            .iter()
            .map(|x| PickItem {
                label: x.name.clone(),
                detail: if x.unread > 0 { format!("{} unread", x.unread) } else { util::list_date(x.last_ts) },
                icon: if x.group { "󰡉" } else { "󰀄" },
                value: PickValue::ChatGo(x.guid.clone()),
                checked: None,
            })
            .collect();
        self.popup = Popup::Picker(Picker { title: "Go to chat".into(), items, query: String::new(), sel: 0, sticky: false });
    }

    /// The `/` filter on the chat list, as it's typed.
    pub fn chat_live_filter(&mut self, q: &str) {
        let Some(c) = self.chat.as_mut() else { return };
        c.filter = q.to_string();
        c.sel = 0;
        c.offset = 0;
        self.chat_load_thread();
    }
}
