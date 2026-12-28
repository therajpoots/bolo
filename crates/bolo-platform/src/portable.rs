//! macOS and Linux (X11). Compiled in CI, not yet tested on real desktops.

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arboard::Clipboard;
use bolo_core::assistant::Folder;
use bolo_core::config::{InsertMethod, PasteKeys};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use global_hotkey::hotkey::{Code, HotKey, Modifiers as Mods};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::{
    Action, AppInfo, Connection, Desktop, HotkeyEvent, InsertOptions, Permission, PermissionState,
    PlatformError, Result, Shortcut,
};

fn other(error: impl std::fmt::Display) -> PlatformError {
    PlatformError::Other(error.to_string())
}

/// Only Windows restarts Bolo, with other rights or as a newer version.
pub fn wait_for_predecessor() {}

pub fn start_successor(_arguments: &[&str]) -> Result<()> {
    Err(other("Start Bolo again yourself."))
}

/// Only Windows has packages of this kind.
pub mod package {
    use std::path::{Path, PathBuf};

    pub fn is_package() -> bool {
        false
    }

    pub fn data_folder() -> Option<PathBuf> {
        None
    }

    pub fn started_with_system() -> bool {
        false
    }

    pub fn run_as_installer() -> Option<i32> {
        None
    }

    pub fn install(_file: &Path, _start: Option<&[&str]>) -> crate::Result<()> {
        Err(super::other("This is a package for Windows."))
    }
}

/// The Start menu of Windows, by which its search finds Bolo.
pub mod start_menu {
    use std::path::Path;

    use crate::StartMenuEntry;

    pub fn claim_app_id() {}

    pub fn keep_entry(_program: &Path) -> crate::Result<StartMenuEntry> {
        Ok(StartMenuEntry::NotWanted)
    }
}

/// Nothing is drawn without a page yet.
pub mod pane {
    use std::time::Duration;

    use crate::pane::{Letters, Screen};

    pub struct Pane;

    impl Pane {
        pub fn new() -> Option<Self> {
            None
        }

        pub fn show(&mut self, _pixels: &[u32], _width: usize, _place: (i32, i32), _opacity: f32) {}

        pub fn rest(&self, time: Duration) {
            std::thread::sleep(time);
        }
    }

    pub fn letters(_text: &str, _size: f32, _room: usize) -> Letters {
        Letters::default()
    }

    pub fn prefers_calm() -> bool {
        false
    }

    pub fn screen_in_use() -> Option<Screen> {
        None
    }

    pub fn pixels(_area: (i32, i32, i32, i32), _width: u32, _height: u32) -> Option<Vec<[u8; 3]>> {
        None
    }
}

pub fn has_privileged_twin(_window_class: &str) -> bool {
    false
}

pub fn show_message(text: &str) {
    eprintln!("{text}");
}

/// Must be created and used on the main thread on macOS.
pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    bound: Arc<Mutex<Vec<(Action, HotKey)>>>,
}

impl Hotkeys {
    pub fn start(on_event: impl Fn(HotkeyEvent) + Send + 'static) -> Result<Self> {
        let manager = GlobalHotKeyManager::new().map_err(other)?;
        let bound: Arc<Mutex<Vec<(Action, HotKey)>>> = Arc::default();
        let known = Arc::clone(&bound);
        std::thread::spawn(move || {
            while let Ok(event) = GlobalHotKeyEvent::receiver().recv() {
                let action = known
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .iter()
                    .find(|(_, hotkey)| hotkey.id() == event.id())
                    .map(|(action, _)| *action);
                if let Some(action) = action {
                    on_event(match event.state() {
                        HotKeyState::Pressed => HotkeyEvent::Pressed(action),
                        HotKeyState::Released => HotkeyEvent::Released(action),
                    });
                }
            }
        });
        Ok(Self { manager, bound })
    }

    pub fn bind(&self, action: Action, shortcut: Option<Shortcut>) -> Result<()> {
        let mut bound = self.bound.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(index) = bound.iter().position(|(known, _)| *known == action) {
            let (_, hotkey) = bound.remove(index);
            self.manager.unregister(hotkey).map_err(other)?;
        }
        if let Some(shortcut) = shortcut {
            let hotkey = hotkey(&shortcut).ok_or_else(|| PlatformError::BadShortcut(shortcut.to_string()))?;
            self.manager
                .register(hotkey)
                .map_err(|_| PlatformError::ShortcutTaken(shortcut.to_string()))?;
            bound.push((action, hotkey));
        }
        Ok(())
    }
}

fn hotkey(shortcut: &Shortcut) -> Option<HotKey> {
    let Shortcut::Combination { modifiers, key } = shortcut else {
        // Lone modifiers need a system-wide event tap, which is Windows-only here.
        return None;
    };
    let mut flags = Mods::empty();
    flags.set(Mods::CONTROL, modifiers.ctrl);
    flags.set(Mods::ALT, modifiers.alt);
    flags.set(Mods::SHIFT, modifiers.shift);
    flags.set(Mods::META, modifiers.meta);
    let code_name = match key.as_str() {
        ";" => "Semicolon".to_owned(),
        "=" => "Equal".to_owned(),
        "," => "Comma".to_owned(),
        "-" => "Minus".to_owned(),
        "." => "Period".to_owned(),
        "/" => "Slash".to_owned(),
        "`" => "Backquote".to_owned(),
        "[" => "BracketLeft".to_owned(),
        "\\" => "Backslash".to_owned(),
        "]" => "BracketRight".to_owned(),
        "'" => "Quote".to_owned(),
        "Up" | "Down" | "Left" | "Right" => format!("Arrow{key}"),
        name if name.len() == 1 && name.chars().all(|c| c.is_ascii_digit()) => format!("Digit{name}"),
        name if name.len() == 1 => format!("Key{name}"),
        name => name.to_owned(),
    };
    let code: Code = code_name.parse().ok()?;
    Some(HotKey::new(Some(flags), code))
}

