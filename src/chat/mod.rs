//! Apple Messages: chats read from Messages' own database (`chat.db`), names
//! from Contacts, and actions through Messages.app (see `actions`).

pub mod actions;
pub mod contacts;
pub mod db;
pub mod pane;

/// The six classic tapbacks, in Messages' order: (type code, emoji, name as
/// Messages' accessibility actions call it).
pub const TAPBACKS: [(i64, &str, &str); 6] = [
    (2000, "❤️", "Heart"),
    (2001, "👍", "Thumbs up"),
    (2002, "👎", "Thumbs down"),
    (2003, "😂", "Ha ha!"),
    (2004, "‼️", "Exclamation mark"),
    (2005, "❓", "Question mark"),
];

pub fn tapback_emoji(kind: i64, emoji: &str) -> String {
    match kind {
        2006 if !emoji.is_empty() => emoji.to_string(),
        2007 => "🏷".into(),
        k => TAPBACKS.iter().find(|t| t.0 == k).map(|t| t.1.to_string()).unwrap_or_else(|| "•".into()),
    }
}
