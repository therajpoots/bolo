//! Windows 10 and 11.

mod apps;
mod clipboard;
mod condition;
mod front;
mod graphics;
mod hotkeys;
mod input;
mod jobs;
mod keys;
mod microphone;
mod network;
pub mod overlay;
pub mod package;
pub mod pane;
mod rights;
pub mod screen;
mod selection;
pub mod start_menu;
mod vault;

use std::ffi::c_void;
use std::path::Path;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ,
    RRF_RT_REG_SZ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT};
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, SHQueryUserNotificationState, ShellExecuteW,
    QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use bolo_core::assistant::Folder;
use bolo_core::config::InsertMethod;

use crate::{
    AppInfo, Battery, Connection, Desktop, InputVolume, InsertOptions, InstalledApp, Permission,
    PermissionState, PlatformError, Result, Shortcut,
};

pub use hotkeys::Hotkeys;
pub use rights::{has_privileged_twin, show_message, start_successor, wait_for_predecessor};

#[derive(Debug, Default)]
pub struct WindowsDesktop;

impl Desktop for WindowsDesktop {
    fn foreground_app(&self) -> Option<AppInfo> {
        front::app()
    }

    fn insert(&self, text: &str, options: &InsertOptions) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        if options.method == InsertMethod::CopyOnly {
            return self.copy(text);
        }
        // Windows silently drops input sent to a program with higher rights.
        if let Some(app) = self.foreground_app().filter(|app| app.elevated) {
            self.copy(text)?;
            return Err(PlatformError::ElevatedTarget { app: app.executable });
        }
        input::release_modifiers();
        match options.method {
            InsertMethod::Type => {
                input::type_text(text)?;
                if options.keep_copy {
                    self.copy(text.trim_end())?;
                }
                Ok(())
            }
            _ => clipboard::paste(text, options),
        }
    }

    fn selected_text(&self) -> Result<Option<String>> {
        selection::selected_text(self.foreground_app().as_ref())
    }

    fn clipboard_text(&self) -> Option<String> {
        clipboard::text()
    }

    fn installed_apps(&self) -> Vec<InstalledApp> {
        apps::installed()
    }

    fn launch(&self, app: &InstalledApp, for_text: bool) -> Result<()> {
        apps::launch(app, for_text)
    }

    fn windows(&self) -> Vec<AppInfo> {
        front::windows()
    }

    fn bring_forward(&self, window: &AppInfo) {
        front::bring(window.window);
    }

    fn close(&self, window: &AppInfo) -> Result<()> {
        let failed = |reason: &str| {
            Err(PlatformError::Other(format!(
                "Bolo cannot close {}{reason}.",
                window.executable
            )))
        };
        if window.elevated {
            return failed(", because it runs as administrator");
        }
        if front::close(window.window) {
            Ok(())
        } else {
            failed("")
        }
    }

    fn end(&self, window: &AppInfo) -> Result<()> {
        // Store apps share this program, and all of them would be gone.
        let is_shared = window.executable.eq_ignore_ascii_case("applicationframehost.exe");
        if !is_shared && !window.elevated && front::end(window.window) {
            return Ok(());
        }
        Err(PlatformError::Other(format!(
            "Windows does not let Bolo end {}.",
            window.executable
        )))
    }

    fn is_frozen(&self, window: &AppInfo) -> bool {
        front::is_frozen(window.window)
    }

    fn battery(&self) -> Option<Battery> {
        condition::battery()
    }

    fn unused_for(&self) -> Option<Duration> {
        condition::unused_for()
    }

    fn protect(&self, secret: &[u8]) -> Option<Vec<u8>> {
        vault::protect(secret)
    }

    fn unprotect(&self, content: &[u8]) -> Option<Vec<u8>> {
        vault::unprotect(content)
    }

    fn press(&self, shortcut: &Shortcut) -> Result<()> {
        let bad = || PlatformError::BadShortcut(shortcut.to_string());
        let Shortcut::Combination { modifiers, key } = shortcut else {
            return Err(bad());
        };
        let main = hotkeys::virtual_key(key).ok_or_else(bad)?;
        let held: Vec<VIRTUAL_KEY> = [
            (modifiers.ctrl, VK_CONTROL),
            (modifiers.alt, VK_MENU),
            (modifiers.shift, VK_SHIFT),
            (modifiers.meta, VK_LWIN),
        ]
        .into_iter()
        .filter_map(|(is_held, key)| is_held.then_some(key))
        .collect();
        input::release_modifiers();
        input::press(&held, main)
    }

    fn copy(&self, text: &str) -> Result<()> {
        clipboard::set_text(text, false)
    }

    fn is_administrator(&self) -> bool {
        rights::is_administrator()
    }

    fn start_as_administrator(&self) -> Result<()> {
        rights::start_as_administrator()
    }

    fn permissions(&self) -> Vec<Permission> {
        let microphone = if package::is_package() {
            package::microphone_access()
        } else {
            microphone_access()
        };
        let level = microphone::volume(None);
        let silenced = level
            .as_ref()
            .is_some_and(|level| level.is_muted || level.share < 0.02);
        vec![
            Permission {
                id: "microphone",
                name: "Microphone access",
                state: microphone,
                explanation: match microphone {
                    PermissionState::Granted => "Bolo may use the microphone.",
                    PermissionState::Unknown => "Windows asks when you dictate for the first time. Say yes.",
                    PermissionState::Denied if package::is_package() => {
                        "Windows is blocking the microphone. Open Settings, then turn on \"Microphone \
                         access\", \"Let apps access your microphone\" and Bolo in the list."
                    }
                    PermissionState::Denied => {
                        "Windows is blocking the microphone. Open Settings, then turn on \"Microphone \
                         access\" and \"Let desktop apps access your microphone\"."
                    }
                }
                .into(),
                action: Some("Open settings"),
            },
            Permission {
                id: "microphone-level",
                name: "Microphone level",
                state: match &level {
                    None => PermissionState::Unknown,
                    Some(_) if silenced => PermissionState::Denied,
                    Some(_) => PermissionState::Granted,
                },
                explanation: match level {
                    None => "No microphone is connected.".into(),
                    Some(level) if level.is_muted => "The microphone is muted in Windows. Press the \
                                                   mute key on your keyboard, or unmute it in \
                                                   Settings → System → Sound."
                        .into(),
                    Some(level) if silenced => format!(
                        "The input volume is {:.0}%. Raise it in Settings → System → Sound.",
                        level.share * 100.0
                    ),
                    Some(level) => format!("Not muted, input volume {:.0}%.", level.share * 100.0),
                },
                action: Some("Open settings"),
            },
            Permission {
                id: "insert",
                name: "Working in other apps",
                state: PermissionState::Granted,
                explanation: if rights::is_administrator() {
                    "Bolo runs as administrator, so it works everywhere. Files cannot be dropped on \
                     its window then; choose them instead."
                        .into()
                } else {
                    "Windows needs no permission for this. The exception is a program that runs as \
                     administrator: while it is in front, Windows hides the key from Bolo and refuses \
                     its text."
                        .into()
                },
                action: (!rights::is_administrator()).then_some("Restart as administrator"),
            },
        ]
    }

    fn open_permission_settings(&self, id: &str) {
        match id {
            "microphone" => open("ms-settings:privacy-microphone"),
            "microphone-level" => open("ms-settings:sound"),
            _ => {}
        }
    }

    fn adopt(&self, process_id: u32) {
        jobs::adopt(process_id);
    }

    fn may_go_first(&self, card: &str) -> bool {
        !graphics::draws_a_screen(card)
    }

    fn go_first(&self, process_id: u32, first: bool) {
        graphics::go_first(process_id, first);
    }

    fn graphics_memory_in_use(&self, card: &str) -> Option<u64> {
        graphics::memory_in_use(card)
    }

    fn graphics_memory_moved_off(&self, card: &str, process_id: u32) -> Option<u64> {
        graphics::memory_moved_off(card, process_id)
    }

    fn close_network(&self, closed: bool) -> bool {
        jobs::close_network(closed)
    }

    fn may_interrupt(&self) -> bool {
        // SAFETY: a plain query.
        let state = unsafe { SHQueryUserNotificationState() };
        !state.is_ok_and(|state| {
            [
                QUNS_NOT_PRESENT,
                QUNS_BUSY,
                QUNS_RUNNING_D3D_FULL_SCREEN,
                QUNS_PRESENTATION_MODE,
            ]
            .contains(&state)
        })
    }

    fn set_start_with_system(&self, enabled: bool) -> Result<()> {
        if package::is_package() {
            return package::set_start_with_system(enabled);
        }
        const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
        const NAME: PCWSTR = w!("Bolo");
        let failed = |message: String| PlatformError::Other(message);
        // SAFETY: the buffers outlive the calls.
        unsafe {
            if !enabled {
                // Deleting a value that is not there is fine.
                let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME);
                return Ok(());
            }
            let program = std::env::current_exe().map_err(|error| failed(error.to_string()))?;
            let command: Vec<u16> = format!("\"{}\" --hidden\0", program.display())
                .encode_utf16()
                .collect();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0,
                Some(command.as_ptr().cast::<c_void>()),
                (command.len() * 2) as u32,
            )
            .ok()
            .map_err(|error| failed(error.message()))
        }
    }

    fn reveal(&self, path: &Path) {
        let path = HSTRING::from(path);
        ask_the_shell(move || {
            // SAFETY: the item list is freed after its last use.
            unsafe {
                let item = ILCreateFromPathW(&path);
                if !item.is_null() {
                    let _ = SHOpenFolderAndSelectItems(item, None, 0);
                    ILFree(Some(item));
                }
            }
        });
    }

    fn open_page(&self, address: &str) {
        front::make_way();
        // A browser that Bolo starts would be one of its helpers, without network.
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let explorer = Path::new(&windows).join("explorer.exe");
        let _ = jobs::start_outside(&explorer, &[address.to_owned()]);
    }

    fn open_folder(&self, folder: Folder) {
        // The names of the shell, because these folders can be anywhere.
        self.open_page(match folder {
            Folder::Downloads => "shell:Downloads",
            Folder::Documents => "shell:Personal",
            Folder::Desktop => "shell:Desktop",
            Folder::Pictures => "shell:My Pictures",
            Folder::Music => "shell:My Music",
            Folder::Videos => "shell:My Video",
        });
    }

    fn connections(&self) -> Option<Vec<Connection>> {
        Some(network::connections())
    }

    fn input_volume(&self, microphone: Option<&str>) -> Option<InputVolume> {
        microphone::volume(microphone)
    }

    fn set_input_volume(&self, device: &str, decibels: f32) -> bool {
        microphone::set_volume(device, decibels)
    }
}

