//! Everything Bolo needs from the desktop, behind one trait.
//!
//! | | Windows | macOS | Linux |
//! |---|---|---|---|
//! | Shortcuts | `RegisterHotKey`, key hook for keys to hold | Carbon hot keys | X11 grabs |
//! | Insert text | clipboard + `SendInput` | clipboard + CGEvent | clipboard + XTest |
//! | Selected text | UI Automation, then Ctrl+Insert | Cmd+C | Ctrl+C |
//! | Permissions | privacy registry, administrator rights | instructions | instructions |
//!
//! Windows is the complete, tested adapter. The other one is portable and is
//! compiled in CI, but has not been exercised on real desktops yet.

pub mod pane;
mod shortcut;

#[cfg(not(windows))]
mod portable;
#[cfg(windows)]
mod windows;

use std::net::SocketAddr;
use std::time::Duration;

use bolo_core::assistant::Folder;
use bolo_core::config::{InsertMethod, PasteKeys};
use serde::Serialize;

#[cfg(not(windows))]
pub use portable::{
    has_privileged_twin, package, show_message, start_menu, start_successor, wait_for_predecessor, Hotkeys,
    PortableDesktop as NativeDesktop,
};
pub use shortcut::{Modifiers, Shortcut};
#[cfg(windows)]
pub use windows::{
    has_privileged_twin, overlay, package, show_message, start_menu, start_successor, wait_for_predecessor,
    Hotkeys, WindowsDesktop as NativeDesktop,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    #[error("\"{0}\" cannot be used as a shortcut. Combine a key with Ctrl, Alt, Shift or Win, or use a function key.")]
    BadShortcut(String),
    #[error("Another app already uses {0}. Choose a different shortcut in Settings.")]
    ShortcutTaken(String),
    /// It works, but not for the other program any more.
    #[error("Another app wants {0} as well. While Bolo runs, it belongs to Bolo. If you need it there, choose a different shortcut in Settings.")]
    ShortcutShared(String),
    #[error("{app} runs as administrator, and Windows does not let other apps type into it. Your text is on the clipboard: press Ctrl+V.")]
    ElevatedTarget { app: String },
    #[error("The clipboard is locked by another app. Try again in a moment.")]
    ClipboardBusy,
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, PlatformError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Dictate,
    NextMode,
    PasteLast,
    /// Escape, bound only while Bolo shows something above the other windows.
    Cancel,
    /// Held like the key for dictating, but what is said is a command.
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed(Action),
    Released(Action),
    /// The lone modifier turned out to be part of a normal key combination.
    Interrupted(Action),
    /// The key of the first action turned out to be the beginning of a combination
    /// that belongs to the second one: Right Ctrl, and then Space. Only the second
    /// is told when the keys are let go.
    Turned {
        from: Action,
        into: Action,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppInfo {
    /// Tells the windows of a desktop apart, as long as they exist.
    pub window: isize,
    /// Executable file name, such as `slack.exe`.
    pub executable: String,
    pub title: String,
    /// It runs as administrator and Bolo does not, so Windows keeps them apart.
    pub elevated: bool,
    /// Bolo's main window.
    pub is_bolo: bool,
    /// Left, top, width and height in physical pixels.
    pub bounds: (i32, i32, i32, i32),
}

/// An app the user can start, as the Start menu lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    /// What the system knows it by; only [`Desktop::launch`] uses it.
    pub id: String,
}

/// What became of Bolo's entry in the Start menu, through which Windows Search
/// finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartMenuEntry {
    InOrder,
    Made,
    /// It was missing Bolo's application ID, or started a copy that is gone.
    Mended,
    /// It starts another copy of Bolo, which is still there.
    OtherCopy(std::path::PathBuf),
    /// The Windows package has one from Windows, the installer was told to leave
    /// it out, or this program was just built from the source.
    NotWanted,
}

/// How loud a microphone is set in the system.
#[derive(Debug, Clone, PartialEq)]
pub struct InputVolume {
    /// The system's own name for the microphone.
    pub device: String,
    /// From 0.0 to 1.0, as the system shows it to the user.
    pub share: f32,
    pub decibels: f32,
    /// It goes up to here. 0 dB is what the microphone delivers by itself.
    pub most_decibels: f32,
    pub is_muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    /// Or full, with the cable in.
    pub is_plugged_in: bool,
}

/// One TCP socket of some process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub local: SocketAddr,
    /// `None` for a socket that waits for connections.
    pub remote: Option<SocketAddr>,
    pub process: u32,
}

