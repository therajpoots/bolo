//! Writing to Bolo from a phone, over Wi-Fi or the mobile network. Either service
//! carries the messages: ntfy, or a Discord bot of the user's own. Nothing here
//! knows what a message means; that is decided in `bolo-runtime`.
//!
//! Both are off until the user connects them, because then the names of open programs
//! and documents leave this computer.

mod answer;
pub mod discord;
pub mod ntfy;
mod secrets;

use std::time::Duration;

pub use answer::answer;
pub use discord::Discord;
pub use ntfy::Ntfy;
pub use secrets::{random_digits, random_name, Heard, Secrets};

/// What was sent this long before Bolo connected is late.
const LATE_MS: u64 = 90_000;
/// Both services give a sign at least every 45 seconds. After this long without one,
/// the connection is gone, whatever the system says.
const SILENCE: Duration = Duration::from_secs(120);

/// What the user wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letter {
    /// Given by the service.
    pub id: String,
    pub text: String,
    /// Milliseconds since 1970.
    pub sent_ms: u64,
    /// It was sent long before Bolo could hear it. What was wanted then need not be
    /// wanted now.
    pub is_late: bool,
}

/// What Bolo writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    /// Shown with two buttons.
    pub question: Option<Question>,
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            question: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The buttons send "yes" or "no" and this, so that an old one is no answer to a
    /// new question.
    pub code: String,
    /// What the buttons say.
    pub yes: String,
    pub no: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// From now on everything is heard.
    Connected,
    Letter(Letter),
}

/// Why nothing is heard any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// Trying again helps only when the user has changed something.
    Final(String),
    /// It may work in a moment.
    Passing(String),
}

/// One way to the phone.
pub trait Line: Send + Sync {
    /// Hear what the user writes, until the connection breaks or `is_over`. First comes
    /// what was written after `since`, in milliseconds since 1970, and not heard.
    fn listen(
        &self,
        since: Option<u64>,
        hear: &mut dyn FnMut(Event),
        is_over: &dyn Fn() -> bool,
    ) -> Result<(), Trouble>;

    fn send(&self, reply: &Reply) -> Result<(), String>;

    /// Show the user that an answer is on its way, where the service can do that.
    fn show_that_it_works(&self) {}
}

/// At most `bytes` of a text, cut at the end of a line or a word.
fn shortened(text: &str, bytes: usize) -> String {
    const MORE: &str = " \u{2026}";
    if text.len() <= bytes {
        return text.to_owned();
    }
    let mut end = bytes.saturating_sub(MORE.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let part = &text[..end];
    let cut = part
        .rfind(['\n', ' '])
        .filter(|cut| *cut > end / 2)
        .unwrap_or(end);
    format!("{}{MORE}", part[..cut].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_messages_are_cut_at_a_word() {
        assert_eq!(shortened("short", 10), "short");
        assert_eq!(shortened("one two three four", 14), "one two \u{2026}");
        let urdu = "\u{6a9}".repeat(40);
        let cut = shortened(&urdu, 31);
        assert!(cut.len() <= 31 && cut.ends_with('\u{2026}'), "{cut}");
    }
}