fn open(target: &str) {
    let target = HSTRING::from(target);
    // SAFETY: the strings outlive the call.
    ask_the_shell(move || unsafe {
        ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL);
    });
}

/// Have the desktop open something. Starting `explorer.exe` instead would make it
/// one of Bolo's helpers: without network, and closed together with Bolo.
fn ask_the_shell<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    std::thread::spawn(move || {
        // SAFETY: COM is initialised for this thread, which ends right after.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        work()
    })
}

fn registry_text(root: HKEY, key: &str, value: &str) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: `buffer` is large enough for `size` bytes and outlives the call.
    unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let length = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buffer[..length]))
}

/// Windows has three switches: the device, this user, and desktop apps.
fn microphone_access() -> PermissionState {
    const STORE: &str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    let switches = [
        registry_text(HKEY_LOCAL_MACHINE, STORE, "Value"),
        registry_text(HKEY_CURRENT_USER, STORE, "Value"),
        registry_text(HKEY_CURRENT_USER, &format!(r"{STORE}\NonPackaged"), "Value"),
    ];
    // Older versions of Windows have no switch, and then nothing is blocked.
    if switches
        .iter()
        .flatten()
        .any(|value| value.eq_ignore_ascii_case("deny"))
    {
        PermissionState::Denied
    } else {
        PermissionState::Granted
    }
}
