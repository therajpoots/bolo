//! Where Bolo keeps its files.

use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    /// In order: the `BOLO_DATA_DIR` variable, the folder that `package` got from
    /// the system when Bolo is installed as one, a `data` folder next to the
    /// program (a portable install), or the usual per-user folder.
    pub fn discover(package: Option<PathBuf>) -> Self {
        let explicit = env::var_os("BOLO_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let portable = || {
            let folder = env::current_exe().ok()?.parent()?.join("data");
            folder.is_dir().then_some(folder)
        };
        Self::at(explicit.or(package).or_else(portable).unwrap_or_else(per_user))
    }

    /// Helper processes are started with this path, so it must not depend on
    /// the current folder.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            root: std::path::absolute(&root).unwrap_or(root),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub fn memory(&self) -> PathBuf {
        self.root.join("memory.json")
    }

    /// The secrets of the connection to the phone.
    pub fn phone(&self) -> PathBuf {
        self.root.join("phone.bin")
    }

    pub fn history(&self) -> PathBuf {
        self.root.join("history.db")
    }

    pub fn models(&self) -> PathBuf {
        self.root.join("models")
    }

    /// Speech engine and language-model server binaries.
    pub fn engines(&self) -> PathBuf {
        self.root.join("engines")
    }

    pub fn recordings(&self) -> PathBuf {
        self.root.join("recordings")
    }

    pub fn exports(&self) -> PathBuf {
        self.root.join("exports")
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// New versions of Bolo that wait to be installed.
    pub fn updates(&self) -> PathBuf {
        self.root.join("updates")
    }
}

fn per_user() -> PathBuf {
    let home = || env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    if cfg!(windows) {
        env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join("AppData").join("Local"))
            .join("Bolo")
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Application Support").join("Bolo")
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".local").join("share"))
            .join("bolo")
    }
}
