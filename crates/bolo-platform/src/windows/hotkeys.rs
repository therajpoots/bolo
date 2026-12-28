//! System-wide shortcuts with press and release.
//!
//! Shortcuts that are only pressed use `RegisterHotKey`: Windows tells Bolo when
//! that one combination is pressed, and Bolo never sees other keys. A key that is
//! held needs a keyboard hook if a modifier is part of it, because of the order in
//! which fingers come down, see [`super::keys`]. So does Escape, which has to work
//! while the key for dictating is still down. The hook exists just while one of
//! them is wanted. It compares key codes and stores nothing.
//!
//! Windows removes a hook without a word if its program once took too long to
//! answer, which happens when a computer runs out of memory or processor time. So
//! this thread goes before others, its hook is renewed now and then, and
//! combinations are registered with Windows as well.

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, INFINITE, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    MOD_WIN, VIRTUAL_KEY, VK_CAPITAL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, MsgWaitForMultipleObjects, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    SystemParametersInfoW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, PM_NOREMOVE,
    PM_REMOVE, QS_ALLINPUT, SPI_GETKEYBOARDDELAY, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WH_KEYBOARD_LL,
    WM_APP, WM_HOTKEY, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use super::input::{self, is_down, OWN_INPUT};
use super::keys::{Board, Keys, Stroke};
use super::{front, rights};
use crate::{Action, HotkeyEvent, PlatformError, Result, Shortcut};

/// Tells the thread to look at its command queue.
const WM_COMMANDS: u32 = WM_APP + 1;
/// Tells the thread that Alt or the Windows key was used for a combination.
const WM_NO_MENU: u32 = WM_APP + 2;
/// How often a held key is checked for release.
const POLL_MS: u32 = 8;
/// How often keys are looked for that were let go out of sight.
const LOST_MS: u32 = 100;
/// How often the hook is renewed.
const RENEW: Duration = Duration::from_secs(15);
/// Between two signs of a key that repeats.
const REPEAT: Duration = Duration::from_millis(250);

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

/// A key that Windows reported, until it is let go.
struct Held {
    action: Action,
    key: VIRTUAL_KEY,
    /// While a program that runs as administrator is in front, Windows does not say
    /// whether a key is down. Then it counts as held for as long as it repeats.
    is_by_ear: bool,
    heard: Instant,
    repeats: bool,
}

impl Held {
    fn is_down(&self) -> bool {
        if !self.is_by_ear {
            return is_down(self.key);
        }
        let patience = if self.repeats {
            REPEAT
        } else {
            repeat_delay() + REPEAT
        };
        self.heard.elapsed() < patience
    }
}

/// How long a key is held before it begins to repeat, from the settings of Windows.
fn repeat_delay() -> Duration {
    let mut steps = 1u32;
    // SAFETY: Windows writes one number, from 0 to 3.
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETKEYBOARDDELAY,
            0,
            Some((&raw mut steps).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    Duration::from_millis(u64::from(steps.min(3) + 1) * 250)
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
    static BOARD: RefCell<Board> = RefCell::default();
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

/// The keyboard hook, while there is one.
#[derive(Default)]
struct Hook {
    installed: Option<HHOOK>,
    since: Option<Instant>,
}

impl Hook {
    /// Have it exactly while it is needed.
    unsafe fn adjust(&mut self) -> Result<()> {
        let escape = ESCAPE.get();
        let is_needed = escape.wanted || escape.down || BOARD.with_borrow(|board| !board.is_empty());
        if is_needed && self.installed.is_none() {
            self.install()?;
        } else if !is_needed {
            if let Some(hook) = self.installed.take() {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
        Ok(())
    }

    /// Put a new one in the place of the old one, if there is any.
    unsafe fn install(&mut self) -> Result<()> {
        let new = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0)
            .map_err(|error| PlatformError::Other(error.message()))?;
        if let Some(old) = self.installed.replace(new) {
            let _ = UnhookWindowsHookEx(old);
        }
        self.since = Some(Instant::now());
        Ok(())
    }

    /// Nobody is told when Windows takes a hook away, so it is not left to chance.
    unsafe fn renew(&mut self) {
        let is_old = self.since.is_some_and(|since| since.elapsed() >= RENEW);
        let is_quiet = !ESCAPE.get().down && BOARD.with_borrow(Board::is_at_rest);
        if self.installed.is_some() && is_old && is_quiet {
            let _ = self.install();
        }
    }
}

fn run(on_event: Listener, inbox: &Receiver<Command>, ready: &Sender<u32>) {
    LISTENER.set(Some(on_event));
    let mut message = MSG::default();
    let mut registered: Vec<(Action, VIRTUAL_KEY)> = Vec::new();
    let mut held: Vec<Held> = Vec::new();
    let mut hook = Hook::default();
    // SAFETY: standard message loop; every hotkey and hook registered on this
    // thread is removed on this thread.
    unsafe {
        // It does next to nothing, but Windows waits for it with every key.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        // Peeking creates the message queue, so posted commands cannot be lost.
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());
        'running: loop {
            let timeout = if !held.is_empty() {
                POLL_MS
            } else if BOARD.with_borrow(|board| !board.is_at_rest()) {
                LOST_MS
            } else if hook.installed.is_some() {
                RENEW.as_millis() as u32
            } else {
                INFINITE
            };
            MsgWaitForMultipleObjects(None, false, timeout, QS_ALLINPUT);
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                match message.message {
                    WM_HOTKEY => {
                        let pressed = registered
                            .iter()
                            .find(|(action, _)| id(*action) as usize == message.wParam.0);
                        if let Some((action, key)) = pressed {
                            on_reported(*action, *key, &mut held, &mut hook);
                        }
                    }
                    // Alt that was let go without another key opens a menu.
                    WM_NO_MENU => input::press_nothing(),
                    WM_COMMANDS => {
                        while let Ok(command) = inbox.try_recv() {
                            match command {
                                Command::Quit => break 'running,
                                Command::Bind(action, shortcut, reply) => {
                                    unbind(action, &mut registered, &mut held);
                                    let bound = shortcut
                                        .map_or(Ok(()), |shortcut| bind(action, &shortcut, &mut registered));
                                    // It works even if another program wants the same.
                                    let _ = reply.send(hook.adjust().and(bound));
                                }
                            }
                        }
                        // Escape may have been let go only now.
                        let _ = hook.adjust();
                    }
                    _ => {}
                }
            }
            held.retain(|held| {
                let still_down = held.is_down();
                if !still_down {
                    notify(HotkeyEvent::Released(held.action));
                }
                still_down
            });
            let lost = BOARD.with_borrow_mut(|board| {
                if board.is_at_rest() {
                    Vec::new()
                } else {
                    board.find_lost(Instant::now(), &is_key_down)
                }
            });
            lost.into_iter().for_each(notify);
            hook.renew();
        }
        for action in ACTIONS {
            unbind(action, &mut registered, &mut held);
        }
        ESCAPE.set(Escape::default());
        let _ = hook.adjust();
    }
}