#[derive(Debug, Default)]
pub struct PortableDesktop;

const OPENER: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

const COMMAND: Key = if cfg!(target_os = "macos") {
    Key::Meta
} else {
    Key::Control
};

fn press(modifiers: &[Key], key: Key) -> Result<()> {
    let mut keyboard = Enigo::new(&Settings::default()).map_err(other)?;
    for modifier in modifiers {
        keyboard.key(*modifier, Direction::Press).map_err(other)?;
    }
    let pressed = keyboard.key(key, Direction::Click).map_err(other);
    for modifier in modifiers.iter().rev() {
        keyboard.key(*modifier, Direction::Release).map_err(other)?;
    }
    pressed
}

impl Desktop for PortableDesktop {
    fn foreground_app(&self) -> Option<AppInfo> {
        None
    }

    fn insert(&self, text: &str, options: &InsertOptions) -> Result<()> {
        match options.method {
            InsertMethod::CopyOnly => return self.copy(text),
            InsertMethod::Type => {
                let mut keyboard = Enigo::new(&Settings::default()).map_err(other)?;
                keyboard.text(text).map_err(other)?;
                return if options.keep_copy {
                    self.copy(text.trim_end())
                } else {
                    Ok(())
                };
            }
            InsertMethod::Paste => {}
        }
        let afterwards = if options.keep_copy {
            Some(text.trim_end().to_owned())
        } else if options.restore_clipboard {
            self.clipboard_text()
        } else {
            None
        };
        self.copy(text)?;
        // The user needs a moment to let go of the shortcut.
        std::thread::sleep(Duration::from_millis(120));
        match options.keys {
            PasteKeys::CtrlShiftV => press(&[COMMAND, Key::Shift], Key::Unicode('v'))?,
            _ => press(&[COMMAND], Key::Unicode('v'))?,
        }
        if let Some(afterwards) = afterwards {
            std::thread::sleep(options.restore_delay);
            if self.clipboard_text().as_deref() == Some(text) {
                self.copy(&afterwards)?;
            }
        }
        Ok(())
    }

    fn selected_text(&self) -> Result<Option<String>> {
        let previous = self.clipboard_text();
        self.copy("")?;
        press(&[COMMAND], Key::Unicode('c'))?;
        std::thread::sleep(Duration::from_millis(180));
        let selected = self.clipboard_text().filter(|text| !text.is_empty());
        if let Some(previous) = previous {
            self.copy(&previous)?;
        }
        Ok(selected)
    }

    fn clipboard_text(&self) -> Option<String> {
        Clipboard::new().ok()?.get_text().ok()
    }

    fn copy(&self, text: &str) -> Result<()> {
        Clipboard::new()
            .and_then(|mut clipboard| clipboard.set_text(text.to_owned()))
            .map_err(other)
    }

    fn permissions(&self) -> Vec<Permission> {
        if cfg!(target_os = "macos") {
            vec![
                Permission {
                    id: "microphone",
                    name: "Microphone",
                    state: PermissionState::Unknown,
                    explanation: "System Settings → Privacy & Security → Microphone: allow Bolo.".into(),
                    action: Some("Open settings"),
                },
                Permission {
                    id: "accessibility",
                    name: "Accessibility",
                    state: PermissionState::Unknown,
                    explanation: "System Settings → Privacy & Security → Accessibility: allow Bolo, so \
                                  it can paste into other apps."
                        .into(),
                    action: Some("Open settings"),
                },
                Permission {
                    id: "screen",
                    name: "Screen & System Audio Recording",
                    state: PermissionState::Unknown,
                    explanation: "Only for meetings: allow Bolo to record system audio (macOS 14.6 or \
                                  later)."
                        .into(),
                    action: Some("Open settings"),
                },
            ]
        } else {
            vec![Permission {
                id: "session",
                name: "Desktop session",
                state: PermissionState::Unknown,
                explanation: "Shortcuts and pasting need an X11 session. Wayland does not let apps \
                              listen for shortcuts or type into other windows."
                    .into(),
                action: None,
            }]
        }
    }

    fn open_permission_settings(&self, id: &str) {
        let pane = match id {
            "microphone" => "Privacy_Microphone",
            "accessibility" => "Privacy_Accessibility",
            "screen" => "Privacy_ScreenCapture",
            _ => return,
        };
        let _ = Command::new("open")
            .arg(format!(
                "x-apple.systempreferences:com.apple.preference.security?{pane}"
            ))
            .spawn();
    }

    fn adopt(&self, _process_id: u32) {
        // Helpers are ended when Bolo quits; there is no crash-proof link here.
    }

    fn set_start_with_system(&self, _enabled: bool) -> Result<()> {
        Err(other("Add Bolo to your desktop's startup applications by hand."))
    }

    fn reveal(&self, path: &std::path::Path) {
        let folder = path.parent().unwrap_or(path);
        let _ = Command::new(OPENER).arg(folder).spawn();
    }

    fn open_page(&self, address: &str) {
        let _ = Command::new(OPENER).arg(address).spawn();
    }

    fn open_folder(&self, folder: Folder) {
        let name = match folder {
            Folder::Videos if cfg!(target_os = "macos") => "Movies",
            _ => folder.name(),
        };
        if let Some(home) = std::env::var_os("HOME") {
            let _ = Command::new(OPENER)
                .arg(std::path::Path::new(&home).join(name))
                .spawn();
        }
    }

    fn connections(&self) -> Option<Vec<Connection>> {
        None
    }
}
