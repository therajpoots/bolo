//! System-wide shortcuts with press and release.
//!
//! Normal shortcuts use `RegisterHotKey`: Windows tells Bolo when that one
//! combination is pressed, and Bolo never sees other keys. Only a lone modifier
//! such as Right Ctrl needs a keyboard hook, and so does Escape, which has to
//! work while the key for dictating is still down. The hook exists just while
//! one of them is wanted. It compares key codes and stores nothing.

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    MOD_WIN, VIRTUAL_KEY, VK_CAPITAL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
    VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, MsgWaitForMultipleObjects, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, WH_KEYBOARD_LL,
    WM_APP, WM_HOTKEY, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use super::input::{is_down, OWN_INPUT};
use crate::{Action, HotkeyEvent, PlatformError, Result, Shortcut};

/// Tells the thread to look at its command queue.
const WM_COMMANDS: u32 = WM_APP + 1;
/// How often a held key is checked for release.
const POLL_MS: u32 = 8;

enum Command {
    Bind(Action, Option<Shortcut>, Sender<Result<()>>),
    Quit,
}

pub struct Hotkeys {
    thread_id: u32,
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Hotkeys {
    /// `on_event` runs on the keyboard thread and must return quickly.
    pub fn start(on_event: impl Fn(HotkeyEvent) + Send + 'static) -> Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("bolo-hotkeys".into())
            .spawn(move || run(Box::new(on_event), &inbox, &ready))
            .map_err(|error| PlatformError::Other(error.to_string()))?;
        let thread_id = started
            .recv()
            .map_err(|_| PlatformError::Other("the shortcut thread did not start".into()))?;
        Ok(Self {
            thread_id,
            commands,
            thread: Some(thread),
        })
    }

    /// Replace the shortcut of `action`; `None` removes it.
    pub fn bind(&self, action: Action, shortcut: Option<Shortcut>) -> Result<()> {
        let (reply, result) = mpsc::channel();
        self.send(Command::Bind(action, shortcut, reply));
        result
            .recv()
            .unwrap_or_else(|_| Err(PlatformError::Other("the shortcut thread has stopped".into())))
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
        // SAFETY: posts a message without data to our own thread.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_COMMANDS, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

type Listener = Box<dyn Fn(HotkeyEvent)>;

/// A lone modifier being watched by the hook.
struct Watched {
    action: Action,
    key: u32,
    down: bool,
    interrupted: bool,
}

/// Escape, for as long as it belongs to Bolo.
#[derive(Debug, Clone, Copy, Default)]
struct Escape {
    wanted: bool,
    /// Pressed and not let go yet. Until then nobody else gets it, or a dialog
    /// would close when the key repeats.
    down: bool,
}

/// What to do with a key that may be Escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Not for Bolo.
    PassOn,
    /// Bolo's, and it was just pressed.
    Tell,
    /// Bolo's, but no news.
    Keep,
}

impl Escape {
    fn judge(&mut self, key: u32, pressed: bool) -> Verdict {
        if key != u32::from(VK_ESCAPE.0) || !(self.wanted || self.down) {
            return Verdict::PassOn;
        }
        let was_down = std::mem::replace(&mut self.down, pressed);
        match (pressed, was_down) {
            (true, false) => Verdict::Tell,
            // It was already down before Bolo wanted it.
            (false, false) => Verdict::PassOn,
            _ => Verdict::Keep,
        }
    }
}

thread_local! {
    /// The hook procedure has no user data, so it finds its state here. Windows
    /// always calls it on the thread that installed it.
    static WATCHED: RefCell<Vec<Watched>> = const { RefCell::new(Vec::new()) };
    static ESCAPE: Cell<Escape> = const { Cell::new(Escape { wanted: false, down: false }) };
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

fn notify(event: HotkeyEvent) {
    LISTENER.with_borrow(|listener| {
        if let Some(listener) = listener {
            listener(event);
        }
    });
}

fn id(action: Action) -> i32 {
    match action {
        Action::Dictate => 1,
        Action::NextMode => 2,
        Action::PasteLast => 3,
        Action::Cancel => 4,
        Action::Assistant => 5,
    }
}

const ACTIONS: [Action; 5] = [
    Action::Dictate,
    Action::NextMode,
    Action::PasteLast,
    Action::Cancel,
    Action::Assistant,
];

fn run(on_event: Listener, inbox: &Receiver<Command>, ready: &Sender<u32>) {
    LISTENER.set(Some(on_event));
    let mut message = MSG::default();
    let mut registered: Vec<(Action, VIRTUAL_KEY)> = Vec::new();
    let mut held: Vec<(Action, VIRTUAL_KEY)> = Vec::new();
    let mut hook: Option<HHOOK> = None;
    // SAFETY: standard message loop; every hotkey and hook registered on this
    // thread is removed on this thread.
    unsafe {
        // Peeking creates the message queue, so posted commands cannot be lost.
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());
        'running: loop {
            let timeout = if held.is_empty() { INFINITE } else { POLL_MS };
            MsgWaitForMultipleObjects(None, false, timeout, QS_ALLINPUT);
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                match message.message {
                    WM_HOTKEY => {
                        let pressed = registered
                            .iter()
                            .find(|(action, _)| id(*action) as usize == message.wParam.0);
                        if let Some(pressed) = pressed {
                            held.push(*pressed);
                            notify(HotkeyEvent::Pressed(pressed.0));
                        }
                    }
                    WM_COMMANDS => {
                        while let Ok(command) = inbox.try_recv() {
                            match command {
                                Command::Quit => break 'running,
                                Command::Bind(action, shortcut, reply) => {
                                    unbind(action, &mut registered, &mut held);
                                    let result = shortcut
                                        .map_or(Ok(()), |shortcut| bind(action, &shortcut, &mut registered))
                                        .and_then(|()| adjust(&mut hook));
                                    let _ = reply.send(result);
                                }
                            }
                        }
                        // Escape may have been let go only now.
                        let _ = adjust(&mut hook);
                    }
                    _ => {}
                }
            }
            held.retain(|(action, key)| {
                let still_down = is_down(*key);
                if !still_down {
                    notify(HotkeyEvent::Released(*action));
                }
                still_down
            });
        }
        for action in ACTIONS {
            unbind(action, &mut registered, &mut held);
        }
        ESCAPE.set(Escape::default());
        let _ = adjust(&mut hook);
    }
}

