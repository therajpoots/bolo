//! What Bolo remembers between two starts that is not a setting.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::paths::Paths;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// The user has been told that Bolo goes on after its window is closed.
    pub knows_the_tray: bool,
    /// When GitHub last answered, in milliseconds since 1970.
    pub looked_ms: u64,
    /// The version the user does not want.
    pub skipped: Option<String>,
    /// "Later" was the answer. Nobody is asked again before this time, …
    pub quiet_until_ms: u64,
    /// … unless there is a version that is newer than this one.
    pub postponed: Option<String>,
}

impl Memory {
    pub fn load(paths: &Paths) -> Self {
        fs::read(paths.memory())
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    /// Losing this is no harm, so nobody hears about a failure.
    pub fn save(&self, paths: &Paths) {
        if let Ok(text) = serde_json::to_vec_pretty(self) {
            let _ = fs::write(paths.memory(), text);
        }
    }

    /// Whether the user wants to be asked about this version now.
    pub fn may_ask(&self, version: &str, now_ms: u64) -> bool {
        let is_another = self
            .postponed
            .as_deref()
            .is_some_and(|postponed| postponed != version);
        self.skipped.as_deref() != Some(version) && (now_ms >= self.quiet_until_ms || is_another)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_means_no() {
        let mut memory = Memory::default();
        assert!(memory.may_ask("9.1.0", 5));
        memory.quiet_until_ms = 10;
        assert!(!memory.may_ask("9.1.0", 9));
        assert!(memory.may_ask("9.1.0", 10));
        memory.postponed = Some("9.1.0".into());
        assert!(!memory.may_ask("9.1.0", 9), "tomorrow");
        assert!(memory.may_ask("9.1.1", 9), "that one is new");
        memory.skipped = Some("9.1.0".into());
        assert!(!memory.may_ask("9.1.0", 10));
        assert!(
            memory.may_ask("9.2.0", 10),
            "the one after it is worth asking about"
        );
    }

    #[test]
    fn it_survives_a_restart() {
        let root = std::env::temp_dir().join(format!("bolo-memory-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let paths = Paths::at(&root);
        assert_eq!(Memory::load(&paths), Memory::default());
        let memory = Memory {
            knows_the_tray: true,
            skipped: Some("9.1.0".into()),
            ..Memory::default()
        };
        memory.save(&paths);
        assert_eq!(Memory::load(&paths), memory);
        fs::remove_dir_all(root).unwrap();
    }
}
