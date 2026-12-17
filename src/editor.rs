//! A small vim-style editor for the compose pane.
//!
//! Normal, Insert, Replace, Visual and Visual-line modes; counts, registers,
//! operators (`d c y gu gU g~`) with motions and text objects, `.` repeat,
//! undo/redo, `/` search, `:` commands, and header-aware completion
//! (addresses on To/Cc/Bcc, files on Attach, calendars on Calendar).
//!
//! The editor knows nothing about mail: it edits lines of text and reports
//! `:w`, `:wq`, `:q`… back to the app as [`Ex`] values.

use std::collections::HashMap;
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VMode {
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
}

impl VMode {
    pub fn label(self) -> &'static str {
        match self {
            VMode::Normal => "NORMAL",
            VMode::Insert => "INSERT",
            VMode::Replace => "REPLACE",
            VMode::Visual => "VISUAL",
            VMode::VisualLine => "V-LINE",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub y: usize,
    pub x: usize,
}

const fn pos(y: usize, x: usize) -> Pos {
    Pos { y, x }
}

/// What the app should do after a `:` command.
#[derive(Debug, PartialEq, Eq)]
pub enum Ex {
    Write,
    WriteQuit,
    Quit,
    QuitForce,
    /// Reload the file from disk, dropping changes (`:e!`).
    Reload,
    /// Continue in the external editor (`:nvim`).
    External,
    /// Not an editor command: hand it to the app (`:theme nord`).
    App(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Resp {
    Handled,
    /// The editor doesn't use this key here; the app may (leader, pane moves).
    Unhandled,
    Ex(Ex),
}

pub struct Prompt {
    /// ':' command, '/' or '?' search
    pub kind: char,
    pub text: String,
}

/// Completion source for a header field ("to", "attach", …).
#[derive(Clone, Default)]
pub struct Completer {
    pub items: Vec<String>,
    /// Comma-separated list (addresses): complete the last entry, add ", ".
    pub list: bool,
    /// Complete file system paths instead of `items`.
    pub paths: bool,
}

pub struct Completion {
    pub start: Pos,
    pub items: Vec<String>,
    pub sel: Option<usize>,
    list: bool,
    paths: bool,
}

/// One screen row of a soft-wrapped line: chars `start..end` of line `y`.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub y: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Default)]
struct Reg {
    text: String,
    linewise: bool,
}

#[derive(Clone)]
struct Snap {
    lines: Vec<Vec<char>>,
    cur: Pos,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Delete,
    Change,
    Yank,
    Lower,
    Upper,
    Toggle,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mot {
    Left,
    Right,
    Up,
    Down,
    VisUp,
    VisDown,
    WordF(bool),
    WordB(bool),
    WordE(bool),
    LineStart,
    FirstNonBlank,
    LineEnd,
    Top,
    Bottom,
    Find(char, char),
    RepeatFind(bool),
    Match,
    ParaF,
    ParaB,
    SearchNext(bool),
    SearchWord(bool),
    Underscore,
    NextLine,
    PrevLine,
    ScreenTop,
    ScreenMid,
    ScreenBot,
    /// Where a flash jump chose.
    Jump,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Excl,
    Incl,
    Line,
}

#[derive(Clone, Copy, Debug)]
enum Range {
    Chars(Pos, Pos),
    Lines(usize, usize),
}

#[derive(Debug)]
enum Target {
    Motion(Mot),
    Obj(bool, char),
    Lines,
    Simple(String, Option<char>),
}

#[derive(Debug)]
struct Cmd {
    reg: Option<char>,
    count: Option<usize>,
    op: Option<Op>,
    target: Target,
}

enum Parse {
    More,
    Bad,
    Pass,
    Cmd(Cmd),
}

pub fn char_width(c: char) -> usize {
    if c == '\t' { 4 } else { c.width().unwrap_or(1) }
}

fn cls(c: char, big: bool) -> u8 {
    if c == '\n' || c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        2
    } else {
        1
    }
}

/// `y` copies to the system clipboard too (config `yank_to_clipboard`).
pub static YANK_TO_CLIPBOARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// `s` jumps like flash.nvim (config `flash`); false = vim's `s` (substitute a character).
pub static FLASH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Labels, in the order the nearest matches get them (flash.nvim's).
const FLASH_LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// A flash jump in progress: `s`, then characters to search for on screen,
/// then a match's label to jump there.
pub struct Flash {
    pub pat: Vec<char>,
    /// Matches on screen, nearest first: where they start, and their label.
    pub matches: Vec<(Pos, Option<char>)>,
    /// What was typed before `s` (an operator, a count, a register): it acts on the jump.
    prefix: Vec<String>,
}

pub struct Editor {
    pub lines: Vec<Vec<char>>,
    pub cur: Pos,
    pub mode: VMode,
    pub anchor: Pos,
    pub prompt: Option<Prompt>,
    pub comp: Option<Completion>,
    pub completers: HashMap<String, Completer>,
    /// Message for the app's status line: (text, is_error).
    pub msg: Option<(String, bool)>,
    /// Highlight matches of the last search.
    pub hl: bool,
    /// First visible screen row, and the size of the text area (set by the UI).
    pub scroll: usize,
    pub width: usize,
    pub height: usize,
    want: usize,
    keys: Vec<String>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    regs: HashMap<char, Reg>,
    /// The system clipboard as of the last register write (what a yank put
    /// there, or what was there at a delete): `p` takes the clipboard when
    /// something else was copied since.
    last_clip: Option<String>,
    find: Option<(char, char)>,
    search: Option<(String, bool)>,
    dot: Vec<String>,
    rec: Option<Vec<String>>,
    replaying: bool,
    saved: Vec<Vec<char>>,
    history: Vec<String>,
    last_visual: Option<(usize, usize)>,
    /// `<C-r>` in insert mode waits for a register name.
    ins_reg: bool,
    pub flash: Option<Flash>,
    /// Where the last flash jump went (the `<jump>` motion).
    jump_to: Option<Pos>,
}

impl Editor {
    pub fn new(text: &str) -> Editor {
        let mut lines: Vec<Vec<char>> = text.split('\n').map(|l| l.trim_end_matches('\r').chars().collect()).collect();
        if lines.len() > 1 && lines.last().map(|l| l.is_empty()).unwrap_or(false) {
            lines.pop();
        }
        Editor {
            saved: lines.clone(),
            lines,
            cur: Pos::default(),
            mode: VMode::Normal,
            anchor: Pos::default(),
            prompt: None,
            comp: None,
            completers: HashMap::new(),
            msg: None,
            hl: false,
            scroll: 0,
            width: 80,
            height: 20,
            want: 0,
            keys: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            regs: HashMap::new(),
            last_clip: None,
            find: None,
            search: None,
            dot: Vec::new(),
            rec: None,
            replaying: false,
            history: Vec::new(),
            last_visual: None,
            ins_reg: false,
            flash: None,
            jump_to: None,
        }
    }

    /// The buffer as file contents (with a final newline).
    pub fn text(&self) -> String {
        let mut s = self.lines.iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\n");
        s.push('\n');
        s
    }

    pub fn modified(&self) -> bool {
        self.lines != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.lines.clone();
    }

    /// Pending normal-mode keys, for the "showcmd" area.
    pub fn pending(&self) -> String {
        self.keys.concat()
    }

    pub fn set_cursor(&mut self, y: usize, x: usize) {
        self.cur.y = y.min(self.lines.len() - 1);
        self.cur.x = x;
        self.clamp();
        self.want = self.col(self.cur);
    }

    pub fn start_insert_at_eol(&mut self) {
        self.cur.x = self.len(self.cur.y);
        self.mode = VMode::Insert;
        self.snap();
        self.rec = Some(vec!["A".into()]);
        self.update_completion(false);
    }

    pub fn search_pattern(&self) -> Option<&str> {
        self.search.as_ref().filter(|_| self.hl).map(|s| s.0.as_str())
    }

    /// Visual selection, as (start, end-exclusive) per mode.
    pub fn selection(&self) -> Option<Range2> {
        match self.mode {
            VMode::Visual => {
                let (a, b) = order(self.anchor, self.cur);
                Some(Range2::Chars(a, pos(b.y, b.x + 1)))
            }
            VMode::VisualLine => {
                let (a, b) = order(self.anchor, self.cur);
                Some(Range2::Lines(a.y, b.y))
            }
            _ => None,
        }
    }

    // -----------------------------------------------------------------------
    // basic geometry

    fn n(&self) -> usize {
        self.lines.len()
    }

    fn len(&self, y: usize) -> usize {
        self.lines.get(y).map(|l| l.len()).unwrap_or(0)
    }

    fn ch(&self, p: Pos) -> char {
        self.lines.get(p.y).and_then(|l| l.get(p.x)).copied().unwrap_or('\n')
    }

    fn next(&self, p: Pos) -> Option<Pos> {
        if p.x < self.len(p.y) {
            Some(pos(p.y, p.x + 1))
        } else if p.y + 1 < self.n() {
            Some(pos(p.y + 1, 0))
        } else {
            None
        }
    }

    fn prev(&self, p: Pos) -> Option<Pos> {
        if p.x > 0 {
            Some(pos(p.y, p.x - 1))
        } else if p.y > 0 {
            Some(pos(p.y - 1, self.len(p.y - 1)))
        } else {
            None
        }
    }

    fn col(&self, p: Pos) -> usize {
        self.lines[p.y].iter().take(p.x).map(|&c| char_width(c)).sum()
    }

    fn x_for_col(&self, y: usize, col: usize, from: usize, to: usize) -> usize {
        let mut c = self.lines[y][..from].iter().map(|&c| char_width(c)).sum::<usize>();
        let mut x = from;
        while x < to {
            let w = char_width(self.lines[y][x]);
            if c + w > col {
                break;
            }
            c += w;
            x += 1;
        }
        x
    }

    fn first_nonblank(&self, y: usize) -> usize {
        self.lines[y].iter().position(|c| !c.is_whitespace()).unwrap_or(0)
    }

    fn insertish(&self) -> bool {
        matches!(self.mode, VMode::Insert | VMode::Replace)
    }

    fn clamp(&mut self) {
        self.cur.y = self.cur.y.min(self.n() - 1);
        let l = self.len(self.cur.y);
        let max = if self.insertish() { l } else { l.saturating_sub(1) };
        self.cur.x = self.cur.x.min(max);
    }

    // -----------------------------------------------------------------------
    // soft wrap

    fn wrap_line(&self, y: usize, w: usize) -> Vec<(usize, usize)> {
        let l = &self.lines[y];
        let w = w.max(4);
        let mut rows = Vec::new();
        let (mut s, mut col, mut brk) = (0usize, 0usize, None::<usize>);
        for (i, &c) in l.iter().enumerate() {
            let cw = char_width(c);
            if col + cw > w && i > s {
                let b = brk.filter(|&b| b > s && b <= i).unwrap_or(i);
                rows.push((s, b));
                s = b;
                col = l[s..i].iter().map(|&c| char_width(c)).sum();
                brk = None;
            }
            col += cw;
            if c == ' ' {
                brk = Some(i + 1);
            }
        }
        rows.push((s, l.len()));
        rows
    }

    pub fn layout(&self) -> Vec<Row> {
        let mut v = Vec::new();
        for y in 0..self.n() {
            for (start, end) in self.wrap_line(y, self.width) {
                v.push(Row { y, start, end });
            }
        }
        v
    }

    /// Index of the screen row holding `p`.
    pub fn row_of(rows: &[Row], p: Pos) -> usize {
        let mut best = 0;
        for (i, r) in rows.iter().enumerate() {
            if r.y == p.y {
                best = i;
                if p.x < r.end {
                    break;
                }
            } else if r.y > p.y {
                break;
            }
        }
        best
    }

    /// Keep the cursor on screen (with a little context) after a change.
    pub fn scroll_to_cursor(&mut self) {
        let rows = self.layout();
        let r = Self::row_of(&rows, self.cur);
        let h = self.height.max(1);
        let off = 2.min(h / 4);
        if r < self.scroll + off {
            self.scroll = r.saturating_sub(off);
        } else if r + off >= self.scroll + h {
            self.scroll = (r + off + 1).saturating_sub(h);
        }
        let max = rows.len().saturating_sub(1);
        self.scroll = self.scroll.min(max);
    }

    /// Mouse wheel: scroll the view and keep the cursor inside it.
    pub fn scroll_by(&mut self, d: i64) {
        let rows = self.layout();
        let max = rows.len().saturating_sub(self.height.max(1) / 2) as i64;
        self.scroll = (self.scroll as i64 + d).clamp(0, max.max(0)) as usize;
        let r = Self::row_of(&rows, self.cur);
        let h = self.height.max(1);
        let target = if r < self.scroll { Some(self.scroll) } else if r >= self.scroll + h { Some(self.scroll + h - 1) } else { None };
        if let Some(t) = target.and_then(|t| rows.get(t.min(rows.len() - 1))) {
            self.cur = pos(t.y, t.start);
            self.clamp();
        }
    }

    /// Put the cursor at a screen position inside the text area (mouse click).
    pub fn click(&mut self, row: usize, col: usize) {
        let rows = self.layout();
        if let Some(r) = rows.get(self.scroll + row) {
            let x = self.x_for_col(r.y, self.lines[r.y][..r.start].iter().map(|&c| char_width(c)).sum::<usize>() + col, r.start, r.end);
            if self.mode == VMode::Visual || self.mode == VMode::VisualLine {
                self.mode = VMode::Normal;
            }
            self.cur = pos(r.y, x);
            self.clamp();
            self.want = self.col(self.cur);
        }
    }

    // -----------------------------------------------------------------------
    // undo

    fn snap(&mut self) {
        self.undo.push(Snap { lines: self.lines.clone(), cur: self.cur });
        if self.undo.len() > 500 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn undo(&mut self, count: usize) {
        for _ in 0..count {
            let Some(s) = self.undo.pop() else {
                self.msg = Some(("Already at oldest change".into(), false));
                break;
            };
            self.redo.push(Snap { lines: std::mem::replace(&mut self.lines, s.lines), cur: self.cur });
            self.cur = s.cur;
        }
        self.clamp();
    }

    fn redo(&mut self, count: usize) {
        for _ in 0..count {
            let Some(s) = self.redo.pop() else {
                self.msg = Some(("Already at newest change".into(), false));
                break;
            };
            self.undo.push(Snap { lines: std::mem::replace(&mut self.lines, s.lines), cur: self.cur });
            self.cur = s.cur;
        }
        self.clamp();
    }

    // -----------------------------------------------------------------------
    // text primitives

    fn text_of(&self, r: Range) -> (String, bool) {
        match r {
            Range::Lines(a, b) => (self.lines[a..=b].iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\n"), true),
            Range::Chars(a, b) => {
                let mut s = String::new();
                let mut p = a;
                while p < b {
                    if p.x < self.len(p.y) {
                        s.push(self.lines[p.y][p.x]);
                        p.x += 1;
                    } else if p.y + 1 < self.n() {
                        s.push('\n');
                        p = pos(p.y + 1, 0);
                    } else {
                        break;
                    }
                }
                (s, false)
            }
        }
    }

    fn delete_range(&mut self, r: Range) {
        match r {
            Range::Lines(a, b) => {
                self.lines.drain(a..=b.min(self.n() - 1));
                if self.lines.is_empty() {
                    self.lines.push(Vec::new());
                }
            }
            Range::Chars(a, b) => {
                let b = if b.y >= self.n() { pos(self.n() - 1, self.len(self.n() - 1)) } else { pos(b.y, b.x.min(self.len(b.y))) };
                if a >= b {
                    return;
                }
                if a.y == b.y {
                    self.lines[a.y].drain(a.x..b.x);
                } else {
                    let tail: Vec<char> = self.lines[b.y][b.x..].to_vec();
                    self.lines[a.y].truncate(a.x);
                    self.lines[a.y].extend(tail);
                    self.lines.drain(a.y + 1..=b.y);
                }
            }
        }
    }

    /// Insert `s` at `p`; returns the position just after it.
    fn insert_text(&mut self, p: Pos, s: &str) -> Pos {
        let parts: Vec<Vec<char>> = s.split('\n').map(|l| l.chars().collect()).collect();
        let x = p.x.min(self.len(p.y));
        if parts.len() == 1 {
            let n = parts[0].len();
            self.lines[p.y].splice(x..x, parts[0].iter().copied());
            return pos(p.y, x + n);
        }
        let tail: Vec<char> = self.lines[p.y].split_off(x);
        self.lines[p.y].extend(parts[0].iter().copied());
        let last = parts.len() - 1;
        let mut new: Vec<Vec<char>> = parts[1..].to_vec();
        let end = pos(p.y + last, new[last - 1].len());
        new[last - 1].extend(tail);
        let at = p.y + 1;
        self.lines.splice(at..at, new);
        end
    }

    fn set_reg(&mut self, reg: Option<char>, text: String, linewise: bool) {
        self.set_reg_op(reg, text, linewise, false)
    }

    /// `yank`: a plain `y` also goes to the system clipboard (like vim's
    /// clipboard=unnamedplus, but deletes stay in termpost's registers).
    fn set_reg_op(&mut self, reg: Option<char>, text: String, linewise: bool, yank: bool) {
        let r = Reg { text, linewise };
        if reg.is_none() && YANK_TO_CLIPBOARD.load(std::sync::atomic::Ordering::Relaxed) {
            if yank {
                let t = if linewise { format!("{}\n", r.text) } else { r.text.clone() };
                copy_to_clipboard(&t);
                self.last_clip = Some(t);
            } else {
                self.last_clip = Some(paste_from_clipboard());
            }
        }
        match reg {
            Some('+') | Some('*') => {
                copy_to_clipboard(&r.text);
            }
            Some('_') => return,
            Some(c) if c.is_ascii_alphabetic() => {
                self.regs.insert(c.to_ascii_lowercase(), r.clone());
            }
            _ => {}
        }
        self.regs.insert('"', r);
    }

    fn get_reg(&self, reg: Option<char>) -> Reg {
        match reg {
            Some('+') | Some('*') => {
                let t = paste_from_clipboard();
                Reg { linewise: t.ends_with('\n'), text: t.strip_suffix('\n').unwrap_or(&t).to_string() }
            }
            Some(c) => self.regs.get(&c.to_ascii_lowercase()).cloned().unwrap_or_default(),
            None => {
                if YANK_TO_CLIPBOARD.load(std::sync::atomic::Ordering::Relaxed) {
                    let t = paste_from_clipboard();
                    if !t.is_empty() && Some(&t) != self.last_clip.as_ref() {
                        // copied somewhere else since our last yank
                        return Reg { linewise: t.ends_with('\n'), text: t.strip_suffix('\n').unwrap_or(&t).to_string() };
                    }
                }
                self.regs.get(&'"').cloned().unwrap_or_default()
            }
        }
    }

    // -----------------------------------------------------------------------
    // motions

    fn word_fwd(&self, p: Pos, big: bool, op_last: bool) -> Pos {
        let start = p;
        let mut p = p;
        let c = cls(self.ch(p), big);
        if c != 0 {
            loop {
                match self.next(p) {
                    Some(q) => {
                        p = q;
                        if self.ch(p) == '\n' || cls(self.ch(p), big) != c {
                            break;
                        }
                    }
                    None => return pos(p.y, self.len(p.y)),
                }
            }
        }
        if op_last && p.y == start.y && self.ch(p) == '\n' {
            return p;
        }
        loop {
            if self.ch(p) != '\n' && cls(self.ch(p), big) != 0 {
                break;
            }
            if p.x == 0 && self.len(p.y) == 0 && p.y != start.y {
                break;
            }
            match self.next(p) {
                Some(q) => {
                    if op_last && q.y != start.y {
                        return pos(start.y, self.len(start.y));
                    }
                    p = q
                }
                None => return pos(p.y, self.len(p.y)),
            }
        }
        p
    }

    fn word_end(&self, p: Pos, big: bool) -> Pos {
        let Some(mut p) = self.next(p) else { return p };
        while cls(self.ch(p), big) == 0 {
            match self.next(p) {
                Some(q) => p = q,
                None => return p,
            }
        }
        let c = cls(self.ch(p), big);
        while let Some(q) = self.next(p) {
            if self.ch(q) == '\n' || cls(self.ch(q), big) != c {
                break;
            }
            p = q;
        }
        p
    }

    fn word_back(&self, p: Pos, big: bool) -> Pos {
        let Some(mut p) = self.prev(p) else { return p };
        loop {
            if self.ch(p) != '\n' && cls(self.ch(p), big) != 0 {
                break;
            }
            if p.x == 0 && self.len(p.y) == 0 {
                return p;
            }
            match self.prev(p) {
                Some(q) => p = q,
                None => return p,
            }
        }
        let c = cls(self.ch(p), big);
        while let Some(q) = self.prev(p) {
            if self.ch(q) == '\n' || cls(self.ch(q), big) != c {
                break;
            }
            p = q;
        }
        p
    }

    fn blank(&self, y: usize) -> bool {
        self.lines[y].iter().all(|c| c.is_whitespace())
    }

    fn para_fwd(&self, y: usize) -> Pos {
        let mut y = y;
        while y + 1 < self.n() && self.blank(y) {
            y += 1;
        }
        while y + 1 < self.n() && !self.blank(y) {
            y += 1;
        }
        if self.blank(y) { pos(y, 0) } else { pos(y, self.len(y)) }
    }

    fn para_back(&self, y: usize) -> Pos {
        let mut y = y;
        while y > 0 && self.blank(y) {
            y -= 1;
        }
        while y > 0 && !self.blank(y) {
            y -= 1;
        }
        pos(y, 0)
    }

    fn find_char(&self, p: Pos, kind: char, c: char, count: usize, repeat: bool) -> Option<Pos> {
        let l = &self.lines[p.y];
        let mut x = p.x;
        for i in 0..count {
            match kind {
                'f' | 't' => {
                    // `;` after t must skip the char right next to the cursor
                    let from = if kind == 't' && (i > 0 || repeat) { x + 2 } else { x + 1 };
                    let found = (from..l.len()).find(|&j| l[j] == c)?;
                    x = if kind == 't' { found - 1 } else { found };
                }
                _ => {
                    let upto = if kind == 'T' && (i > 0 || repeat) { x.saturating_sub(1) } else { x };
                    let found = (0..upto).rev().find(|&j| l[j] == c)?;
                    x = if kind == 'T' { found + 1 } else { found };
                }
            }
        }
        Some(pos(p.y, x))
    }

    fn match_pair(&self, p: Pos) -> Option<Pos> {
        let pairs = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')];
        let l = &self.lines[p.y];
        let x = (p.x..l.len()).find(|&i| pairs.iter().any(|(a, b)| l[i] == *a || l[i] == *b))?;
        let c = l[x];
        let (open, close, fwd) = pairs.iter().find_map(|&(a, b)| if c == a { Some((a, b, true)) } else if c == b { Some((a, b, false)) } else { None })?;
        let mut depth = 0i32;
        let mut q = pos(p.y, x);
        loop {
            let ch = self.ch(q);
            if ch == open {
                depth += if fwd { 1 } else { -1 };
            } else if ch == close {
                depth += if fwd { -1 } else { 1 };
            }
            if depth == 0 {
                return Some(q);
            }
            q = if fwd { self.next(q)? } else { self.prev(q)? };
        }
    }

    fn search_from(&self, p: Pos, pat: &str, fwd: bool) -> Option<Pos> {
        if pat.is_empty() {
            return None;
        }
        let ic = !pat.chars().any(|c| c.is_uppercase());
        let pat: Vec<char> = pat.chars().map(|c| if ic { lower(c) } else { c }).collect();
        let hits = |y: usize| -> Vec<usize> {
            let l: Vec<char> = self.lines[y].iter().map(|&c| if ic { lower(c) } else { c }).collect();
            if l.len() < pat.len() {
                return vec![];
            }
            (0..=l.len() - pat.len()).filter(|&i| l[i..i + pat.len()] == pat[..]).collect()
        };
        let n = self.n();
        for k in 0..=n {
            let y = if fwd { (p.y + k) % n } else { (p.y + n * 2 - k) % n };
            let h = hits(y);
            let found = if fwd {
                h.into_iter().find(|&x| k > 0 || x > p.x)
            } else {
                h.into_iter().rev().find(|&x| k > 0 || x < p.x)
            };
            if let Some(x) = found {
                return Some(pos(y, x));
            }
        }
        None
    }

    fn word_under_cursor(&self) -> Option<String> {
        let l = &self.lines[self.cur.y];
        let mut x = self.cur.x;
        while x < l.len() && cls(l[x], false) != 2 {
            x += 1;
        }
        if x >= l.len() {
            return None;
        }
        let mut s = x;
        while s > 0 && cls(l[s - 1], false) == 2 {
            s -= 1;
        }
        let mut e = x;
        while e < l.len() && cls(l[e], false) == 2 {
            e += 1;
        }
        Some(l[s..e].iter().collect())
    }

    fn vis_move(&self, p: Pos, d: i64, count: usize) -> Pos {
        let rows = self.layout();
        let r = Self::row_of(&rows, p);
        let row = rows[r];
        let lead: usize = self.lines[row.y][..row.start].iter().map(|&c| char_width(c)).sum();
        let c = self.want.max(lead) - lead;
        let t = (r as i64 + d * count as i64).clamp(0, rows.len() as i64 - 1) as usize;
        let tr = rows[t];
        let tlead: usize = self.lines[tr.y][..tr.start].iter().map(|&c| char_width(c)).sum();
        let last = if tr.end > tr.start && t + 1 < rows.len() && rows[t + 1].y == tr.y { tr.end - 1 } else { tr.end };
        pos(tr.y, self.x_for_col(tr.y, tlead + c, tr.start, last))
    }

    /// Where a motion goes from the cursor, and how an operator treats it.
    fn motion(&mut self, m: Mot, count: Option<usize>, op: bool) -> Option<(Pos, Kind)> {
        let n = count.unwrap_or(1).max(1);
        let p = self.cur;
        let last_line = self.n() - 1;
        Some(match m {
            Mot::Left => (pos(p.y, p.x.saturating_sub(n)), Kind::Excl),
            Mot::Right => {
                let max = if op { self.len(p.y) } else { self.len(p.y).saturating_sub(1) };
                (pos(p.y, (p.x + n).min(max)), Kind::Excl)
            }
            Mot::Up => {
                if p.y == 0 && !op {
                    return None;
                }
                (pos(p.y.saturating_sub(n), p.x), Kind::Line)
            }
            Mot::Down => {
                if p.y == last_line && !op {
                    return None;
                }
                (pos((p.y + n).min(last_line), p.x), Kind::Line)
            }
            Mot::VisUp => (self.vis_move(p, -1, n), Kind::Excl),
            Mot::VisDown => (self.vis_move(p, 1, n), Kind::Excl),
            Mot::WordF(big) => {
                let mut q = p;
                for i in 0..n {
                    q = self.word_fwd(q, big, op && i + 1 == n);
                }
                (q, Kind::Excl)
            }
            Mot::WordB(big) => {
                let mut q = p;
                for _ in 0..n {
                    q = self.word_back(q, big);
                }
                (q, Kind::Excl)
            }
            Mot::WordE(big) => {
                let mut q = p;
                for _ in 0..n {
                    q = self.word_end(q, big);
                }
                (q, Kind::Incl)
            }
            Mot::LineStart => (pos(p.y, 0), Kind::Excl),
            Mot::FirstNonBlank => (pos(p.y, self.first_nonblank(p.y)), Kind::Excl),
            Mot::LineEnd => {
                let y = (p.y + n - 1).min(last_line);
                (pos(y, self.len(y).saturating_sub(if op { 0 } else { 1 })), if op { Kind::Excl } else { Kind::Incl })
            }
            Mot::Top => {
                let y = count.map(|c| c.saturating_sub(1)).unwrap_or(0).min(last_line);
                (pos(y, self.first_nonblank(y)), Kind::Line)
            }
            Mot::Bottom => {
                let y = count.map(|c| c.saturating_sub(1)).unwrap_or(last_line).min(last_line);
                (pos(y, self.first_nonblank(y)), Kind::Line)
            }
            Mot::Find(k, c) => {
                self.find = Some((k, c));
                let q = self.find_char(p, k, c, n, false)?;
                (q, if matches!(k, 'f' | 't') { Kind::Incl } else { Kind::Excl })
            }
            Mot::RepeatFind(rev) => {
                let (k, c) = self.find?;
                let k = if rev {
                    match k {
                        'f' => 'F',
                        'F' => 'f',
                        't' => 'T',
                        _ => 't',
                    }
                } else {
                    k
                };
                let q = self.find_char(p, k, c, n, true)?;
                (q, if matches!(k, 'f' | 't') { Kind::Incl } else { Kind::Excl })
            }
            Mot::Match => (self.match_pair(p)?, Kind::Incl),
            Mot::ParaF => {
                let mut q = p;
                for _ in 0..n {
                    q = self.para_fwd(q.y);
                }
                (q, Kind::Excl)
            }
            Mot::ParaB => {
                let mut q = p;
                for _ in 0..n {
                    q = self.para_back(q.y);
                }
                (q, Kind::Excl)
            }
            Mot::SearchNext(rev) => {
                let (pat, fwd) = self.search.clone()?;
                self.hl = true;
                let mut q = p;
                for _ in 0..n {
                    match self.search_from(q, &pat, fwd != rev) {
                        Some(x) => q = x,
                        None => {
                            self.msg = Some((format!("Pattern not found: {pat}"), true));
                            return None;
                        }
                    }
                }
                (q, Kind::Excl)
            }
            Mot::SearchWord(back) => {
                let w = self.word_under_cursor()?;
                self.search = Some((w.clone(), !back));
                self.hl = true;
                (self.search_from(p, &w, !back)?, Kind::Excl)
            }
            Mot::Underscore => {
                let y = (p.y + n - 1).min(last_line);
                (pos(y, self.first_nonblank(y)), Kind::Line)
            }
            Mot::NextLine => {
                let y = (p.y + n).min(last_line);
                (pos(y, self.first_nonblank(y)), Kind::Line)
            }
            Mot::PrevLine => {
                let y = p.y.saturating_sub(n);
                (pos(y, self.first_nonblank(y)), Kind::Line)
            }
            // forward jumps include the target (like f), backward ones don't (like F)
            Mot::Jump => {
                let q = self.jump_to?;
                (q, if q > p { Kind::Incl } else { Kind::Excl })
            }
            Mot::ScreenTop | Mot::ScreenMid | Mot::ScreenBot => {
                let rows = self.layout();
                let h = self.height.max(1).min(rows.len().saturating_sub(self.scroll).max(1));
                let r = match m {
                    Mot::ScreenTop => self.scroll,
                    Mot::ScreenMid => self.scroll + h / 2,
                    _ => self.scroll + h - 1,
                };
                let y = rows.get(r.min(rows.len() - 1)).map(|r| r.y).unwrap_or(0);
                (pos(y, self.first_nonblank(y)), Kind::Line)
            }
        })
    }

    fn move_to(&mut self, m: Mot, count: Option<usize>) {
        let Some((q, _)) = self.motion(m, count, false) else { return };
        let vertical = matches!(m, Mot::Up | Mot::Down | Mot::VisUp | Mot::VisDown);
        self.cur = q;
        if matches!(m, Mot::Up | Mot::Down) {
            self.cur.x = self.x_for_col(q.y, self.want, 0, self.len(q.y));
        }
        self.clamp();
        if !vertical {
            self.want = if m == Mot::LineEnd { usize::MAX / 2 } else { self.col(self.cur) };
        }
    }

    fn text_object(&self, inner: bool, c: char) -> Option<Range> {
        let p = self.cur;
        let l = &self.lines[p.y];
        match c {
            'w' | 'W' => {
                if l.is_empty() {
                    return Some(Range::Chars(p, p));
                }
                let big = c == 'W';
                let x = p.x.min(l.len() - 1);
                let k = cls(l[x], big);
                let mut s = x;
                while s > 0 && cls(l[s - 1], big) == k {
                    s -= 1;
                }
                let mut e = x + 1;
                while e < l.len() && cls(l[e], big) == k {
                    e += 1;
                }
                if !inner {
                    if k != 0 {
                        let e0 = e;
                        while e < l.len() && cls(l[e], big) == 0 {
                            e += 1;
                        }
                        if e == e0 {
                            while s > 0 && cls(l[s - 1], big) == 0 {
                                s -= 1;
                            }
                        }
                    } else {
                        let k2 = l.get(e).map(|&c| cls(c, big));
                        while e < l.len() && Some(cls(l[e], big)) == k2 {
                            e += 1;
                        }
                    }
                }
                Some(Range::Chars(pos(p.y, s), pos(p.y, e)))
            }
            '"' | '\'' | '`' => {
                let qs: Vec<usize> = l.iter().enumerate().filter(|(_, ch)| **ch == c).map(|(i, _)| i).collect();
                let pair = qs.chunks(2).find(|w| w.len() == 2 && w[0] <= p.x && p.x <= w[1]).or_else(|| qs.chunks(2).find(|w| w.len() == 2 && w[0] > p.x))?;
                let (a, b) = (pair[0], pair[1]);
                Some(if inner { Range::Chars(pos(p.y, a + 1), pos(p.y, b)) } else { Range::Chars(pos(p.y, a), pos(p.y, b + 1)) })
            }
            '(' | ')' | 'b' | '[' | ']' | '{' | '}' | 'B' | '<' | '>' => {
                let (open, close) = match c {
                    '(' | ')' | 'b' => ('(', ')'),
                    '[' | ']' => ('[', ']'),
                    '{' | '}' | 'B' => ('{', '}'),
                    _ => ('<', '>'),
                };
                // walk back to the unmatched opener
                let mut q = p;
                let mut depth = 0;
                loop {
                    let ch = self.ch(q);
                    if ch == close && q != p {
                        depth += 1;
                    } else if ch == open {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    }
                    q = self.prev(q)?;
                }
                let a = q;
                let mut q = a;
                let mut depth = 0;
                loop {
                    let ch = self.ch(q);
                    if ch == open {
                        depth += 1;
                    } else if ch == close {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    q = self.next(q)?;
                }
                let b = q;
                Some(if inner { Range::Chars(self.next(a)?, b) } else { Range::Chars(a, pos(b.y, b.x + 1)) })
            }
            'p' => {
                let bl = self.blank(p.y);
                let mut a = p.y;
                while a > 0 && self.blank(a - 1) == bl {
                    a -= 1;
                }
                let mut b = p.y;
                while b + 1 < self.n() && self.blank(b + 1) == bl {
                    b += 1;
                }
                if !inner {
                    while b + 1 < self.n() && self.blank(b + 1) {
                        b += 1;
                    }
                }
                Some(Range::Lines(a, b))
            }
            _ => None,
        }
    }

    // -----------------------------------------------------------------------
    // operators

    fn range_from(&self, q: Pos, kind: Kind) -> Range {
        let p = self.cur;
        match kind {
            Kind::Line => Range::Lines(p.y.min(q.y), p.y.max(q.y)),
            Kind::Incl => {
                let (a, b) = order(p, q);
                Range::Chars(a, pos(b.y, (b.x + 1).min(self.len(b.y).max(b.x))))
            }
            Kind::Excl => {
                let (a, mut b) = order(p, q);
                if b.x == 0 && b.y > a.y && b != a {
                    b = pos(b.y - 1, self.len(b.y - 1));
                }
                Range::Chars(a, b)
            }
        }
    }

    fn apply_op(&mut self, op: Op, r: Range, reg: Option<char>) {
        let (text, linewise) = self.text_of(r);
        match op {
            Op::Yank => {
                let n = text.lines().count();
                self.set_reg_op(reg, text, linewise, true);
                if n > 2 {
                    self.msg = Some((format!("{n} lines yanked"), false));
                }
                self.cur = match r {
                    Range::Lines(a, _) => pos(a, if a == self.cur.y { self.cur.x } else { self.first_nonblank(a) }),
                    Range::Chars(a, _) => a,
                };
                self.clamp();
            }
            Op::Delete => {
                self.snap();
                self.set_reg(reg, text, linewise);
                self.delete_range(r);
                self.cur = match r {
                    Range::Lines(a, _) => {
                        let y = a.min(self.n() - 1);
                        pos(y, self.first_nonblank(y))
                    }
                    Range::Chars(a, _) => a,
                };
                self.clamp();
            }
            Op::Change => {
                self.snap();
                self.set_reg(reg, text, linewise);
                match r {
                    Range::Lines(a, b) => {
                        self.lines.splice(a..=b, [Vec::new()]);
                        self.cur = pos(a, 0);
                    }
                    Range::Chars(a, b) => {
                        self.delete_range(Range::Chars(a, b));
                        self.cur = a;
                    }
                }
                self.mode = VMode::Insert;
                self.clamp();
            }
            Op::Lower | Op::Upper | Op::Toggle => {
                self.snap();
                let (a, b) = match r {
                    Range::Lines(a, b) => (pos(a, 0), pos(b, self.len(b))),
                    Range::Chars(a, b) => (a, b),
                };
                let mut q = a;
                while q < b && q.y < self.n() {
                    if q.x < self.len(q.y) {
                        let c = self.lines[q.y][q.x];
                        self.lines[q.y][q.x] = match op {
                            Op::Lower => lower(c),
                            Op::Upper => upper(c),
                            _ => {
                                if c.is_uppercase() {
                                    lower(c)
                                } else {
                                    upper(c)
                                }
                            }
                        };
                        q.x += 1;
                    } else {
                        q = pos(q.y + 1, 0);
                    }
                }
                self.cur = a;
                self.clamp();
            }
        }
    }

    fn put(&mut self, reg: Option<char>, after: bool, count: usize) {
        let r = self.get_reg(reg);
        if r.text.is_empty() && !r.linewise {
            return;
        }
        self.snap();
        if r.linewise {
            let block: Vec<Vec<char>> = r.text.split('\n').map(|l| l.chars().collect()).collect();
            let mut all = Vec::new();
            for _ in 0..count {
                all.extend(block.iter().cloned());
            }
            let at = if after { self.cur.y + 1 } else { self.cur.y };
            self.lines.splice(at..at, all);
            self.cur = pos(at, self.first_nonblank(at));
        } else {
            let x = if after && self.len(self.cur.y) > 0 { self.cur.x + 1 } else { self.cur.x };
            let s = r.text.repeat(count);
            let end = self.insert_text(pos(self.cur.y, x), &s);
            self.cur = if s.contains('\n') { pos(self.cur.y, x) } else { pos(end.y, end.x.saturating_sub(1)) };
        }
        self.clamp();
        self.want = self.col(self.cur);
    }

    fn join(&mut self, count: usize, spaces: bool) {
        let n = count.max(2) - 1;
        if self.cur.y + 1 >= self.n() {
            return;
        }
        self.snap();
        for _ in 0..n {
            let y = self.cur.y;
            if y + 1 >= self.n() {
                break;
            }
            let mut next = self.lines.remove(y + 1);
            let at = self.len(y);
            if spaces {
                let lead = next.iter().take_while(|c| c.is_whitespace()).count();
                next.drain(..lead);
                while self.lines[y].last() == Some(&' ') {
                    self.lines[y].pop();
                }
                let at = self.len(y);
                if at > 0 && !next.is_empty() && next[0] != ')' {
                    self.lines[y].push(' ');
                }
                self.cur.x = at;
            } else {
                self.cur.x = at;
            }
            self.lines[y].extend(next);
        }
        self.clamp();
    }

    // -----------------------------------------------------------------------
    // key handling

    pub fn key(&mut self, key: &str) -> Resp {
        if self.prompt.is_some() {
            return self.prompt_key(key);
        }
        if self.flash.is_some() {
            return self.flash_key(key);
        }
        if key == "s" && matches!(self.mode, VMode::Normal | VMode::Visual | VMode::VisualLine) && self.flash_can_start() {
            self.flash = Some(Flash { pat: vec![], matches: vec![], prefix: std::mem::take(&mut self.keys) });
            return Resp::Handled;
        }
        match self.mode {
            VMode::Insert | VMode::Replace => {
                if let Some(r) = self.rec.as_mut().filter(|_| !self.replaying) {
                    r.push(key.to_string());
                }
                self.insert_key(key)
            }
            VMode::Visual | VMode::VisualLine => self.visual_key(key),
            VMode::Normal => self.normal_key(key),
        }
    }

    /// Bracketed paste.
    pub fn paste(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(p) = self.prompt.as_mut() {
            p.text.push_str(&s.replace('\n', " "));
            return;
        }
        match self.mode {
            VMode::Insert | VMode::Replace => {
                self.comp = None;
                self.cur = self.insert_text(self.cur, &s);
            }
            VMode::Normal => {
                let linewise = s.ends_with('\n');
                self.regs.insert('"', Reg { text: s.strip_suffix('\n').unwrap_or(&s).to_string(), linewise });
                self.put(None, true, 1);
            }
            _ => {}
        }
        self.want = self.col(self.cur);
        self.scroll_to_cursor();
    }

    /// `s` starts a flash jump where a motion could go: alone, after an
    /// operator (`ds`, `ys` …), a count or a register, or in visual mode.
    fn flash_can_start(&self) -> bool {
        if !FLASH.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        let mut toks = self.keys.clone();
        toks.push("<jump>".into());
        let visual = self.mode != VMode::Normal;
        matches!(self.parse(&toks, visual), Parse::Cmd(Cmd { target: Target::Motion(Mot::Jump), .. }))
    }

    fn flash_key(&mut self, key: &str) -> Resp {
        let Some(f) = self.flash.as_mut() else { return Resp::Handled };
        match key {
            "<Esc>" | "<C-c>" => self.flash = None,
            "<BS>" => {
                if f.pat.pop().is_none() {
                    self.flash = None;
                } else {
                    self.flash_matches();
                }
            }
            "<CR>" => {
                if let Some(&(p, _)) = f.matches.first() {
                    return self.flash_jump(p);
                }
                self.flash = None;
            }
            k => {
                let Some(c) = Self::arg_char(k) else { return Resp::Handled };
                if !f.pat.is_empty() {
                    if let Some(&(p, _)) = f.matches.iter().find(|m| m.1 == Some(c)) {
                        return self.flash_jump(p);
                    }
                }
                f.pat.push(c);
                self.flash_matches();
                if self.flash.as_ref().is_some_and(|f| f.matches.is_empty()) {
                    let pat: String = self.flash.take().map(|f| f.pat.into_iter().collect()).unwrap_or_default();
                    self.msg = Some((format!("No match for “{pat}” on screen"), true));
                }
            }
        }
        Resp::Handled
    }

    /// Where the typed characters appear on screen, nearest first, with labels
    /// (none that could continue the search, so typing more never jumps by mistake).
    fn flash_matches(&mut self) {
        let Some(f) = self.flash.as_ref() else { return };
        let pat = f.pat.clone();
        let smart = pat.iter().any(|c| c.is_uppercase());
        let eq = |a: char, b: char| if smart { a == b } else { lower(a) == lower(b) };
        let rows = self.layout();
        let h = self.height.max(1);
        let cur_row = Self::row_of(&rows, self.cur) as i64;
        let mut found: Vec<(i64, i64, Pos)> = Vec::new();
        let mut next_chars = std::collections::HashSet::new();
        for (ri, row) in rows.iter().enumerate().skip(self.scroll).take(h) {
            let line = &self.lines[row.y];
            for x in row.start..row.end {
                if x + pat.len() > line.len() || !pat.iter().zip(&line[x..]).all(|(&a, &b)| eq(a, b)) {
                    continue;
                }
                let p = pos(row.y, x);
                if p == self.cur {
                    continue;
                }
                if let Some(&n) = line.get(x + pat.len()) {
                    next_chars.insert(lower(n));
                }
                found.push(((ri as i64 - cur_row).abs(), (x as i64 - self.cur.x as i64).abs(), p));
            }
        }
        found.sort();
        let mut labels = FLASH_LABELS.chars().filter(|c| !next_chars.contains(c));
        let matches = found.into_iter().map(|(.., p)| (p, labels.next())).collect();
        if let Some(f) = self.flash.as_mut() {
            f.matches = matches;
        }
    }

    /// Jump (or let the operator typed before `s` act up to there).
    fn flash_jump(&mut self, p: Pos) -> Resp {
        let Some(f) = self.flash.take() else { return Resp::Handled };
        self.jump_to = Some(p);
        self.keys = f.prefix;
        match self.mode {
            VMode::Visual | VMode::VisualLine => self.visual_key("<jump>"),
            _ => self.normal_key("<jump>"),
        }
    }

    fn after_key(&mut self) {
        if !self.insertish() {
            self.clamp();
        }
        self.scroll_to_cursor();
    }

    fn parse_count(toks: &[String], mut i: usize) -> (Option<usize>, usize) {
        let mut n: Option<usize> = None;
        while i < toks.len() {
            let t = &toks[i];
            let Some(d) = t.chars().next().filter(|c| t.len() == 1 && c.is_ascii_digit()) else { break };
            if d == '0' && n.is_none() {
                break;
            }
            n = Some(n.unwrap_or(0).saturating_mul(10).saturating_add(d.to_digit(10).unwrap() as usize).min(99_999));
            i += 1;
        }
        (n, i)
    }

    fn arg_char(t: &str) -> Option<char> {
        if t == "<Space>" {
            return Some(' ');
        }
        let mut it = t.chars();
        let c = it.next()?;
        if it.next().is_some() { None } else { Some(c) }
    }

    /// Parse a motion at `toks[i..]`. None = not a motion.
    fn parse_motion(toks: &[String], i: usize) -> Option<Result<Mot, bool>> {
        let t = toks[i].as_str();
        let next = toks.get(i + 1).map(String::as_str);
        let m = match t {
            "h" | "<Left>" | "<BS>" => Mot::Left,
            "l" | "<Right>" => Mot::Right,
            "j" | "<Down>" | "<C-n>" | "<C-j>" => Mot::Down,
            "k" | "<Up>" | "<C-p>" => Mot::Up,
            "w" => Mot::WordF(false),
            "W" => Mot::WordF(true),
            "b" => Mot::WordB(false),
            "B" => Mot::WordB(true),
            "e" => Mot::WordE(false),
            "E" => Mot::WordE(true),
            "0" | "<Home>" => Mot::LineStart,
            "^" => Mot::FirstNonBlank,
            "$" | "<End>" => Mot::LineEnd,
            "G" => Mot::Bottom,
            ";" => Mot::RepeatFind(false),
            "," => Mot::RepeatFind(true),
            "%" => Mot::Match,
            "}" => Mot::ParaF,
            "{" => Mot::ParaB,
            "n" => Mot::SearchNext(false),
            "N" => Mot::SearchNext(true),
            "*" => Mot::SearchWord(false),
            "#" => Mot::SearchWord(true),
            "_" => Mot::Underscore,
            "+" | "<CR>" => Mot::NextLine,
            "-" => Mot::PrevLine,
            "<jump>" => Mot::Jump,
            "H" => Mot::ScreenTop,
            "M" => Mot::ScreenMid,
            "L" => Mot::ScreenBot,
            "f" | "F" | "t" | "T" => {
                let Some(n) = next else { return Some(Err(true)) };
                let Some(c) = Self::arg_char(n) else { return Some(Err(false)) };
                Mot::Find(t.chars().next().unwrap(), c)
            }
            "g" => match next {
                None => return Some(Err(true)),
                Some("g") => Mot::Top,
                Some("j") | Some("<Down>") => Mot::VisDown,
                Some("k") | Some("<Up>") => Mot::VisUp,
                Some("0") => Mot::LineStart,
                Some("$") => Mot::LineEnd,
                _ => return None,
            },
            _ => return None,
        };
        Some(Ok(m))
    }

    fn parse(&self, toks: &[String], visual: bool) -> Parse {
        let mut i = 0;
        let mut reg = None;
        if toks.first().map(String::as_str) == Some("\"") {
            let Some(t) = toks.get(1) else { return Parse::More };
            match Self::arg_char(t) {
                Some(c) if c.is_ascii_alphanumeric() || "\"+*_".contains(c) => reg = Some(c),
                _ => return Parse::Bad,
            }
            i = 2;
        }
        let (c1, j) = Self::parse_count(toks, i);
        i = j;
        let Some(t) = toks.get(i).map(String::as_str) else { return Parse::More };
        if i == 0 && !visual && matches!(t, "<Space>" | "<C-h>" | "<C-l>" | "<C-w>" | "<C-c>") {
            return Parse::Pass;
        }
        // operators (in visual mode they act on the selection right away)
        let op_tok = match t {
            "d" => Some((Op::Delete, 1)),
            "c" => Some((Op::Change, 1)),
            "y" => Some((Op::Yank, 1)),
            "g" => match toks.get(i + 1).map(String::as_str) {
                None => return Parse::More,
                Some("u") => Some((Op::Lower, 2)),
                Some("U") => Some((Op::Upper, 2)),
                Some("~") => Some((Op::Toggle, 2)),
                _ => None,
            },
            _ => None,
        };
        if let Some((op, used)) = op_tok {
            if visual {
                return Parse::Cmd(Cmd { reg, count: c1, op: Some(op), target: Target::Lines });
            }
            let k = i + used;
            let (c2, k) = Self::parse_count(toks, k);
            let count = match (c1, c2) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(1) * b.unwrap_or(1)),
            };
            let Some(t2) = toks.get(k).map(String::as_str) else { return Parse::More };
            let double = match op {
                Op::Delete => t2 == "d",
                Op::Change => t2 == "c",
                Op::Yank => t2 == "y",
                Op::Lower => t2 == "u" || (t2 == "g" && toks.get(k + 1).map(String::as_str) == Some("u")),
                Op::Upper => t2 == "U" || (t2 == "g" && toks.get(k + 1).map(String::as_str) == Some("U")),
                Op::Toggle => t2 == "~" || (t2 == "g" && toks.get(k + 1).map(String::as_str) == Some("~")),
            };
            if double {
                return Parse::Cmd(Cmd { reg, count, op: Some(op), target: Target::Lines });
            }
            if matches!(op, Op::Lower | Op::Upper | Op::Toggle) && t2 == "g" && toks.get(k + 1).is_none() {
                return Parse::More;
            }
            if t2 == "i" || t2 == "a" {
                let Some(o) = toks.get(k + 1) else { return Parse::More };
                return match Self::arg_char(o) {
                    Some(c) if "wWp\"'`()b[]{}B<>".contains(c) => Parse::Cmd(Cmd { reg, count, op: Some(op), target: Target::Obj(t2 == "i", c) }),
                    _ => Parse::Bad,
                };
            }
            return match Self::parse_motion(toks, k) {
                Some(Ok(m)) => Parse::Cmd(Cmd { reg, count, op: Some(op), target: Target::Motion(m) }),
                Some(Err(true)) => Parse::More,
                _ => Parse::Bad,
            };
        }
        if visual && (t == "i" || t == "a") {
            let Some(o) = toks.get(i + 1) else { return Parse::More };
            return match Self::arg_char(o) {
                Some(c) if "wWp\"'`()b[]{}B<>".contains(c) => Parse::Cmd(Cmd { reg, count: c1, op: None, target: Target::Obj(t == "i", c) }),
                _ => Parse::Bad,
            };
        }
        match Self::parse_motion(toks, i) {
            Some(Ok(m)) => return Parse::Cmd(Cmd { reg, count: c1, op: None, target: Target::Motion(m) }),
            Some(Err(true)) => return Parse::More,
            Some(Err(false)) => return Parse::Bad,
            None => {}
        }
        let next = toks.get(i + 1).map(String::as_str);
        let simple = |s: &str| Parse::Cmd(Cmd { reg, count: c1, op: None, target: Target::Simple(s.to_string(), None) });
        match t {
            "g" => match next {
                Some("J") => simple("gJ"),
                Some("t") | Some("T") if i == 0 => Parse::Pass,
                Some("v") => simple("gv"),
                Some("i") => simple("gi"),
                _ => Parse::Bad,
            },
            "z" => match next {
                None => Parse::More,
                Some("z") | Some(".") => simple("zz"),
                Some("t") | Some("<CR>") => simple("zt"),
                Some("b") | Some("-") => simple("zb"),
                _ => Parse::Bad,
            },
            "Z" => match next {
                None => Parse::More,
                Some("Z") => simple("ZZ"),
                Some("Q") => simple("ZQ"),
                _ => Parse::Bad,
            },
            "r" => match next {
                None => Parse::More,
                Some(n) => match Self::arg_char(n) {
                    Some(c) => Parse::Cmd(Cmd { reg, count: c1, op: None, target: Target::Simple("r".into(), Some(c)) }),
                    None => Parse::Bad,
                },
            },
            "x" | "X" | "D" | "C" | "s" | "S" | "Y" | "p" | "P" | "u" | "U" | "<C-r>" | "J" | "~" | "i" | "a" | "I" | "A" | "o" | "O"
            | "v" | "V" | "." | ":" | "/" | "?" | "R" | "<C-d>" | "<C-u>" | "<C-e>" | "<C-y>" | "<C-f>" | "<C-b>" | "<PageDown>"
            | "<PageUp>" | "<Del>" | "<Esc>" | "<C-v>" => simple(t),
            _ => Parse::Bad,
        }
    }

    fn normal_key(&mut self, key: &str) -> Resp {
        self.keys.push(key.to_string());
        let toks = self.keys.clone();
        match self.parse(&toks, false) {
            Parse::More => Resp::Handled,
            Parse::Bad => {
                self.keys.clear();
                Resp::Handled
            }
            Parse::Pass => {
                self.keys.clear();
                Resp::Unhandled
            }
            Parse::Cmd(c) => {
                self.keys.clear();
                let r = self.exec(c, &toks);
                self.after_key();
                r
            }
        }
    }

    fn start_rec(&mut self, toks: &[String]) {
        if !self.replaying {
            self.rec = Some(toks.to_vec());
        }
    }

    fn finish_rec(&mut self, toks: &[String]) {
        if !self.replaying {
            self.dot = toks.to_vec();
            self.rec = None;
        }
    }

    fn enter_insert(&mut self, at: Pos, toks: &[String], snap: bool) {
        if snap {
            self.snap();
        }
        self.mode = VMode::Insert;
        self.cur = at;
        self.clamp();
        self.start_rec(toks);
        self.update_completion(false);
    }

    fn exec(&mut self, c: Cmd, toks: &[String]) -> Resp {
        let count = c.count.unwrap_or(1).max(1);
        match (c.op, c.target) {
            (Some(op), target) => {
                let r = match target {
                    Target::Lines => {
                        let b = (self.cur.y + count - 1).min(self.n() - 1);
                        Some(Range::Lines(self.cur.y, b))
                    }
                    Target::Obj(inner, ch) => self.text_object(inner, ch),
                    Target::Motion(m) => {
                        // `cw` on a word acts like `ce`
                        let m = match m {
                            Mot::WordF(big) if op == Op::Change && cls(self.ch(self.cur), big) != 0 => Mot::WordE(big),
                            m => m,
                        };
                        self.motion(m, c.count, true).map(|(q, k)| self.range_from(q, k))
                    }
                    Target::Simple(..) => None,
                };
                let Some(r) = r else { return Resp::Handled };
                self.apply_op(op, r, c.reg);
                if op == Op::Change {
                    self.start_rec(toks);
                    self.update_completion(false);
                } else if op != Op::Yank {
                    self.finish_rec(toks);
                }
            }
            (None, Target::Motion(m)) => self.move_to(m, c.count),
            (None, Target::Obj(..)) | (None, Target::Lines) => {}
            (None, Target::Simple(s, arg)) => return self.simple(&s, arg, c.count, c.reg, toks),
        }
        Resp::Handled
    }

    fn simple(&mut self, s: &str, arg: Option<char>, cnt: Option<usize>, reg: Option<char>, toks: &[String]) -> Resp {
        let count = cnt.unwrap_or(1).max(1);
        let y = self.cur.y;
        let len = self.len(y);
        match s {
            "x" | "<Del>" => {
                if len > 0 {
                    let e = (self.cur.x + count).min(len);
                    self.apply_op(Op::Delete, Range::Chars(self.cur, pos(y, e)), reg);
                    self.finish_rec(toks);
                }
            }
            "X" => {
                if self.cur.x > 0 {
                    let a = self.cur.x.saturating_sub(count);
                    self.apply_op(Op::Delete, Range::Chars(pos(y, a), self.cur), reg);
                    self.finish_rec(toks);
                }
            }
            "D" | "C" => {
                let ey = (y + count - 1).min(self.n() - 1);
                let op = if s == "D" { Op::Delete } else { Op::Change };
                self.apply_op(op, Range::Chars(self.cur, pos(ey, self.len(ey))), reg);
                if op == Op::Change {
                    self.start_rec(toks);
                } else {
                    self.finish_rec(toks);
                }
            }
            "s" => {
                let e = (self.cur.x + count).min(len);
                self.apply_op(Op::Change, Range::Chars(self.cur, pos(y, e)), reg);
                self.start_rec(toks);
            }
            "S" => {
                let b = (y + count - 1).min(self.n() - 1);
                self.apply_op(Op::Change, Range::Lines(y, b), reg);
                self.start_rec(toks);
            }
            "Y" => {
                let b = (y + count - 1).min(self.n() - 1);
                self.apply_op(Op::Yank, Range::Lines(y, b), reg);
            }
            "p" | "P" => {
                self.put(reg, s == "p", count);
                self.finish_rec(toks);
            }
            "u" => self.undo(count),
            "<C-r>" => self.redo(count),
            "J" | "gJ" => {
                self.join(count, s == "J");
                self.finish_rec(toks);
            }
            "~" => {
                if len > 0 {
                    let e = (self.cur.x + count).min(len);
                    self.apply_op(Op::Toggle, Range::Chars(self.cur, pos(y, e)), None);
                    self.cur.x = e;
                    self.finish_rec(toks);
                }
            }
            "r" => {
                let c = arg.unwrap_or(' ');
                if self.cur.x + count <= len {
                    self.snap();
                    for i in 0..count {
                        self.lines[y][self.cur.x + i] = c;
                    }
                    self.cur.x += count - 1;
                    self.finish_rec(toks);
                }
            }
            "i" => self.enter_insert(self.cur, toks, true),
            "a" => {
                let x = if len > 0 { self.cur.x + 1 } else { 0 };
                self.enter_insert(pos(y, x), toks, true);
            }
            "I" => self.enter_insert(pos(y, self.first_nonblank(y)), toks, true),
            "A" => self.enter_insert(pos(y, len), toks, true),
            "gi" => self.enter_insert(self.cur, toks, true),
            "o" | "O" => {
                self.snap();
                let at = if s == "o" { y + 1 } else { y };
                self.lines.insert(at, Vec::new());
                self.enter_insert(pos(at, 0), toks, false);
            }
            "R" => {
                self.snap();
                self.mode = VMode::Replace;
                self.start_rec(toks);
            }
            "v" | "<C-v>" => {
                self.mode = VMode::Visual;
                self.anchor = self.cur;
            }
            "V" => {
                self.mode = VMode::VisualLine;
                self.anchor = self.cur;
            }
            "gv" => {
                if let Some((a, b)) = self.last_visual {
                    self.mode = VMode::VisualLine;
                    self.anchor = pos(a.min(self.n() - 1), 0);
                    self.cur = pos(b.min(self.n() - 1), 0);
                }
            }
            "." => {
                if !self.dot.is_empty() && !self.replaying {
                    let keys = self.dot.clone();
                    self.replaying = true;
                    for _ in 0..count {
                        for k in &keys {
                            self.key(k);
                        }
                        if self.insertish() {
                            self.key("<Esc>");
                        }
                    }
                    self.replaying = false;
                }
            }
            ":" => {
                self.prompt = Some(Prompt { kind: ':', text: cnt.map(|n| format!(".,.+{}", n - 1)).unwrap_or_default() })
            }
            "/" | "?" => self.prompt = Some(Prompt { kind: s.chars().next().unwrap(), text: String::new() }),
            "ZZ" => return Resp::Ex(Ex::WriteQuit),
            "ZQ" => return Resp::Ex(Ex::QuitForce),
            "zz" | "zt" | "zb" => {
                let rows = self.layout();
                let r = Self::row_of(&rows, self.cur);
                let h = self.height.max(1);
                self.scroll = match s {
                    "zt" => r,
                    "zb" => (r + 1).saturating_sub(h),
                    _ => r.saturating_sub(h / 2),
                };
                return Resp::Handled;
            }
            "<C-d>" | "<C-u>" | "<C-f>" | "<C-b>" | "<PageDown>" | "<PageUp>" => {
                let h = self.height.max(2);
                let d = match s {
                    "<C-d>" => (h / 2) as i64,
                    "<C-u>" => -((h / 2) as i64),
                    "<C-f>" | "<PageDown>" => (h - 2) as i64,
                    _ => -((h - 2) as i64),
                };
                self.scroll = (self.scroll as i64 + d).max(0) as usize;
                let ny = (self.cur.y as i64 + d).clamp(0, self.n() as i64 - 1) as usize;
                self.cur = pos(ny, self.first_nonblank(ny));
            }
            "<C-e>" | "<C-y>" => {
                self.scroll_by(if s == "<C-e>" { count as i64 } else { -(count as i64) });
                return Resp::Handled;
            }
            _ => {}
        }
        Resp::Handled
    }

    fn visual_key(&mut self, key: &str) -> Resp {
        self.keys.push(key.to_string());
        let toks = self.keys.clone();
        let parsed = self.parse(&toks, true);
        let c = match parsed {
            Parse::More => return Resp::Handled,
            Parse::Bad | Parse::Pass => {
                self.keys.clear();
                if matches!(key, "<Esc>" | "<C-c>") {
                    self.leave_visual();
                }
                return Resp::Handled;
            }
            Parse::Cmd(c) => c,
        };
        self.keys.clear();
        let line = self.mode == VMode::VisualLine;
        let (a, b) = order(self.anchor, self.cur);
        let sel = if line {
            Range::Lines(a.y, b.y)
        } else {
            let e = if b.x >= self.len(b.y) && b.y + 1 < self.n() { pos(b.y + 1, 0) } else { pos(b.y, (b.x + 1).min(self.len(b.y))) };
            Range::Chars(a, e)
        };
        match (c.op, c.target) {
            (Some(op), _) => {
                self.leave_visual();
                self.apply_op(op, sel, c.reg);
                if op == Op::Change {
                    self.update_completion(false);
                }
            }
            (None, Target::Motion(m)) => self.move_to(m, c.count),
            (None, Target::Obj(inner, ch)) => {
                if let Some(r) = self.text_object(inner, ch) {
                    match r {
                        Range::Chars(s, e) => {
                            self.anchor = s;
                            self.cur = self.prev(e).filter(|_| e > s).unwrap_or(s);
                        }
                        Range::Lines(s, e) => {
                            self.mode = VMode::VisualLine;
                            self.anchor = pos(s, 0);
                            self.cur = pos(e, 0);
                        }
                    }
                }
            }
            (None, Target::Lines) => {}
            (None, Target::Simple(s, arg)) => match s.as_str() {
                "x" | "<Del>" => {
                    self.leave_visual();
                    self.apply_op(Op::Delete, sel, c.reg);
                }
                "X" | "D" => {
                    self.leave_visual();
                    self.apply_op(Op::Delete, Range::Lines(a.y, b.y), c.reg);
                }
                "s" => {
                    self.leave_visual();
                    self.apply_op(Op::Change, sel, c.reg);
                }
                "S" | "C" | "R" => {
                    self.leave_visual();
                    self.apply_op(Op::Change, Range::Lines(a.y, b.y), c.reg);
                }
                "Y" => {
                    self.leave_visual();
                    self.apply_op(Op::Yank, Range::Lines(a.y, b.y), c.reg);
                }
                "~" => {
                    self.leave_visual();
                    self.apply_op(Op::Toggle, sel, None);
                }
                "u" => {
                    self.leave_visual();
                    self.apply_op(Op::Lower, sel, None);
                }
                "U" => {
                    self.leave_visual();
                    self.apply_op(Op::Upper, sel, None);
                }
                "J" | "gJ" => {
                    self.leave_visual();
                    self.cur = pos(a.y, 0);
                    self.join((b.y - a.y + 1).max(2), s == "J");
                }
                "r" => {
                    self.leave_visual();
                    self.snap();
                    let ch = arg.unwrap_or(' ');
                    let (s0, e0) = match sel {
                        Range::Lines(a, b) => (pos(a, 0), pos(b, self.len(b))),
                        Range::Chars(a, b) => (a, b),
                    };
                    let mut q = s0;
                    while q < e0 && q.y < self.n() {
                        if q.x < self.len(q.y) {
                            self.lines[q.y][q.x] = ch;
                            q.x += 1;
                        } else {
                            q = pos(q.y + 1, 0);
                        }
                    }
                    self.cur = s0;
                }
                "p" | "P" => {
                    let r = self.get_reg(c.reg);
                    self.leave_visual();
                    self.snap();
                    let (old, lw) = self.text_of(sel);
                    self.delete_range(sel);
                    match sel {
                        Range::Lines(a, _) => {
                            let block: Vec<Vec<char>> = r.text.split('\n').map(|l| l.chars().collect()).collect();
                            let at = a.min(self.n());
                            if self.lines.len() == 1 && self.lines[0].is_empty() && at == 0 {
                                self.lines = block;
                            } else {
                                self.lines.splice(at..at, block);
                            }
                            self.cur = pos(at.min(self.n() - 1), 0);
                        }
                        Range::Chars(a, _) => {
                            let text = if r.linewise { format!("\n{}\n", r.text) } else { r.text.clone() };
                            let end = self.insert_text(a, &text);
                            self.cur = pos(end.y, end.x.saturating_sub(1));
                        }
                    }
                    self.set_reg(None, old, lw);
                }
                "o" | "O" => std::mem::swap(&mut self.anchor, &mut self.cur),
                "v" | "<C-v>" => {
                    if self.mode == VMode::Visual {
                        self.leave_visual();
                    } else {
                        self.mode = VMode::Visual;
                    }
                }
                "V" => {
                    if self.mode == VMode::VisualLine {
                        self.leave_visual();
                    } else {
                        self.mode = VMode::VisualLine;
                    }
                }
                ":" => {
                    self.last_visual = Some((a.y, b.y));
                    self.leave_visual();
                    self.prompt = Some(Prompt { kind: ':', text: "'<,'>".into() });
                }
                "<Esc>" => self.leave_visual(),
                "I" => {
                    self.leave_visual();
                    self.enter_insert(a, &[], true);
                }
                "A" => {
                    self.leave_visual();
                    let e = pos(b.y, (b.x + 1).min(self.len(b.y)));
                    self.enter_insert(e, &[], true);
                }
                _ => {}
            },
        }
        self.after_key();
        Resp::Handled
    }

    fn leave_visual(&mut self) {
        let (a, b) = order(self.anchor, self.cur);
        self.last_visual = Some((a.y, b.y));
        self.mode = VMode::Normal;
        self.clamp();
    }

    // -----------------------------------------------------------------------
    // insert mode

    fn exit_insert(&mut self) {
        self.comp = None;
        self.mode = VMode::Normal;
        if let Some(s) = self.undo.last() {
            if s.lines == self.lines {
                self.undo.pop();
            }
        }
        self.cur.x = self.cur.x.saturating_sub(1);
        self.clamp();
        self.want = self.col(self.cur);
        if !self.replaying {
            if let Some(r) = self.rec.take() {
                self.dot = r;
            }
        }
    }

    fn insert_key(&mut self, key: &str) -> Resp {
        if self.ins_reg {
            self.ins_reg = false;
            if let Some(c) = Self::arg_char(key) {
                let r = self.get_reg(Some(c).filter(|&c| c != '"'));
                self.cur = self.insert_text(self.cur, &r.text);
            }
            self.after_key();
            return Resp::Handled;
        }
        // completion menu
        if self.comp.is_some() {
            let n = self.comp.as_ref().map(|c| c.items.len()).unwrap_or(0);
            let sel = self.comp.as_ref().and_then(|c| c.sel);
            match key {
                "<C-n>" | "<Down>" => {
                    if let Some(c) = self.comp.as_mut() {
                        c.sel = Some(sel.map(|s| (s + 1) % n).unwrap_or(0));
                    }
                    return Resp::Handled;
                }
                "<C-p>" | "<Up>" | "<S-Tab>" => {
                    if let Some(c) = self.comp.as_mut() {
                        c.sel = Some(sel.map(|s| (s + n - 1) % n).unwrap_or(n - 1));
                    }
                    return Resp::Handled;
                }
                "<Tab>" => {
                    if let Some(c) = self.comp.as_mut() {
                        c.sel = Some(sel.unwrap_or(0));
                    }
                    self.accept_completion();
                    self.after_key();
                    return Resp::Handled;
                }
                "<CR>" if sel.is_some() => {
                    self.accept_completion();
                    self.after_key();
                    return Resp::Handled;
                }
                "<C-e>" => {
                    self.comp = None;
                    return Resp::Handled;
                }
                _ => {}
            }
        }
        let y = self.cur.y;
        let header = y < self.header_end();
        match key {
            "<Esc>" | "<C-c>" | "<C-[>" => {
                self.exit_insert();
                self.after_key();
                return Resp::Handled;
            }
            "<CR>" | "<C-m>" => {
                if header {
                    // headers are form fields: Enter goes to the next one
                    let he = self.header_end();
                    if y + 1 < he {
                        self.cur = pos(y + 1, self.len(y + 1));
                    } else {
                        if he + 1 >= self.n() {
                            self.lines.push(Vec::new());
                        }
                        self.cur = pos(he + 1, self.len(he + 1));
                    }
                } else {
                    self.cur = self.insert_text(self.cur, "\n");
                }
            }
            "<BS>" | "<C-h>" => {
                if self.cur.x > 0 {
                    self.cur.x -= 1;
                    if self.mode == VMode::Insert {
                        self.lines[y].remove(self.cur.x);
                    }
                } else if y > 0 && self.mode == VMode::Insert {
                    let l = self.lines.remove(y);
                    let x = self.len(y - 1);
                    self.lines[y - 1].extend(l);
                    self.cur = pos(y - 1, x);
                }
            }
            "<Del>" => {
                if self.cur.x < self.len(y) {
                    self.lines[y].remove(self.cur.x);
                } else if y + 1 < self.n() {
                    let l = self.lines.remove(y + 1);
                    self.lines[y].extend(l);
                }
            }
            "<C-w>" => {
                if self.cur.x == 0 {
                    return self.insert_key("<BS>");
                }
                let mut x = self.cur.x;
                let l = &self.lines[y];
                while x > 0 && l[x - 1].is_whitespace() {
                    x -= 1;
                }
                if x > 0 {
                    let k = cls(l[x - 1], false);
                    while x > 0 && cls(l[x - 1], false) == k && !l[x - 1].is_whitespace() {
                        x -= 1;
                    }
                }
                self.lines[y].drain(x..self.cur.x);
                self.cur.x = x;
            }
            "<C-u>" => {
                let fnb = self.first_nonblank(y);
                let x = if self.cur.x > fnb { fnb } else { 0 };
                self.lines[y].drain(x..self.cur.x);
                self.cur.x = x;
            }
            "<C-r>" => {
                self.ins_reg = true;
                return Resp::Handled;
            }
            "<Left>" => self.cur.x = self.cur.x.saturating_sub(1),
            "<Right>" => self.cur.x = (self.cur.x + 1).min(self.len(y)),
            "<Up>" | "<Down>" => {
                let ny = if key == "<Up>" { y.saturating_sub(1) } else { (y + 1).min(self.n() - 1) };
                let c = self.col(self.cur).max(self.want.min(10_000));
                self.cur = pos(ny, self.x_for_col(ny, c, 0, self.len(ny)));
                self.comp = None;
                self.after_key();
                return Resp::Handled;
            }
            "<Home>" => self.cur.x = 0,
            "<End>" => self.cur.x = self.len(y),
            "<Tab>" => {
                if header && self.completer_here().is_some() {
                    self.update_completion(true);
                    if let Some(c) = self.comp.as_mut() {
                        if c.items.len() == 1 {
                            self.accept_completion();
                        }
                    }
                    self.after_key();
                    return Resp::Handled;
                }
                if header {
                    return self.insert_key("<CR>");
                }
                self.cur = self.insert_text(self.cur, "    ");
            }
            "<C-n>" | "<C-p>" => {
                if header {
                    self.update_completion(true);
                } else {
                    self.word_completion(key == "<C-p>");
                }
                self.after_key();
                return Resp::Handled;
            }
            k => {
                let Some(c) = Self::arg_char(k) else { return Resp::Handled };
                if self.mode == VMode::Replace && self.cur.x < self.len(y) {
                    self.lines[y][self.cur.x] = c;
                    self.cur.x += 1;
                } else {
                    self.cur = self.insert_text(self.cur, &c.to_string());
                }
            }
        }
        self.want = self.col(self.cur);
        self.update_completion(false);
        self.after_key();
        Resp::Handled
    }

    // -----------------------------------------------------------------------
    // completion

    /// Lines before the first empty line are "Key: value" headers.
    pub fn header_end(&self) -> usize {
        self.lines.iter().position(|l| l.is_empty()).unwrap_or(self.lines.len())
    }

    fn completer_here(&self) -> Option<(Completer, Pos)> {
        let y = self.cur.y;
        if y >= self.header_end() {
            return None;
        }
        let l = &self.lines[y];
        let colon = l.iter().position(|&c| c == ':')?;
        let key: String = l[..colon].iter().collect::<String>().trim().to_ascii_lowercase();
        let comp = self.completers.get(&key)?.clone();
        if self.cur.x <= colon {
            return None;
        }
        let mut s = colon + 1;
        if comp.list {
            if let Some(i) = (colon + 1..self.cur.x).rev().find(|&i| l[i] == ',' || l[i] == ';') {
                s = i + 1;
            }
        }
        while s < self.cur.x && l[s] == ' ' {
            s += 1;
        }
        Some((comp, pos(y, s)))
    }

    fn update_completion(&mut self, manual: bool) {
        if !self.insertish() {
            self.comp = None;
            return;
        }
        let Some((c, start)) = self.completer_here() else {
            if !manual {
                self.comp = None;
            }
            return;
        };
        let token: String = self.lines[start.y][start.x..self.cur.x].iter().collect();
        if token.trim().is_empty() && !manual {
            self.comp = None;
            return;
        }
        let items = if c.paths { path_candidates(&token) } else { rank(&c.items, &token) };
        if items.is_empty() || (items.len() == 1 && items[0] == token) {
            self.comp = None;
            if manual {
                self.msg = Some(("No matches".into(), false));
            }
            return;
        }
        self.comp = Some(Completion { start, items, sel: if manual { Some(0) } else { None }, list: c.list, paths: c.paths });
    }

    fn word_completion(&mut self, back: bool) {
        let y = self.cur.y;
        let l = &self.lines[y];
        let mut s = self.cur.x;
        while s > 0 && cls(l[s - 1], false) == 2 {
            s -= 1;
        }
        let prefix: String = l[s..self.cur.x].iter().collect();
        if prefix.is_empty() {
            return;
        }
        let lp = prefix.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut words = Vec::new();
        for line in &self.lines {
            let text: String = line.iter().collect();
            for w in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
                if w.chars().count() > prefix.chars().count() && w.to_lowercase().starts_with(&lp) && seen.insert(w.to_string()) {
                    words.push(w.to_string());
                }
            }
        }
        if words.is_empty() {
            self.msg = Some(("No matches".into(), false));
            return;
        }
        if back {
            words.reverse();
        }
        words.truncate(50);
        self.comp = Some(Completion { start: pos(y, s), items: words, sel: Some(0), list: false, paths: false });
    }

    fn accept_completion(&mut self) {
        let Some(c) = self.comp.take() else { return };
        let Some(item) = c.sel.and_then(|i| c.items.get(i)).cloned() else { return };
        let y = c.start.y;
        let end = self.cur.x.max(c.start.x);
        self.lines[y].splice(c.start.x..end, item.chars());
        self.cur.x = c.start.x + item.chars().count();
        if c.paths && item.ends_with('/') {
            self.update_completion(true);
            if let Some(cc) = self.comp.as_mut() {
                cc.sel = None;
            }
            return;
        }
        if c.list {
            let rest: String = self.lines[y][self.cur.x..].iter().collect();
            if rest.trim().is_empty() {
                self.lines[y].truncate(self.cur.x);
                self.lines[y].extend(", ".chars());
                self.cur.x += 2;
            }
        }
        self.want = self.col(self.cur);
    }

    // -----------------------------------------------------------------------
    // : and / prompts

    fn prompt_key(&mut self, key: &str) -> Resp {
        let Some(p) = self.prompt.as_mut() else { return Resp::Handled };
        match key {
            "<Esc>" | "<C-c>" => self.prompt = None,
            "<BS>" | "<C-h>" => {
                if p.text.pop().is_none() {
                    self.prompt = None;
                }
            }
            "<C-u>" => p.text.clear(),
            "<C-w>" => {
                let t = p.text.trim_end().rfind([' ', '/']).map(|i| i + 1).unwrap_or(0);
                p.text.truncate(t);
            }
            "<Up>" => {
                if p.kind == ':' {
                    if let Some(h) = self.history.iter().rev().find(|h| h.starts_with(p.text.as_str())) {
                        p.text = h.clone();
                    }
                }
            }
            "<Space>" => p.text.push(' '),
            "<CR>" => {
                let p = self.prompt.take().unwrap();
                let r = if p.kind == ':' {
                    if !p.text.trim().is_empty() {
                        self.history.push(p.text.clone());
                    }
                    self.ex(p.text.trim())
                } else {
                    let pat = if p.text.is_empty() { self.search.as_ref().map(|s| s.0.clone()).unwrap_or_default() } else { p.text };
                    self.search = Some((pat, p.kind == '/'));
                    self.move_to(Mot::SearchNext(false), None);
                    Resp::Handled
                };
                self.after_key();
                return r;
            }
            k => {
                if let Some(c) = Self::arg_char(k) {
                    p.text.push(c);
                }
            }
        }
        Resp::Handled
    }

    fn ex(&mut self, cmd: &str) -> Resp {
        if cmd.is_empty() {
            return Resp::Handled;
        }
        if let Ok(n) = cmd.parse::<usize>() {
            let y = n.saturating_sub(1).min(self.n() - 1);
            self.cur = pos(y, self.first_nonblank(y));
            return Resp::Handled;
        }
        if cmd == "$" {
            let y = self.n() - 1;
            self.cur = pos(y, self.first_nonblank(y));
            return Resp::Handled;
        }
        // ranges for :s and :d
        let (range, rest) = self.parse_range(cmd);
        if rest.starts_with('s') && rest[1..].chars().next().map(|c| !c.is_alphanumeric() && c != ' ').unwrap_or(false) {
            return self.substitute(range, &rest[1..]);
        }
        if rest == "d" || rest == "delete" {
            let (a, b) = range.unwrap_or((self.cur.y, self.cur.y));
            self.apply_op(Op::Delete, Range::Lines(a, b), None);
            return Resp::Handled;
        }
        if rest == "y" || rest == "yank" {
            let (a, b) = range.unwrap_or((self.cur.y, self.cur.y));
            self.apply_op(Op::Yank, Range::Lines(a, b), None);
            return Resp::Handled;
        }
        let ex = match cmd {
            "w" | "w!" | "write" | "up" | "update" => Ex::Write,
            "wq" | "wq!" | "x" | "x!" | "xit" | "exit" | "send" | "wqa" | "xa" => Ex::WriteQuit,
            "q" | "quit" | "close" | "clo" => {
                if self.modified() {
                    self.msg = Some(("E37: No write since last change (add ! to override, :wq to send)".into(), true));
                    return Resp::Handled;
                }
                Ex::Quit
            }
            "q!" | "quit!" | "cq" | "close!" => Ex::QuitForce,
            "e!" | "edit!" => Ex::Reload,
            "e" | "edit" => {
                if self.modified() {
                    self.msg = Some(("E37: No write since last change (add ! to override)".into(), true));
                    return Resp::Handled;
                }
                Ex::Reload
            }
            "nvim" | "vim" | "vi" | "ext" | "external" | "editor" => Ex::External,
            "noh" | "nohl" | "nohlsearch" => {
                self.hl = false;
                return Resp::Handled;
            }
            "u" | "undo" => {
                self.undo(1);
                return Resp::Handled;
            }
            "red" | "redo" => {
                self.redo(1);
                return Resp::Handled;
            }
            _ => Ex::App(cmd.to_string()),
        };
        Resp::Ex(ex)
    }

    fn parse_range<'a>(&self, cmd: &'a str) -> (Option<(usize, usize)>, &'a str) {
        let last = self.n() - 1;
        if let Some(r) = cmd.strip_prefix('%') {
            return (Some((0, last)), r);
        }
        if let Some(r) = cmd.strip_prefix("'<,'>") {
            return (self.last_visual.map(|(a, b)| (a.min(last), b.min(last))), r);
        }
        if let Some(r) = cmd.strip_prefix(".,.+") {
            let digits: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
            let n: usize = digits.parse().unwrap_or(0);
            return (Some((self.cur.y, (self.cur.y + n).min(last))), &r[digits.len()..]);
        }
        let digits: String = cmd.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let rest = &cmd[digits.len()..];
            let a = digits.parse::<usize>().unwrap_or(1).saturating_sub(1).min(last);
            if let Some(r2) = rest.strip_prefix(',') {
                let d2: String = r2.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(b) = d2.parse::<usize>() {
                    return (Some((a, b.saturating_sub(1).min(last))), &r2[d2.len()..]);
                }
                if let Some(r3) = r2.strip_prefix('$') {
                    return (Some((a, last)), r3);
                }
            }
            return (Some((a, a)), rest);
        }
        (None, cmd)
    }

    /// `:s/pat/rep/[gi]` with literal text (no regular expressions).
    fn substitute(&mut self, range: Option<(usize, usize)>, spec: &str) -> Resp {
        let mut it = spec.chars();
        let sep = it.next().unwrap_or('/');
        let body: String = it.collect();
        let parts: Vec<&str> = body.split(sep).collect();
        let pat = parts.first().copied().unwrap_or("");
        let pat = if pat.is_empty() { self.search.as_ref().map(|s| s.0.clone()).unwrap_or_default() } else { pat.to_string() };
        let rep = parts.get(1).copied().unwrap_or("");
        let flags = parts.get(2).copied().unwrap_or("");
        if pat.is_empty() {
            return Resp::Handled;
        }
        let global = flags.contains('g');
        let ic = flags.contains('i') || (!pat.chars().any(|c| c.is_uppercase()) && !flags.contains('I'));
        let (a, b) = range.unwrap_or((self.cur.y, self.cur.y));
        let pv: Vec<char> = pat.chars().collect();
        let norm = |c: char| if ic { lower(c) } else { c };
        let mut changed = 0;
        let before = self.lines.clone();
        for y in a..=b.min(self.n() - 1) {
            let l = self.lines[y].clone();
            let mut out = Vec::new();
            let mut i = 0;
            let mut did = false;
            while i < l.len() {
                if (!did || global) && i + pv.len() <= l.len() && l[i..i + pv.len()].iter().zip(&pv).all(|(&x, &p)| norm(x) == norm(p)) {
                    out.extend(rep.chars());
                    i += pv.len();
                    did = true;
                    changed += 1;
                } else {
                    out.push(l[i]);
                    i += 1;
                }
            }
            self.lines[y] = out;
        }
        if changed == 0 {
            self.msg = Some((format!("Pattern not found: {pat}"), true));
        } else {
            self.undo.push(Snap { lines: before, cur: self.cur });
            self.redo.clear();
            self.search = Some((pat, true));
            self.msg = Some((format!("{changed} substitution{}", if changed == 1 { "" } else { "s" }), false));
        }
        self.clamp();
        Resp::Handled
    }
}

/// Visual selection for the UI.
#[derive(Clone, Copy, Debug)]
pub enum Range2 {
    Chars(Pos, Pos),
    Lines(usize, usize),
}

impl Range2 {
    pub fn contains(&self, p: Pos) -> bool {
        match *self {
            Range2::Chars(a, b) => p >= a && p < b,
            Range2::Lines(a, b) => p.y >= a && p.y <= b,
        }
    }
}

fn order(a: Pos, b: Pos) -> (Pos, Pos) {
    if a <= b { (a, b) } else { (b, a) }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn upper(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
}

/// Candidates containing `token`, best first: whole-string and word prefixes
/// before other matches; otherwise in the given order (most used first).
fn rank(items: &[String], token: &str) -> Vec<String> {
    let t = token.trim().to_lowercase();
    let mut scored: Vec<(u8, usize, &String)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let l = s.to_lowercase();
            let at = l.find(&t)?;
            let word_start = at == 0 || l[..at].ends_with([' ', '<', '@', '.', '"', '(']);
            Some((if at == 0 { 0 } else if word_start { 1 } else { 2 }, i, s))
        })
        .collect();
    scored.sort_by_key(|x| (x.0, x.1));
    scored.into_iter().take(50).map(|x| x.2.clone()).collect()
}

fn path_candidates(token: &str) -> Vec<String> {
    let token = token.trim();
    let (dir_part, prefix) = match token.rfind('/') {
        Some(i) => (&token[..=i], &token[i + 1..]),
        None => ("", token),
    };
    let dir = if dir_part.is_empty() {
        dirs::home_dir().unwrap_or_default()
    } else if let Some(rest) = dir_part.strip_prefix("~/") {
        dirs::home_dir().unwrap_or_default().join(rest)
    } else {
        std::path::PathBuf::from(dir_part)
    };
    let shown = if dir_part.is_empty() { "~/" } else { dir_part };
    let lp = prefix.to_lowercase();
    let mut v: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') && !prefix.starts_with('.') {
                        return None;
                    }
                    if !name.to_lowercase().starts_with(&lp) {
                        return None;
                    }
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false) || e.path().is_dir();
                    Some(format!("{shown}{name}{}", if is_dir { "/" } else { "" }))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|s| s.to_lowercase());
    v.truncate(200);
    v
}

