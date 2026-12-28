//! What must stay between the user and Bolo: the name of the ntfy topic, which is as
//! good as a password, and the token of the Discord bot. They have a file of their
//! own, so that nobody passes them on with the settings.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::paths::Paths;

/// Letters and digits that nobody mixes up.
const SIGNS: &[u8; 32] = b"abcdefghjkmnpqrstuvwxyz234567890";
/// So many of the last letters are remembered by their id.
const REMEMBERED: usize = 40;

/// How far one of the services has been heard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heard {
    /// When the newest letter was sent.
    pub until_ms: u64,
    /// The last ones, because several can be sent in one second.
    pub ids: Vec<String>,
}

impl Heard {
    /// Whether this letter is new. From now on it is not.
    pub fn is_new(&mut self, id: &str, sent_ms: u64) -> bool {
        if self.ids.iter().any(|known| known == id) {
            return false;
        }
        self.ids.push(id.to_owned());
        let surplus = self.ids.len().saturating_sub(REMEMBERED);
        self.ids.drain(..surplus);
        self.until_ms = self.until_ms.max(sent_ms);
        true
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Secrets {
    pub ntfy_topic: String,
    /// Only for a server that asks for one.
    pub ntfy_token: String,
    pub ntfy_heard: Heard,
    pub discord_token: String,
    /// The number of the Discord user to whom the bot belongs. Nobody else is heard.
    pub discord_owner: String,
    pub discord_heard: Heard,
}

impl Secrets {
    /// `unlock` turns the content of the file into plain text again. What cannot be
    /// read, for example because the folder comes from another computer, is empty.
    pub fn load(paths: &Paths, unlock: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Self {
        fs::read(paths.phone())
            .ok()
            .and_then(|content| unlock(&content))
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, paths: &Paths, lock: impl Fn(&[u8]) -> Option<Vec<u8>>) -> std::io::Result<()> {
        let text = serde_json::to_vec(self)?;
        let content = lock(&text).ok_or_else(|| std::io::Error::other("the system could not encrypt it"))?;
        let fresh = paths.phone().with_extension("new");
        fs::write(&fresh, content)?;
        restrict(&fresh)?;
        fs::rename(&fresh, paths.phone())
    }
}

/// Where the system does not encrypt it, at least nobody else may read it.
#[cfg(unix)]
fn restrict(file: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn restrict(_file: &std::path::Path) -> std::io::Result<()> {
    Ok(())
}

/// A name for a topic that nobody guesses: 26 signs with five bits each.
pub fn random_name() -> String {
    let mut bytes = [0u8; 26];
    fill(&mut bytes);
    let signs = bytes.iter().map(|byte| char::from(SIGNS[usize::from(byte % 32)]));
    format!("bolo-{}", signs.collect::<String>())
}

/// Four digits, to tell questions apart.
pub fn random_digits() -> String {
    let mut bytes = [0u8; 4];
    fill(&mut bytes);
    format!("{:04}", u32::from_le_bytes(bytes) % 10_000)
}

fn fill(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("every system has random numbers");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_long_and_different() {
        let (first, second) = (random_name(), random_name());
        assert_ne!(first, second);
        for name in [first, second] {
            assert_eq!(name.len(), 31);
            assert!(name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'));
        }
        assert_eq!(random_digits().len(), 4);
    }

    #[test]
    fn nothing_is_heard_twice() {
        let mut heard = Heard::default();
        assert!(heard.is_new("a", 5_000));
        assert!(heard.is_new("b", 5_000), "in the same second");
        assert!(!heard.is_new("a", 5_000));
        assert_eq!(heard.until_ms, 5_000);
        for number in 0..100 {
            heard.is_new(&number.to_string(), 6_000 + number);
        }
        assert_eq!(heard.ids.len(), REMEMBERED);
        assert!(!heard.is_new("99", 6_099));
    }

    #[test]
    fn secrets_are_only_readable_with_the_key() {
        let folder = std::env::temp_dir().join(format!("bolo-secrets-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let paths = Paths::at(&folder);
        let turn = |text: &[u8]| Some(text.iter().map(|byte| byte ^ 0x5a).collect::<Vec<u8>>());
        assert_eq!(Secrets::load(&paths, turn), Secrets::default());
        let secrets = Secrets {
            discord_token: "secret".into(),
            ..Secrets::default()
        };
        secrets.save(&paths, turn).unwrap();
        let content = fs::read(paths.phone()).unwrap();
        assert!(!String::from_utf8_lossy(&content).contains("secret"));
        assert_eq!(Secrets::load(&paths, turn), secrets);
        assert_eq!(Secrets::load(&paths, |_| None), Secrets::default());
        fs::remove_dir_all(&folder).unwrap();
    }
}
