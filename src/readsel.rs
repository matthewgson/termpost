//! Selecting text in the (read-only) mail reader: vim-style visual mode
//! (`v`, `V`) and mouse drags. Positions are (line, char) in the reader's
//! rendered lines, as drawn.

use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

#[derive(Clone, Debug)]
pub struct Sel {
    pub anchor: Pos,
    pub cur: Pos,
    /// Selecting: false is the cursor alone (the first `v`), which moves
    /// with the anchor until a second `v` / `V` starts the selection.
    pub active: bool,
    /// Whole lines (`V`).
    pub linewise: bool,
    /// Made with the mouse: copied on release and shown until the next key or
    /// click, but not a mode (keys act as usual).
    pub mouse: bool,
    /// The column j/k try to keep.
    pub want: usize,
}

impl Sel {
    pub fn new(at: Pos, linewise: bool, mouse: bool) -> Sel {
        Sel { anchor: at, cur: at, active: true, linewise, mouse, want: at.col }
    }

    /// Just the cursor, nothing selected yet.
    pub fn cursor(at: Pos) -> Sel {
        Sel { active: false, ..Sel::new(at, false, false) }
    }

    /// (start, end), end inclusive, in reading order.
    pub fn range(&self) -> (Pos, Pos) {
        if self.anchor <= self.cur { (self.anchor, self.cur) } else { (self.cur, self.anchor) }
    }

    /// The selected chars of `line` (start, end exclusive), if any.
    pub fn cols_on(&self, line: usize, len: usize) -> Option<(usize, usize)> {
        let (a, b) = self.range();
        if !self.active || line < a.line || line > b.line {
            return None;
        }
        if self.linewise {
            return Some((0, len.max(1)));
        }
        let s = if line == a.line { a.col } else { 0 };
        let e = if line == b.line { (b.col + 1).min(len.max(1)) } else { len.max(1) };
        Some((s.min(e), e))
    }

    /// The selected text, lines joined with newlines.
    pub fn text(&self, lines: &[String]) -> String {
        let (a, b) = self.range();
        let mut out: Vec<String> = Vec::new();
        for l in a.line..=b.line.min(lines.len().saturating_sub(1)) {
            let chars: Vec<char> = lines[l].chars().collect();
            let (s, e) = self.cols_on(l, chars.len()).unwrap_or((0, 0));
            let e = e.min(chars.len());
            out.push(chars[s.min(e)..e].iter().collect::<String>().trim_end().to_string());
        }
        let mut t = out.join("\n");
        if self.linewise {
            t.push('\n');
        }
        t
    }
}

fn len(lines: &[String], l: usize) -> usize {
    lines.get(l).map(|s| s.chars().count()).unwrap_or(0)
}

fn char_at(lines: &[String], p: Pos) -> Option<char> {
    lines.get(p.line).and_then(|s| s.chars().nth(p.col))
}

#[derive(PartialEq)]
enum Class {
    Space,
    Word,
    Punct,
}

fn class(c: Option<char>) -> Class {
    match c {
        None => Class::Space,
        Some(c) if c.is_whitespace() => Class::Space,
        Some(c) if c.is_alphanumeric() || c == '_' => Class::Word,
        _ => Class::Punct,
    }
}

/// One step forward (across lines); false at the end.
fn next(lines: &[String], p: &mut Pos) -> bool {
    if p.col + 1 < len(lines, p.line) {
        p.col += 1;
        return true;
    }
    if p.line + 1 < lines.len() {
        p.line += 1;
        p.col = 0;
        return true;
    }
    false
}

fn prev(lines: &[String], p: &mut Pos) -> bool {
    if p.col > 0 {
        p.col -= 1;
        return true;
    }
    if p.line > 0 {
        p.line -= 1;
        p.col = len(lines, p.line).saturating_sub(1);
        return true;
    }
    false
}

/// An empty line counts as a word of its own, as in vim.
fn cls(lines: &[String], p: Pos) -> Class {
    if len(lines, p.line) == 0 { Class::Punct } else { class(char_at(lines, p)) }
}

/// A flash jump (`s` in the reader's cursor mode): the characters typed, and
/// where they are on screen, nearest first, with labels.
#[derive(Clone, Debug, Default)]
pub struct Flash {
    pub pat: Vec<char>,
    pub matches: Vec<(Pos, Option<char>)>,
}

const FLASH_LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// Where `pat` appears in lines `first..last`, nearest to `cur` first. Labels
/// skip any letter that could continue the search (so typing more is safe).
/// Case is ignored unless `pat` has a capital.
pub fn flash_matches(lines: &[String], first: usize, last: usize, cur: Pos, pat: &[char]) -> Vec<(Pos, Option<char>)> {
    let smart = pat.iter().any(|c| c.is_uppercase());
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let eq = |a: char, b: char| if smart { a == b } else { low(a) == low(b) };
    let mut found: Vec<(usize, usize, Pos)> = Vec::new();
    let mut next = std::collections::HashSet::new();
    for (l, line) in lines.iter().enumerate().take(last).skip(first) {
        let cs: Vec<char> = line.chars().collect();
        for x in 0..cs.len() {
            if x + pat.len() > cs.len() || pat.is_empty() || !pat.iter().zip(&cs[x..]).all(|(&a, &b)| eq(a, b)) {
                continue;
            }
            let p = Pos { line: l, col: x };
            if p == cur {
                continue;
            }
            if let Some(&n) = cs.get(x + pat.len()) {
                next.insert(low(n));
            }
            found.push((l.abs_diff(cur.line), x.abs_diff(cur.col), p));
        }
    }
    found.sort();
    let mut labels = FLASH_LABELS.chars().filter(|c| !next.contains(c));
    found.into_iter().map(|(.., p)| (p, labels.next())).collect()
}