impl Connection {
    /// Both ends are on this computer. A listener counts only if nobody else
    /// can reach it.
    pub fn stays_on_this_computer(&self) -> bool {
        let local = self.local.ip().to_canonical();
        match self.remote {
            Some(remote) => remote.ip().to_canonical().is_loopback(),
            None => local.is_loopback(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct InsertOptions {
    pub method: InsertMethod,
    pub keys: PasteKeys,
    pub restore_clipboard: bool,
    pub restore_delay: Duration,
    /// Leave the text on the clipboard as well, so that it can be pasted again if it
    /// went to the wrong place. Then the clipboard is not restored.
    pub keep_copy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionState {
    Granted,
    Denied,
    /// The system does not say; the text explains how to check.
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Permission {
    pub id: &'static str,
    pub name: &'static str,
    pub state: PermissionState,
    pub explanation: String,
    /// What a button next to it says, if there is something to do.
    pub action: Option<&'static str>,
}

pub trait Desktop: Send + Sync {
    fn foreground_app(&self) -> Option<AppInfo>;

    /// Put `text` into the focused app.
    fn insert(&self, text: &str, options: &InsertOptions) -> Result<()>;

    /// Text selected in the focused app. The clipboard is left as it was.
    fn selected_text(&self) -> Result<Option<String>>;

    fn clipboard_text(&self) -> Option<String>;

    /// Leave `text` on the clipboard.
    fn copy(&self, text: &str) -> Result<()>;

    /// The apps of the Start menu.
    fn installed_apps(&self) -> Vec<InstalledApp> {
        Vec::new()
    }

    /// Start an app from that list. If a text follows, it begins with an empty
    /// document, where it can be told to.
    fn launch(&self, _app: &InstalledApp, _for_text: bool) -> Result<()> {
        Err(PlatformError::Other(
            "Bolo opens apps only on Windows so far.".into(),
        ))
    }

    /// The windows of apps, the front one first.
    fn windows(&self) -> Vec<AppInfo> {
        Vec::new()
    }

    /// Bring one of them to the front.
    fn bring_forward(&self, _window: &AppInfo) {}

    /// Close one of them, as its X does. The app may first ask whether to save, and
    /// then stays open until somebody answers.
    fn close(&self, _window: &AppInfo) -> Result<()> {
        Err(PlatformError::Other(
            "Bolo closes apps only on Windows so far.".into(),
        ))
    }

    /// End the program of a window at once. What it has not saved is lost. Only after
    /// the user has agreed to exactly that.
    fn end(&self, _window: &AppInfo) -> Result<()> {
        Err(PlatformError::Other(
            "Bolo ends programs only on Windows so far.".into(),
        ))
    }

    /// Whether the app of a window does not react any more.
    fn is_frozen(&self, _window: &AppInfo) -> bool {
        false
    }

    /// Of a laptop.
    fn battery(&self) -> Option<Battery> {
        None
    }

    /// Since when nobody has touched the keyboard or the mouse.
    fn unused_for(&self) -> Option<Duration> {
        None
    }

    /// Encrypt something so that only this user can read it on this computer. As it is,
    /// where the system offers nothing for that.
    fn protect(&self, secret: &[u8]) -> Option<Vec<u8>> {
        Some(secret.to_vec())
    }

    fn unprotect(&self, content: &[u8]) -> Option<Vec<u8>> {
        Some(content.to_vec())
    }

    /// Press a combination of keys, such as Ctrl+N, in the app in front.
    fn press(&self, _shortcut: &Shortcut) -> Result<()> {
        Err(PlatformError::Other(
            "Bolo presses keys only on Windows so far.".into(),
        ))
    }

    fn is_administrator(&self) -> bool {
        false
    }

    /// Start Bolo again as administrator, after the user agreed. This process
    /// must then quit; the new one waits for that.
    fn start_as_administrator(&self) -> Result<()> {
        Err(PlatformError::Other("Only Windows needs this.".into()))
    }

    fn permissions(&self) -> Vec<Permission>;

    fn open_permission_settings(&self, id: &str);

    /// Make sure a helper process ends when Bolo does, even after a crash, and
    /// never reaches other computers.
    fn adopt(&self, process_id: u32);

    /// Whether Bolo's work may go before that of other programs on a graphics
    /// card. Not where a screen is drawn: everything on it would stutter.
    fn may_go_first(&self, _card: &str) -> bool {
        false
    }

    /// Have the graphics card do a helper's work before that of other programs.
    /// Only for short work that somebody waits for.
    fn go_first(&self, _process_id: u32, _first: bool) {}

    /// Bytes in use on a graphics card by all programs together. A program that
    /// asks the graphics driver only learns what it could get by pushing others
    /// out, and some cannot be pushed.
    fn graphics_memory_in_use(&self, _card: &str) -> Option<u64> {
        None
    }

    /// Bytes a helper wants on the graphics card but has in normal memory, where
    /// they were moved because other programs fill the card.
    fn graphics_memory_moved_off(&self, _card: &str, _process_id: u32) -> Option<u64> {
        None
    }

    /// Have the system itself stop this process and everything it starts from
    /// sending anything to other computers. Returns whether it does.
    fn close_network(&self, _closed: bool) -> bool {
        false
    }

    /// Whether this is a moment for a window that nobody asked for: not during a
    /// presentation, a game or a film, and not while the screen is locked.
    fn may_interrupt(&self) -> bool {
        true
    }

    fn set_start_with_system(&self, enabled: bool) -> Result<()>;

    /// The volume of a microphone, by its id in `bolo_audio` or by the system's own
    /// name, or of the default one. `None` where the system does not tell.
    fn input_volume(&self, _microphone: Option<&str>) -> Option<InputVolume> {
        None
    }

    /// Set it. `device` is that of [`InputVolume`]. Returns whether that worked.
    fn set_input_volume(&self, _device: &str, _decibels: f32) -> bool {
        false
    }

    /// Show a file in the system's file manager.
    fn reveal(&self, path: &std::path::Path);

    /// Open a web page in the user's browser.
    fn open_page(&self, address: &str);

    /// Open one of the user's own folders in the file manager.
    fn open_folder(&self, _folder: Folder) {}

    /// Every TCP socket on this computer, or `None` if the system does not say
    /// which process it belongs to.
    fn connections(&self) -> Option<Vec<Connection>>;
}

pub fn desktop() -> NativeDesktop {
    NativeDesktop
}