fn copy_to_clipboard(s: &str) {
    crate::util::copy_to_clipboard(s);
}

fn paste_from_clipboard() -> String {
    crate::util::paste_from_clipboard()
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> Editor {
        let mut e = Editor::new(text);
        e.width = 40;
        e.height = 10;
        e
    }

    fn keys(e: &mut Editor, s: &str) {
        // "<Esc>" style names or single chars
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c == '<' && it.peek().is_some_and(|c| c.is_ascii_uppercase()) {
                let mut name = String::from("<");
                for d in it.by_ref() {
                    name.push(d);
                    if d == '>' {
                        break;
                    }
                }
                e.key(&name);
            } else if c == ' ' {
                e.key("<Space>");
            } else {
                e.key(&c.to_string());
            }
        }
    }

    fn body(e: &Editor) -> String {
        e.text().trim_end_matches('\n').to_string()
    }

    #[test]
    fn flash_jump() {
        let mut e = ed("hello world foo\nbar baz");
        // "b" is at bar (nearest: label s) and baz (label d); "a" follows both, so no "a" label
        keys(&mut e, "sb");
        let f = e.flash.as_ref().unwrap();
        assert_eq!(f.matches, vec![(pos(1, 0), Some('s')), (pos(1, 4), Some('d'))]);
        keys(&mut e, "d");
        assert_eq!((e.cur, e.flash.is_none()), (pos(1, 4), true));
        // more letters narrow it
        keys(&mut e, "gg0sbaz");
        assert_eq!(e.flash.as_ref().unwrap().matches.len(), 1);
        keys(&mut e, "<CR>");
        assert_eq!(e.cur, pos(1, 4));
        // with an operator: forward includes the target
        let mut e = ed("hello world foo");
        keys(&mut e, "dsfa");
        assert_eq!(body(&e), "oo");
        // backward excludes it; Esc cancels and keeps the text
        let mut e = ed("hello world foo");
        keys(&mut e, "$sw<Esc>");
        assert_eq!((e.cur, e.flash.is_none()), (pos(0, 14), true));
        keys(&mut e, "dswa");
        assert_eq!(body(&e), "hello o");
        // a search with no match on screen ends it
        keys(&mut e, "sq");
        assert!(e.flash.is_none());
        // r s still replaces with an s
        keys(&mut e, "0rs");
        assert_eq!(body(&e), "sello o");
    }

    #[test]
    fn insert_and_escape() {
        let mut e = ed("");
        keys(&mut e, "ihello<Esc>");
        assert_eq!(body(&e), "hello");
        assert_eq!(e.cur, pos(0, 4));
        assert_eq!(e.mode, VMode::Normal);
        keys(&mut e, "a world<Esc>");
        assert_eq!(body(&e), "hello world");
    }

    #[test]
    fn words_and_delete() {
        let mut e = ed("one two three\nfour");
        keys(&mut e, "dw");
        assert_eq!(body(&e), "two three\nfour");
        keys(&mut e, "w");
        assert_eq!(e.cur, pos(0, 4));
        keys(&mut e, "dw");
        assert_eq!(body(&e), "two \nfour", "dw on the last word stays on the line");
        keys(&mut e, "u");
        assert_eq!(body(&e), "two three\nfour");
        keys(&mut e, "<C-r>");
        assert_eq!(body(&e), "two \nfour");
    }

    #[test]
    fn change_word_and_dot() {
        let mut e = ed("foo foo foo");
        keys(&mut e, "cwbar<Esc>");
        assert_eq!(body(&e), "bar foo foo");
        keys(&mut e, "w.");
        assert_eq!(body(&e), "bar bar foo");
        keys(&mut e, "w.");
        assert_eq!(body(&e), "bar bar bar");
        keys(&mut e, "uu");
        assert_eq!(body(&e), "bar foo foo");
    }

    #[test]
    fn yank_uses_clipboard() {
        let mut e = ed("one two\nthree");
        keys(&mut e, "yiw");
        assert_eq!(crate::util::paste_from_clipboard(), "one");
        // copied elsewhere since: p takes it
        crate::util::copy_to_clipboard("ext");
        keys(&mut e, "$p");
        assert_eq!(body(&e), "one twoext\nthree");
        // a delete is newer than the clipboard: p takes the deleted text
        keys(&mut e, "jdd");
        assert_eq!(crate::util::paste_from_clipboard(), "ext");
        keys(&mut e, "kp");
        assert_eq!(body(&e), "one twoext\nthree");
    }

    #[test]
    fn lines_yank_put() {
        let mut e = ed("a\nb\nc");
        keys(&mut e, "yyjp");
        assert_eq!(body(&e), "a\nb\na\nc");
        keys(&mut e, "ggdd");
        assert_eq!(body(&e), "b\na\nc");
        keys(&mut e, "Gp");
        assert_eq!(body(&e), "b\na\nc\na");
        keys(&mut e, "gg2dd");
        assert_eq!(body(&e), "c\na");
        keys(&mut e, "dj");
        assert_eq!(body(&e), "");
    }

    #[test]
    fn find_and_till() {
        let mut e = ed("call(a, b) done");
        keys(&mut e, "f(");
        assert_eq!(e.cur.x, 4);
        keys(&mut e, "ci(x<Esc>");
        assert_eq!(body(&e), "call(x) done");
        keys(&mut e, "0dt ");
        assert_eq!(body(&e), " done");
        keys(&mut e, "$x");
        assert_eq!(body(&e), " don");
    }

    #[test]
    fn text_objects() {
        let mut e = ed("say \"hello there\" now");
        keys(&mut e, "fhdi\"");
        assert_eq!(body(&e), "say \"\" now");
        let mut e = ed("alpha beta gamma");
        keys(&mut e, "wdaw");
        assert_eq!(body(&e), "alpha gamma");
        let mut e = ed("p1\np1\n\np2");
        keys(&mut e, "dap");
        assert_eq!(body(&e), "p2");
    }

    #[test]
    fn visual_modes() {
        let mut e = ed("abcdef\nghi\njkl");
        keys(&mut e, "lvlld");
        assert_eq!(body(&e), "aef\nghi\njkl");
        keys(&mut e, "jVjy");
        keys(&mut e, "ggP");
        assert_eq!(body(&e), "ghi\njkl\naef\nghi\njkl");
        keys(&mut e, "ggveU");
        assert_eq!(body(&e), "GHI\njkl\naef\nghi\njkl");
    }

    #[test]
    fn counts_and_join() {
        let mut e = ed("a b c d e");
        keys(&mut e, "3dw");
        assert_eq!(body(&e), "d e");
        let mut e = ed("one\n  two\nthree");
        keys(&mut e, "3J");
        assert_eq!(body(&e), "one two three");
    }

    #[test]
    fn replace_and_case() {
        let mut e = ed("abc");
        keys(&mut e, "rx");
        assert_eq!(body(&e), "xbc");
        keys(&mut e, "~~");
        assert_eq!(body(&e), "XBc");
        keys(&mut e, "0Ryz<Esc>");
        assert_eq!(body(&e), "yzc");
        keys(&mut e, "0g~iw");
        assert_eq!(body(&e), "YZC");
    }

    #[test]
    fn search_and_substitute() {
        let mut e = ed("red green\nblue green");
        keys(&mut e, "/green<CR>");
        assert_eq!(e.cur, pos(0, 4));
        keys(&mut e, "n");
        assert_eq!(e.cur, pos(1, 5));
        keys(&mut e, ":%s/green/gold/g<CR>");
        assert_eq!(body(&e), "red gold\nblue gold");
        keys(&mut e, "u");
        assert_eq!(body(&e), "red green\nblue green");
    }

    #[test]
    fn ex_commands() {
        let mut e = ed("x");
        assert_eq!(e.key(":"), Resp::Handled);
        keys(&mut e, "w");
        assert_eq!(e.key("<CR>"), Resp::Ex(Ex::Write));
        keys(&mut e, "ia<Esc>");
        keys(&mut e, ":q");
        assert_eq!(e.key("<CR>"), Resp::Handled, ":q refuses with changes");
        keys(&mut e, ":q!");
        assert_eq!(e.key("<CR>"), Resp::Ex(Ex::QuitForce));
        keys(&mut e, ":theme nord");
        assert_eq!(e.key("<CR>"), Resp::Ex(Ex::App("theme nord".into())));
        assert_eq!(e.key("<Space>"), Resp::Unhandled);
    }

    #[test]
    fn header_fields_and_completion() {
        let mut e = ed("To: \nCc: \nSubject: \n\nbody");
        e.completers.insert("to".into(), Completer { items: vec!["Ada Lovelace <ada@x.org>".into(), "Bob <bob@y.org>".into()], list: true, paths: false });
        e.mode = VMode::Insert;
        e.set_cursor(0, 4);
        keys(&mut e, "lov");
        assert!(e.comp.as_ref().is_some_and(|c| c.items[0].starts_with("Ada")));
        keys(&mut e, "<Tab>");
        assert_eq!(e.lines[0].iter().collect::<String>(), "To: Ada Lovelace <ada@x.org>, ");
        keys(&mut e, "<CR>");
        assert_eq!(e.cur.y, 1, "Enter moves to the next header");
        keys(&mut e, "<CR><CR>");
        assert_eq!(e.cur, pos(4, 4), "then into the body");
        keys(&mut e, "<CR>x");
        assert_eq!(body(&e).lines().last(), Some("x"));
    }

    #[test]
    fn wrap_rows() {
        let mut e = ed("aaaa bbbb cccc dddd");
        e.width = 10;
        let rows = e.layout();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].start, rows[0].end), (0, 10));
        e.set_cursor(0, 2);
        keys(&mut e, "gj");
        assert_eq!(e.cur.x, 12);
    }

    #[test]
    fn wide_chars() {
        let mut e = ed("안녕 하세요");
        keys(&mut e, "w");
        assert_eq!(e.cur.x, 3);
        keys(&mut e, "x");
        assert_eq!(body(&e), "안녕 세요");
    }
}
