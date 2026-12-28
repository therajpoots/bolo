//! Synthetic key presses.

use std::time::{Duration, Instant};

use bolo_core::config::PasteKeys;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC,
    VIRTUAL_KEY, VK_CONTROL, VK_INSERT, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RETURN,
    VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_V,
};

use crate::{PlatformError, Result};

const MODIFIERS: [VIRTUAL_KEY; 8] = [
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
];
/// A key code no keyboard produces and no program reacts to.
const UNASSIGNED: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// Marks the key presses Bolo makes, so its own shortcuts can ignore them.
pub const OWN_INPUT: usize = 0x424F_4C4F;

pub fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: a plain query. The top bit means "down right now".
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

fn key(key: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if matches!(key, VK_INSERT | VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                // SAFETY: a plain lookup. Some programs read only the scan code.
                wScan: unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OWN_INPUT,
            },
        },
    }
}

fn unicode(unit: u16, up: bool) -> INPUT {
    let up = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: KEYEVENTF_UNICODE | up,
                time: 0,
                dwExtraInfo: OWN_INPUT,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> Result<()> {
    // SAFETY: the slice and the element size describe valid INPUT structures.
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(PlatformError::Other(
            "Windows blocked the key press. The text is on the clipboard: press Ctrl+V.".into(),
        ))
    }
}

/// Make Bolo the program with the last input, by moving the mouse nowhere.
pub(super) fn count_as_last() {
    let _ = send(&[INPUT {
        r#type: INPUT_MOUSE,
        ..INPUT::default()
    }]);
}

/// The user may still hold the shortcut's keys, and Ctrl+Shift+V is not Ctrl+V.
/// Wait a moment for them to let go, then let go for them.
pub fn release_modifiers() {
    let started = Instant::now();
    while MODIFIERS.iter().any(|key| is_down(*key)) {
        if started.elapsed() > Duration::from_millis(350) {
            // Releasing Alt or Win alone would open a menu; a neutral key
            // press in between prevents that.
            let mut inputs = vec![key(UNASSIGNED, false), key(UNASSIGNED, true)];
            inputs.extend(
                MODIFIERS
                    .into_iter()
                    .filter(|modifier| is_down(*modifier))
                    .map(|modifier| key(modifier, true)),
            );
            let _ = send(&inputs);
            return;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// Alt or the Windows key alone opens a menu when it is let go, unless there was
/// another key in between.
pub(super) fn press_nothing() {
    let _ = send(&[key(UNASSIGNED, false), key(UNASSIGNED, true)]);
}

pub(super) fn press(modifiers: &[VIRTUAL_KEY], main: VIRTUAL_KEY) -> Result<()> {
    let mut inputs: Vec<INPUT> = modifiers.iter().map(|modifier| key(*modifier, false)).collect();
    inputs.push(key(main, false));
    inputs.push(key(main, true));
    inputs.extend(modifiers.iter().rev().map(|modifier| key(*modifier, true)));
    send(&inputs)
}

pub fn press_paste(keys: PasteKeys) -> Result<()> {
    match keys {
        PasteKeys::CtrlV => press(&[VK_CONTROL], VK_V),
        PasteKeys::CtrlShiftV => press(&[VK_CONTROL, VK_SHIFT], VK_V),
        PasteKeys::ShiftInsert => press(&[VK_SHIFT], VK_INSERT),
    }
}

/// Ctrl+Insert copies like Ctrl+C does, but in a terminal without a selection
/// Ctrl+C would stop the running program.
pub fn press_copy() -> Result<()> {
    release_modifiers();
    press(&[VK_CONTROL], VK_INSERT)
}

pub fn type_text(text: &str) -> Result<()> {
    let mut inputs = Vec::new();
    for character in text.chars() {
        if character == '\n' {
            inputs.extend([key(VK_RETURN, false), key(VK_RETURN, true)]);
        } else if character != '\r' {
            let mut units = [0u16; 2];
            for unit in character.encode_utf16(&mut units) {
                inputs.extend([unicode(*unit, false), unicode(*unit, true)]);
            }
        }
    }
    // In small groups; some programs drop characters when flooded.
    for group in inputs.chunks(48) {
        send(group)?;
        std::thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}
