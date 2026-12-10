//! Names for phone numbers and addresses, from the Contacts databases on
//! disk (read-only; the same Full Disk Access that Mail needs covers them).

use rusqlite::{Connection, OpenFlags};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default)]
pub struct Contact {
    pub name: String,
    /// What Messages calls them in a group's title: the first name, or the
    /// whole name when there is no first name.
    pub short: String,
    pub handles: Vec<String>,
    /// Every form of the name (first, last, nickname, organization, both
    /// orders), for matching names other apps show.
    pub forms: Vec<String>,
}

#[derive(Default)]
pub struct Book {
    pub by_key: HashMap<String, usize>,
    pub people: Vec<Contact>,
}

impl Book {
    pub fn get(&self, handle: &str) -> Option<&Contact> {
        self.by_key.get(&key(handle)).map(|&i| &self.people[i])
    }
}

/// The lookup key for a handle: a lowercased address, or the last ten digits
/// of a phone number (so "+1 (352) 555-0100" and "3525550100" match).
pub fn key(handle: &str) -> String {
    let h = handle.trim();
    if h.contains('@') {
        return h.to_lowercase();
    }
    let digits: String = h.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() > 10 { digits[digits.len() - 10..].to_string() } else { digits }
}

fn sources() -> Vec<PathBuf> {
    let root = match crate::demo::dir() {
        Some(d) => d.join("AddressBook"),
        None => dirs::home_dir().unwrap_or_default().join("Library/Application Support/AddressBook"),
    };
    let mut v = vec![root.join("AddressBook-v22.abcddb")];
    if let Ok(rd) = std::fs::read_dir(root.join("Sources")) {
        for e in rd.flatten() {
            v.push(e.path().join("AddressBook-v22.abcddb"));
        }
    }
    v.retain(|p| p.exists());
    v
}

fn load() -> Book {
    let mut book = Book::default();
    for p in sources() {
        let Ok(c) = Connection::open_with_flags(&p, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX) else { continue };
        let mut people: HashMap<i64, Contact> = HashMap::new();
        if let Ok(mut st) = c.prepare("SELECT Z_PK, coalesce(ZFIRSTNAME,''), coalesce(ZLASTNAME,''), coalesce(ZORGANIZATION,''), coalesce(ZNICKNAME,'') FROM ZABCDRECORD") {
            let rows = st.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))
            });
            for (pk, first, last, org, nick) in rows.into_iter().flatten().flatten() {
                let (first, last) = (first.trim().to_string(), last.trim().to_string());
                let hangul = |s: &str| s.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
                let name = match (first.is_empty(), last.is_empty()) {
                    (false, false) if hangul(&first) || hangul(&last) => format!("{last}{first}"),
                    (false, false) => format!("{first} {last}"),
                    (false, true) => first.clone(),
                    (true, false) => last.clone(),
                    _ if !org.trim().is_empty() => org.trim().to_string(),
                    _ => nick.trim().to_string(),
                };
                if name.is_empty() {
                    continue;
                }
                let short = if !nick.trim().is_empty() {
                    nick.trim().to_string()
                } else if !first.is_empty() && !(hangul(&first) && !last.is_empty()) {
                    first.clone()
                } else {
                    name.clone()
                };
                let mut forms: Vec<String> = vec![name.clone(), short.clone(), first.clone(), last.clone(), format!("{last}{first}"), format!("{first} {last}"), org.trim().to_string(), nick.trim().to_string()];
                forms.retain(|f| !f.trim().is_empty());
                forms.dedup();
                people.insert(pk, Contact { name, short, handles: vec![], forms });
            }
        }
        for sql in [
            "SELECT ZOWNER, ZFULLNUMBER FROM ZABCDPHONENUMBER WHERE ZFULLNUMBER IS NOT NULL",
            "SELECT ZOWNER, ZADDRESS FROM ZABCDEMAILADDRESS WHERE ZADDRESS IS NOT NULL",
        ] {
            if let Ok(mut st) = c.prepare(sql) {
                let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)));
                for (owner, h) in rows.into_iter().flatten().flatten() {
                    if let Some(p) = people.get_mut(&owner) {
                        p.handles.push(h);
                    }
                }
            }
        }
        for (_, p) in people {
            if p.handles.is_empty() {
                continue;
            }
            book.people.push(p);
        }
    }
    book.people.sort_by_cached_key(|p| p.name.to_lowercase());
    for (i, p) in book.people.iter().enumerate() {
        for h in &p.handles {
            let k = key(h);
            if !k.is_empty() {
                book.by_key.entry(k).or_insert(i);
            }
        }
    }
    book
}

static BOOK: OnceLock<Mutex<(Instant, std::sync::Arc<Book>)>> = OnceLock::new();

/// The address book, re-read at most every ten minutes.
pub fn book() -> std::sync::Arc<Book> {
    let cell = BOOK.get_or_init(|| Mutex::new((Instant::now(), std::sync::Arc::new(load()))));
    let mut g = cell.lock().unwrap();
    if g.0.elapsed() > Duration::from_secs(600) {
        *g = (Instant::now(), std::sync::Arc::new(load()));
    }
    g.1.clone()
}

/// A phone number as people write it: "+13525550100" → "(352) 555-0100".
pub fn pretty_handle(h: &str) -> String {
    if h.contains('@') {
        return h.to_string();
    }
    let d: String = h.chars().filter(|c| c.is_ascii_digit()).collect();
    let us = |d: &str| format!("({}) {}-{}", &d[0..3], &d[3..6], &d[6..10]);
    if h.starts_with("+1") && d.len() == 11 {
        return us(&d[1..]);
    }
    if !h.starts_with('+') && d.len() == 10 {
        return us(&d);
    }
    h.to_string()
}

/// The name to show for a handle.
pub fn name_for(book: &Book, handle: &str) -> String {
    book.get(handle).map(|c| c.name.clone()).unwrap_or_else(|| pretty_handle(handle))
}

/// The short name (for group titles and sender labels).
/// Names a person may be shown by, and their number or address.
pub fn forms_for(book: &Book, handle: &str) -> Vec<String> {
    let mut v = book.get(handle).map(|c| c.forms.clone()).unwrap_or_default();
    v.push(pretty_handle(handle));
    v.push(handle.to_string());
    v
}

pub fn short_for(book: &Book, handle: &str) -> String {
    book.get(handle).map(|c| c.short.clone()).unwrap_or_else(|| pretty_handle(handle))
}