pub fn word_forward(lines: &[String], mut p: Pos) -> Pos {
    let start = cls(lines, p);
    let line0 = p.line;
    if start != Class::Space {
        while cls(lines, p) == start && p.line == line0 {
            if !next(lines, &mut p) {
                return p;
            }
        }
    }
    while cls(lines, p) == Class::Space {
        if !next(lines, &mut p) {
            return p;
        }
    }
    p
}

pub fn word_end(lines: &[String], mut p: Pos) -> Pos {
    if !next(lines, &mut p) {
        return p;
    }
    // unlike w, e doesn't stop on blank lines
    while class(char_at(lines, p)) == Class::Space {
        if !next(lines, &mut p) {
            return p;
        }
    }
    let c = cls(lines, p);
    loop {
        let mut q = p;
        if !next(lines, &mut q) || q.line != p.line || cls(lines, q) != c {
            return p;
        }
        p = q;
    }
}

pub fn word_back(lines: &[String], mut p: Pos) -> Pos {
    if !prev(lines, &mut p) {
        return p;
    }
    while cls(lines, p) == Class::Space {
        if !prev(lines, &mut p) {
            return p;
        }
    }
    let c = cls(lines, p);
    loop {
        let mut q = p;
        if !prev(lines, &mut q) || q.line != p.line || cls(lines, q) != c {
            return p;
        }
        p = q;
    }
}

/// Clamp a position to the text.
pub fn clamp(lines: &[String], p: Pos) -> Pos {
    let line = p.line.min(lines.len().saturating_sub(1));
    Pos { line, col: p.col.min(len(lines, line).saturating_sub(1)) }
}

pub fn first_nonblank(lines: &[String], l: usize) -> usize {
    lines.get(l).map(|s| s.chars().take_while(|c| c.is_whitespace()).count()).unwrap_or(0).min(len(lines, l).saturating_sub(1))
}

pub fn line_end(lines: &[String], l: usize) -> usize {
    len(lines, l).saturating_sub(1)
}

/// The next (dir 1) or previous (-1) blank line, like `}` / `{`.
pub fn paragraph(lines: &[String], l: usize, dir: i64) -> usize {
    let blank = |i: usize| lines.get(i).map(|s| s.trim().is_empty()).unwrap_or(true);
    let mut i = l as i64;
    // leave the blank run we're on
    while i >= 0 && (i as usize) < lines.len() && blank(i as usize) {
        i += dir;
    }
    while i >= 0 && (i as usize) < lines.len() && !blank(i as usize) {
        i += dir;
    }
    i.clamp(0, lines.len().saturating_sub(1) as i64) as usize
}

/// The char under screen column `cells` (counted from the text's left edge).
pub fn col_at(line: &str, cells: usize) -> usize {
    let mut x = 0;
    for (i, c) in line.chars().enumerate() {
        let w = c.width().unwrap_or(0);
        if cells < x + w.max(1) {
            return i;
        }
        x += w;
    }
    line.chars().count()
}

/// Screen cells (start, end) of chars `s..e` of `line`.
pub fn cells_of(line: &str, s: usize, e: usize) -> (usize, usize) {
    let mut x = 0;
    let (mut a, mut b) = (None, None);
    for (i, c) in line.chars().enumerate() {
        if i == s {
            a = Some(x);
        }
        if i == e {
            b = Some(x);
        }
        x += c.width().unwrap_or(0);
    }
    let a = a.unwrap_or(x);
    // an empty line or the end: show one cell
    let b = b.unwrap_or(x).max(a + 1);
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn words() {
        let t = l(&["Hello, world  again", "", "next line"]);
        let p = Pos { line: 0, col: 0 };
        assert_eq!(word_forward(&t, p), Pos { line: 0, col: 5 }); // ","
        assert_eq!(word_forward(&t, Pos { line: 0, col: 5 }), Pos { line: 0, col: 7 });
        assert_eq!(word_end(&t, p), Pos { line: 0, col: 4 });
        assert_eq!(word_back(&t, Pos { line: 0, col: 7 }), Pos { line: 0, col: 5 });
        assert_eq!(word_forward(&t, Pos { line: 0, col: 14 }), Pos { line: 1, col: 0 });
        assert_eq!(word_end(&t, Pos { line: 0, col: 18 }), Pos { line: 2, col: 3 });
    }

    #[test]
    fn selection_text() {
        let t = l(&["first line", "second line", "third"]);
        let mut s = Sel::new(Pos { line: 0, col: 6 }, false, false);
        s.cur = Pos { line: 1, col: 5 };
        assert_eq!(s.text(&t), "line\nsecond");
        s.linewise = true;
        assert_eq!(s.text(&t), "first line\nsecond line\n");
        // backwards
        let mut s = Sel::new(Pos { line: 1, col: 5 }, false, false);
        s.cur = Pos { line: 0, col: 6 };
        assert_eq!(s.text(&t), "line\nsecond");
    }

    #[test]
    fn wide_chars() {
        let line = "안녕 hi";
        assert_eq!(col_at(line, 0), 0);
        assert_eq!(col_at(line, 1), 0);
        assert_eq!(col_at(line, 2), 1);
        assert_eq!(col_at(line, 5), 3);
        assert_eq!(cells_of(line, 1, 2), (2, 4));
        assert_eq!(cells_of(line, 3, 5), (5, 7));
    }
}