/// Have the hook exactly while it is needed.
unsafe fn adjust(hook: &mut Option<HHOOK>) -> Result<()> {
    let escape = ESCAPE.get();
    let is_needed = escape.wanted || escape.down || WATCHED.with_borrow(|watched| !watched.is_empty());
    if is_needed && hook.is_none() {
        let installed = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0)
            .map_err(|error| PlatformError::Other(error.message()))?;
        *hook = Some(installed);
    } else if !is_needed {
        if let Some(hook) = hook.take() {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
    Ok(())
}

unsafe fn unbind(
    action: Action,
    registered: &mut Vec<(Action, VIRTUAL_KEY)>,
    held: &mut Vec<(Action, VIRTUAL_KEY)>,
) {
    if registered.iter().any(|(bound, _)| *bound == action) {
        let _ = UnregisterHotKey(None, id(action));
    }
    registered.retain(|(bound, _)| *bound != action);
    held.retain(|(bound, _)| *bound != action);
    WATCHED.with_borrow_mut(|watched| watched.retain(|key| key.action != action));
    if action == Action::Cancel {
        ESCAPE.set(Escape {
            wanted: false,
            ..ESCAPE.get()
        });
    }
}

unsafe fn bind(
    action: Action,
    shortcut: &Shortcut,
    registered: &mut Vec<(Action, VIRTUAL_KEY)>,
) -> Result<()> {
    if action == Action::Cancel {
        ESCAPE.set(Escape {
            wanted: true,
            ..ESCAPE.get()
        });
        // The hook hears nothing while a program that runs as administrator is in
        // front. This does, but only without other keys, and only if no other
        // program has asked for Escape before.
        if RegisterHotKey(None, id(action), MOD_NOREPEAT, u32::from(VK_ESCAPE.0)).is_ok() {
            registered.push((action, VK_ESCAPE));
        }
        return Ok(());
    }
    match shortcut {
        Shortcut::Combination { modifiers, key } => {
            let key = virtual_key(key).ok_or_else(|| PlatformError::BadShortcut(shortcut.to_string()))?;
            let mut flags: HOT_KEY_MODIFIERS = MOD_NOREPEAT;
            for (active, flag) in [
                (modifiers.ctrl, MOD_CONTROL),
                (modifiers.alt, MOD_ALT),
                (modifiers.shift, MOD_SHIFT),
                (modifiers.meta, MOD_WIN),
            ] {
                if active {
                    flags |= flag;
                }
            }
            RegisterHotKey(None, id(action), flags, u32::from(key.0))
                .map_err(|_| PlatformError::ShortcutTaken(shortcut.to_string()))?;
            registered.push((action, key));
        }
        Shortcut::LoneModifier(name) => {
            let key = match name.as_str() {
                "RightCtrl" => VK_RCONTROL,
                "RightAlt" => VK_RMENU,
                "RightShift" => VK_RSHIFT,
                "LeftCtrl" => VK_LCONTROL,
                "LeftAlt" => VK_LMENU,
                "CapsLock" => VK_CAPITAL,
                _ => return Err(PlatformError::BadShortcut(name.clone())),
            };
            let key = u32::from(key.0);
            // Two actions cannot have the same key.
            if WATCHED.with_borrow(|watched| watched.iter().any(|other| other.key == key)) {
                return Err(PlatformError::ShortcutTaken(shortcut.to_string()));
            }
            WATCHED.with_borrow_mut(|watched| {
                watched.push(Watched {
                    action,
                    key,
                    down: false,
                    interrupted: false,
                });
            });
        }
    }
    Ok(())
}

unsafe extern "system" fn on_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for this hook type `data` points to a KBDLLHOOKSTRUCT.
        let key = &*(data.0 as *const KBDLLHOOKSTRUCT);
        let pressed = matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        // Not Bolo's own Ctrl+V. Keys from other programs count: that is how a
        // mouse button or a remapped key can be the key to hold.
        if key.dwExtraInfo != OWN_INPUT {
            let mut escape = ESCAPE.get();
            let verdict = escape.judge(key.vkCode, pressed);
            ESCAPE.set(escape);
            if verdict != Verdict::PassOn {
                if verdict == Verdict::Tell {
                    notify(HotkeyEvent::Pressed(Action::Cancel));
                } else if !escape.wanted && !escape.down {
                    // The hook may not be needed any more, but cannot go from here.
                    let _ = PostThreadMessageW(GetCurrentThreadId(), WM_COMMANDS, WPARAM(0), LPARAM(0));
                }
                return LRESULT(1);
            }
            let events: Vec<HotkeyEvent> = WATCHED.with_borrow_mut(|watched| {
                watched
                    .iter_mut()
                    .filter_map(|watched| track(watched, key.vkCode, pressed))
                    .collect()
            });
            events.into_iter().for_each(notify);
            if is_reserved(key.vkCode) && !is_down(VK_SHIFT) {
                // Windows never sees the key, so it does not switch to capitals.
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, message, data)
}

/// Caps Lock, while it is the key to hold.
fn is_reserved(key: u32) -> bool {
    key == u32::from(VK_CAPITAL.0)
        && WATCHED.with_borrow(|watched| watched.iter().any(|watched| watched.key == key))
}

fn track(watched: &mut Watched, key: u32, pressed: bool) -> Option<HotkeyEvent> {
    if key == watched.key {
        let was_down = std::mem::replace(&mut watched.down, pressed);
        let interrupted = watched.interrupted;
        if pressed && !was_down {
            watched.interrupted = false;
            return Some(HotkeyEvent::Pressed(watched.action));
        }
        return (!pressed && was_down && !interrupted).then_some(HotkeyEvent::Released(watched.action));
    }
    if pressed && watched.down && !watched.interrupted {
        watched.interrupted = true;
        return Some(HotkeyEvent::Interrupted(watched.action));
    }
    None
}

pub(super) fn virtual_key(name: &str) -> Option<VIRTUAL_KEY> {
    let code = match name {
        "Backspace" => 0x08,
        "Tab" => 0x09,
        "Enter" => 0x0D,
        "Pause" => 0x13,
        "CapsLock" => 0x14,
        "Escape" => 0x1B,
        "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "Left" => 0x25,
        "Up" => 0x26,
        "Right" => 0x27,
        "Down" => 0x28,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "ScrollLock" => 0x91,
        ";" => 0xBA,
        "=" => 0xBB,
        "," => 0xBC,
        "-" => 0xBD,
        "." => 0xBE,
        "/" => 0xBF,
        "`" => 0xC0,
        "[" => 0xDB,
        "\\" => 0xDC,
        "]" => 0xDD,
        "'" => 0xDE,
        _ => {
            let mut characters = name.chars();
            let first = characters.next()?;
            match characters.as_str() {
                // Letters and digits have their ASCII codes.
                "" if first.is_ascii_alphanumeric() => first.to_ascii_uppercase() as u16,
                number if first == 'F' => {
                    let number: u16 = number.parse().ok()?;
                    (1..=24).contains(&number).then_some(0x6F + number)?
                }
                _ => return None,
            }
        }
    };
    Some(VIRTUAL_KEY(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_map_to_windows_codes() {
        for (name, code) in [
            ("A", 0x41),
            ("9", 0x39),
            ("F1", 0x70),
            ("F24", 0x87),
            ("Space", 0x20),
        ] {
            assert_eq!(virtual_key(name), Some(VIRTUAL_KEY(code)), "{name}");
        }
        assert_eq!(virtual_key("Nope"), None);
    }

    #[test]
    fn a_lone_modifier_ignores_repeats_and_combinations() {
        let right_ctrl = u32::from(VK_RCONTROL.0);
        let mut watched = Watched {
            action: Action::Dictate,
            key: right_ctrl,
            down: false,
            interrupted: false,
        };
        let mut press = |key: u32, down: bool| track(&mut watched, key, down);
        assert_eq!(
            press(right_ctrl, true),
            Some(HotkeyEvent::Pressed(Action::Dictate))
        );
        assert_eq!(press(right_ctrl, true), None, "key repeat");
        assert_eq!(
            press(right_ctrl, false),
            Some(HotkeyEvent::Released(Action::Dictate))
        );

        assert_eq!(
            press(right_ctrl, true),
            Some(HotkeyEvent::Pressed(Action::Dictate))
        );
        assert_eq!(
            press(0x43, true),
            Some(HotkeyEvent::Interrupted(Action::Dictate)),
            "Ctrl+C"
        );
        assert_eq!(press(0x43, true), None);
        assert_eq!(press(right_ctrl, false), None, "already interrupted");
        assert_eq!(press(0x43, true), None, "other keys alone are ignored");
    }

    #[test]
    fn escape_belongs_to_bolo_only_while_it_is_wanted() {
        let key = u32::from(VK_ESCAPE.0);
        let mut escape = Escape::default();
        assert_eq!(escape.judge(key, true), Verdict::PassOn, "nothing to send away");
        escape.wanted = true;
        assert_eq!(escape.judge(key, false), Verdict::PassOn, "was down before");
        assert_eq!(escape.judge(0x41, true), Verdict::PassOn, "another key");
        assert_eq!(escape.judge(key, true), Verdict::Tell);
        // The overlay is gone, but the finger is still on the key.
        escape.wanted = false;
        assert_eq!(escape.judge(key, true), Verdict::Keep, "key repeat");
        assert_eq!(escape.judge(key, false), Verdict::Keep);
        assert_eq!(
            escape.judge(key, true),
            Verdict::PassOn,
            "the next one is for the app"
        );
    }

    #[test]
    fn registering_reports_conflicts_and_releases_on_drop() {
        let shortcut = || Shortcut::parse("Ctrl+Alt+Shift+F23").unwrap();
        let first = Hotkeys::start(|_| {}).unwrap();
        let second = Hotkeys::start(|_| {}).unwrap();
        first.bind(Action::Dictate, Some(shortcut())).unwrap();
        assert_eq!(
            second.bind(Action::Dictate, Some(shortcut())),
            Err(PlatformError::ShortcutTaken("Ctrl+Alt+Shift+F23".into()))
        );
        drop(first);
        second.bind(Action::Dictate, Some(shortcut())).unwrap();
        second.bind(Action::Dictate, None).unwrap();
        // Two keys can be held, but not the same one for both.
        let alone = |name: &str| Some(Shortcut::parse(name).unwrap());
        second.bind(Action::Dictate, alone("RightCtrl")).unwrap();
        second.bind(Action::Assistant, alone("RightAlt")).unwrap();
        assert!(second.bind(Action::Assistant, alone("RightCtrl")).is_err());
        second.bind(Action::Dictate, None).unwrap();
        second.bind(Action::Assistant, None).unwrap();
    }
}
