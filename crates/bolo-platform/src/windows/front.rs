//! The windows of other apps: which one is in front, and getting one there.
//!
//! Windows lets a program do that only if it had the last key press or click, and
//! otherwise just lets the button in the taskbar blink. The assistant's key need
//! not count, since a lone modifier is only overheard. A mouse event without a
//! movement and without a button does.

use std::ffi::c_void;

use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, TRUE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindowAsync, ASFW_ANY, GWL_EXSTYLE, SW_RESTORE,
    WM_CLOSE, WS_EX_TOOLWINDOW,
};

use super::{input, rights};
use crate::AppInfo;

pub fn app() -> Option<AppInfo> {
    // SAFETY: a plain query.
    let window = unsafe { GetForegroundWindow() };
    (!window.is_invalid()).then(|| describe(window))
}

/// The windows with a button in the taskbar, the front one first.
pub fn windows() -> Vec<AppInfo> {
    unsafe extern "system" fn note(window: HWND, list: LPARAM) -> BOOL {
        // The list outlives the call to `EnumWindows`, which is the only caller.
        let list = &mut *(list.0 as *mut Vec<HWND>);
        list.push(window);
        TRUE
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `note` runs only during the call.
    unsafe {
        let _ = EnumWindows(Some(note), LPARAM(&raw mut all as isize));
    }
    all.into_iter()
        .filter(|window| is_app_window(*window))
        .map(describe)
        .collect()
}

/// Shown and with a title. "Cloaked" are the windows of Store apps that sleep, and
/// those on another virtual desktop.
fn is_app_window(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: plain queries, and `cloaked` is as large as announced.
    unsafe {
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        );
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        cloaked == 0
            && IsWindowVisible(window).as_bool()
            && GetWindowTextLengthW(window) > 0
            && style & WS_EX_TOOLWINDOW.0 == 0
    }
}

fn describe(window: HWND) -> AppInfo {
    let mut process_id = 0u32;
    let mut title = [0u16; 512];
    let mut bounds = RECT::default();
    // SAFETY: plain queries. A window that is gone leaves everything empty.
    let length = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process_id));
        let _ = GetWindowRect(window, &mut bounds);
        GetWindowTextW(window, &mut title).max(0) as usize
    };
    let title = String::from_utf16_lossy(&title[..length]);
    let (executable, elevated) = rights::describe_process(process_id);
    AppInfo {
        window: window.0 as isize,
        executable,
        elevated: elevated && !rights::is_administrator(),
        is_bolo: process_id == std::process::id() && title == "Bolo",
        title,
        bounds: (
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
        ),
    }
}

/// Let the app that Bolo is about to start come to the front by itself.
pub fn make_way() {
    input::count_as_last();
    // SAFETY: a plain call. Refused, it changes nothing.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

pub fn bring(window: isize) {
    let window = HWND(window as *mut c_void);
    input::count_as_last();
    // SAFETY: with a window that is gone, these calls just fail.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}

/// The same as a click on its X. Returns whether the window was told.
pub fn close(window: isize) -> bool {
    let window = HWND(window as *mut c_void);
    // SAFETY: with a window that is gone, this just fails.
    unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
}

/// End the program of a window. It gets no chance to save anything.
pub fn end(window: isize) -> bool {
    let mut process_id = 0u32;
    // SAFETY: the process handle is closed again. A window that is gone has no process.
    unsafe {
        GetWindowThreadProcessId(HWND(window as *mut c_void), Some(&mut process_id));
        if process_id == 0 || process_id == std::process::id() {
            return false;
        }
        let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, process_id) else {
            return false;
        };
        let is_ended = TerminateProcess(process, 1).is_ok();
        let _ = CloseHandle(process);
        is_ended
    }
}

/// Windows says so if a window has not reacted for five seconds.
pub fn is_frozen(window: isize) -> bool {
    // SAFETY: a plain query.
    unsafe { IsHungAppWindow(HWND(window as *mut c_void)) }.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only looks. No window is touched.
    #[test]
    #[ignore = "needs a desktop"]
    fn the_windows_of_apps_are_listed() {
        let windows = windows();
        for window in &windows {
            println!(
                "{:>10x} {:<28} {}",
                window.window, window.executable, window.title
            );
        }
        assert!(windows
            .iter()
            .all(|window| window.window != 0 && !window.title.is_empty()));
    }
}