/// Windows says that a combination was pressed. For one that is held, the hook
/// should have heard it first and kept it.
unsafe fn on_reported(action: Action, key: VIRTUAL_KEY, held: &mut Vec<Held>, hook: &mut Hook) {
    if let Some(known) = held.iter_mut().find(|held| held.action == action) {
        known.heard = Instant::now();
        known.repeats = true;
        return;
    }
    if BOARD.with_borrow(|board| board.is_held(action)) {
        return;
    }
    let is_by_ear = !rights::is_administrator() && front::app().is_some_and(|app| app.elevated);
    if !is_by_ear && hook.installed.is_some() && is_held_key(action) {
        // It is deaf.
        let _ = hook.install();
    }
    held.push(Held {
        action,
        key,
        is_by_ear,
        heard: Instant::now(),
        repeats: false,
    });
    notify(HotkeyEvent::Pressed(action));
}

/// Whether the key of this action is held, instead of only pressed.
fn is_held_key(action: Action) -> bool {
    matches!(action, Action::Dictate | Action::Assistant)
}

fn is_key_down(key: u32) -> bool {
    is_down(VIRTUAL_KEY(key as u16))
}

unsafe fn unbind(action: Action, registered: &mut Vec<(Action, VIRTUAL_KEY)>, held: &mut Vec<Held>) {
    if registered.iter().any(|(bound, _)| *bound == action) {
        let _ = UnregisterHotKey(None, id(action));
    }
    registered.retain(|(bound, _)| *bound != action);
    held.retain(|held| held.action != action);
    BOARD.with_borrow_mut(|board| board.remove(action));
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
            let is_watched = is_held_key(action) && !modifiers.is_empty();
            if is_watched {
                watch(
                    action,
                    shortcut,
                    Keys::Together {
                        modifiers: *modifiers,
                        key: u32::from(key.0),
                    },
                )?;
            }
            // A key that is held shows by repeating that it is still down.
            let mut flags = if is_held_key(action) {
                HOT_KEY_MODIFIERS(0)
            } else {
                MOD_NOREPEAT
            };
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
            RegisterHotKey(None, id(action), flags, u32::from(key.0)).map_err(|_| {
                if is_watched {
                    PlatformError::ShortcutShared(shortcut.to_string())
                } else {
                    PlatformError::ShortcutTaken(shortcut.to_string())
                }
            })?;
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
            watch(action, shortcut, Keys::Alone(u32::from(key.0)))?;
        }
    }
    Ok(())
}

/// Have the hook look out for these keys.
fn watch(action: Action, shortcut: &Shortcut, keys: Keys) -> Result<()> {
    BOARD.with_borrow_mut(|board| {
        // Two actions cannot have the same keys.
        if board.has(keys) {
            return Err(PlatformError::ShortcutTaken(shortcut.to_string()));
        }
        board.add(action, keys);
        Ok(())
    })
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
            let stroke = Stroke {
                key: key.vkCode,
                pressed,
                is_injected: key.flags.contains(LLKHF_INJECTED),
                at: Instant::now(),
            };
            let meaning = BOARD.with_borrow_mut(|board| board.hear(&stroke, &is_key_down));
            meaning.events.into_iter().for_each(notify);
            if meaning.opens_menu {
                // Not from here: while a hook is at work, no other key gets through.
                let _ = PostThreadMessageW(GetCurrentThreadId(), WM_NO_MENU, WPARAM(0), LPARAM(0));
            }
            if meaning.is_kept {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, message, data)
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
        first.bind(Action::NextMode, Some(shortcut())).unwrap();
        assert_eq!(
            second.bind(Action::NextMode, Some(shortcut())),
            Err(PlatformError::ShortcutTaken("Ctrl+Alt+Shift+F23".into()))
        );
        // A key to hold works in spite of that, and the user is told.
        assert_eq!(
            second.bind(Action::Dictate, Some(shortcut())),
            Err(PlatformError::ShortcutShared("Ctrl+Alt+Shift+F23".into()))
        );
        assert_eq!(
            second.bind(Action::Assistant, Some(shortcut())),
            Err(PlatformError::ShortcutTaken("Ctrl+Alt+Shift+F23".into())),
            "it belongs to dictation"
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
