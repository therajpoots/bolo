//! What it means when keys go down and up: a modifier held alone, such as Right
//! Ctrl, or a combination held together, such as Ctrl+Space.
//!
//! Windows reports a combination only if its modifiers go down first. Two fingers
//! that come down together are not that orderly: Space is often a few milliseconds
//! early, and then nothing happens, or the modifier counts as held alone. Here
//! neither the order matters nor which key is let go first.
//!
//! Nothing in this file touches the keyboard, so all of it can be tested.

use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_CAPITAL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
    VK_RWIN,
};

use crate::{Action, HotkeyEvent, Modifiers};

/// A held key repeats many times a second. After this long without a sign of it,
/// it is worth asking Windows whether it is still down.
const SILENCE: Duration = Duration::from_millis(1_200);

/// The keys of one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keys {
    /// One modifier and nothing else.
    Alone(u32),
    /// A key with at least one modifier.
    Together { modifiers: Modifiers, key: u32 },
}

/// A key goes down or up.
#[derive(Debug, Clone, Copy)]
pub struct Stroke {
    pub key: u32,
    pub pressed: bool,
    /// By a program, such as that of a mouse with extra buttons. Such a key does
    /// not repeat while it is held.
    pub is_injected: bool,
    pub at: Instant,
}

/// What follows from a stroke.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Meaning {
    pub events: Vec<HotkeyEvent>,
    /// It was for Bolo, so no other program hears of it.
    pub is_kept: bool,
    /// Alt or the Windows key is part of it. If nothing else follows, letting go of
    /// one of these opens a menu.
    pub opens_menu: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Up,
    Down,
    /// Still down, but it turned out to mean something else.
    Void,
}

#[derive(Debug)]
struct Watched {
    action: Action,
    keys: Keys,
    state: State,
    /// The key of a combination, without its modifiers, is down.
    key_is_down: bool,
    /// No other program was told that this key went down.
    is_secret: bool,
    is_injected: bool,
    seen: Instant,
    repeats: u32,
}

impl Watched {
    fn see(&mut self, stroke: &Stroke) {
        self.seen = stroke.at;
        self.is_injected |= stroke.is_injected;
    }

    fn begin(&mut self, stroke: &Stroke, state: State) {
        self.state = state;
        self.is_injected = stroke.is_injected;
        self.seen = stroke.at;
        self.repeats = 0;
    }

    /// The keys were let go where Bolo could not hear it: while a program that runs
    /// as administrator was in front, or the screen was locked.
    fn is_lost(&self, now: Instant, is_down: &dyn Fn(u32) -> bool) -> bool {
        if self.state == State::Up || self.is_injected || now.duration_since(self.seen) < SILENCE {
            return false;
        }
        match self.keys {
            // Windows does not know that this one is down, since it is kept from it.
            Keys::Alone(key) if key == code(VK_CAPITAL) => self.repeats > 1,
            Keys::Alone(key) => !is_down(key),
            Keys::Together { modifiers, .. } => !shares(modifiers, now_down(None, is_down)),
        }
    }
}

/// All keys that Bolo watches.
#[derive(Debug, Default)]
pub struct Board {
    watched: Vec<Watched>,
}

impl Board {
    pub fn add(&mut self, action: Action, keys: Keys) {
        self.watched.push(Watched {
            action,
            keys,
            state: State::Up,
            key_is_down: false,
            is_secret: false,
            is_injected: false,
            seen: Instant::now(),
            repeats: 0,
        });
    }

    pub fn remove(&mut self, action: Action) {
        self.watched.retain(|watched| watched.action != action);
    }

    pub fn is_empty(&self) -> bool {
        self.watched.is_empty()
    }

    pub fn has(&self, keys: Keys) -> bool {
        self.watched.iter().any(|watched| watched.keys == keys)
    }

    /// Whether the keys of this action are being held.
    pub fn is_held(&self, action: Action) -> bool {
        self.watched
            .iter()
            .any(|watched| watched.action == action && watched.state == State::Down)
    }

    pub fn is_at_rest(&self) -> bool {
        self.watched.iter().all(|watched| watched.state == State::Up)
    }

    /// `is_down` says which keys were down before this stroke.
    pub fn hear(&mut self, stroke: &Stroke, is_down: &dyn Fn(u32) -> bool) -> Meaning {
        let mut meaning = Meaning::default();
        let down = now_down(Some(stroke), is_down);
        self.follow(stroke, down, &mut meaning);
        if !(stroke.pressed && self.complete(stroke, down, is_down, &mut meaning)) {
            self.follow_alone(stroke, &mut meaning);
        }
        // Windows never sees Caps Lock while it is the key to hold, so it does not
        // switch to capitals. With Shift it still does.
        let is_caps_lock = stroke.key == code(VK_CAPITAL) && self.has(Keys::Alone(stroke.key));
        meaning.is_kept |= is_caps_lock && !down.shift;
        meaning
    }

    /// Combinations that are held already. They last until all their keys are up: a
    /// finger that slips does not cut a sentence off.
    fn follow(&mut self, stroke: &Stroke, down: Modifiers, meaning: &mut Meaning) {
        for watched in &mut self.watched {
            let Keys::Together { modifiers, key } = watched.keys else {
                continue;
            };
            if watched.state != State::Down {
                continue;
            }
            let mut is_over = false;
            if stroke.key == key {
                watched.key_is_down = stroke.pressed;
                watched.see(stroke);
                // It would go on typing spaces. But a program that heard it go down
                // has to hear it go up.
                meaning.is_kept |= stroke.pressed || watched.is_secret;
            } else if modifier(stroke.key).is_some() {
                watched.see(stroke);
            } else if stroke.pressed && !watched.key_is_down {
                // Only the modifier is left, and it is used for something else.
                is_over = true;
            }
            if is_over || (!watched.key_is_down && !shares(modifiers, down)) {
                watched.state = State::Up;
                meaning.events.push(HotkeyEvent::Released(watched.action));
            }
        }
    }

    /// Whether this stroke is the last one that a combination needed.
    fn complete(
        &mut self,
        stroke: &Stroke,
        down: Modifiers,
        is_down: &dyn Fn(u32) -> bool,
        meaning: &mut Meaning,
    ) -> bool {
        // It was down before, so it only repeats.
        if is_down(stroke.key) {
            return false;
        }
        let is_modifier = modifier(stroke.key).is_some();
        let found = self.watched.iter_mut().find_map(|watched| match watched.keys {
            Keys::Together { modifiers, key }
                if watched.state == State::Up
                    && modifiers == down
                    && (stroke.key == key || (is_modifier && is_down(key))) =>
            {
                Some((watched, modifiers, key))
            }
            _ => None,
        });
        let Some((watched, modifiers, key)) = found else {
            return false;
        };
        watched.begin(stroke, State::Down);
        watched.key_is_down = true;
        watched.is_secret = stroke.key == key;
        meaning.is_kept |= watched.is_secret;
        meaning.opens_menu = modifiers.alt || modifiers.meta;
        let into = watched.action;
        // A modifier that seemed to be held alone was the beginning of this.
        let mut from = None;
        for alone in &mut self.watched {
            match alone.keys {
                Keys::Alone(key) if key == stroke.key => alone.begin(stroke, State::Void),
                Keys::Alone(key) if modifier(key).is_some() && alone.state == State::Down => {
                    alone.state = State::Void;
                    from = Some(alone.action);
                }
                _ => {}
            }
        }
        meaning.events.push(match from {
            Some(from) => HotkeyEvent::Turned { from, into },
            None => HotkeyEvent::Pressed(into),
        });
        true
    }

    /// Modifiers that are held alone, and what puts an end to that.
    fn follow_alone(&mut self, stroke: &Stroke, meaning: &mut Meaning) {
        for watched in &mut self.watched {
            let Keys::Alone(key) = watched.keys else {
                continue;
            };
            let event = match (stroke.key == key, stroke.pressed, watched.state) {
                (true, true, State::Up) => {
                    watched.begin(stroke, State::Down);
                    HotkeyEvent::Pressed(watched.action)
                }
                (true, true, _) => {
                    watched.see(stroke);
                    watched.repeats += 1;
                    continue;
                }
                (true, false, state) => {
                    watched.state = State::Up;
                    if state != State::Down {
                        continue;
                    }
                    HotkeyEvent::Released(watched.action)
                }
                // Ctrl+C is not for Bolo. What was kept is part of a combination.
                (false, true, State::Down) if !meaning.is_kept => {
                    watched.state = State::Void;
                    HotkeyEvent::Interrupted(watched.action)
                }
                _ => continue,
            };
            meaning.events.push(event);
        }
    }

    /// To be asked now and then while something is held.
    pub fn find_lost(&mut self, now: Instant, is_down: &dyn Fn(u32) -> bool) -> Vec<HotkeyEvent> {
        self.watched
            .iter_mut()
            .filter(|watched| watched.is_lost(now, is_down))
            .filter_map(|watched| {
                let state = std::mem::replace(&mut watched.state, State::Up);
                (state == State::Down).then_some(HotkeyEvent::Released(watched.action))
            })
            .collect()
    }
}

const fn code(key: VIRTUAL_KEY) -> u32 {
    key.0 as u32
}

const MODIFIERS: [u32; 8] = [
    code(VK_LCONTROL),
    code(VK_RCONTROL),
    code(VK_LMENU),
    code(VK_RMENU),
    code(VK_LSHIFT),
    code(VK_RSHIFT),
    code(VK_LWIN),
    code(VK_RWIN),
];

/// What a key adds to a combination, if it is a modifier.
fn modifier(key: u32) -> Option<Modifiers> {
    let place = MODIFIERS.iter().position(|modifier| *modifier == key)?;
    let mut found = Modifiers::default();
    match place / 2 {
        0 => found.ctrl = true,
        1 => found.alt = true,
        2 => found.shift = true,
        _ => found.meta = true,
    }
    Some(found)
}

/// The modifiers that are down, after `stroke` if there is one.
fn now_down(stroke: Option<&Stroke>, is_down: &dyn Fn(u32) -> bool) -> Modifiers {
    let mut down = Modifiers::default();
    for key in MODIFIERS {
        let is_down = match stroke {
            Some(stroke) if stroke.key == key => stroke.pressed,
            _ => is_down(key),
        };
        if let Some(found) = modifier(key).filter(|_| is_down) {
            down.ctrl |= found.ctrl;
            down.alt |= found.alt;
            down.shift |= found.shift;
            down.meta |= found.meta;
        }
    }
    down
}

fn shares(one: Modifiers, other: Modifiers) -> bool {
    (one.ctrl && other.ctrl)
        || (one.alt && other.alt)
        || (one.shift && other.shift)
        || (one.meta && other.meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;
    use std::collections::HashSet;

    use Action::{Assistant, Dictate};
    use HotkeyEvent::{Interrupted, Pressed, Released, Turned};

    const LEFT_CTRL: u32 = code(VK_LCONTROL);
    const RIGHT_CTRL: u32 = code(VK_RCONTROL);
    const LEFT_SHIFT: u32 = code(VK_LSHIFT);
    const SPACE: u32 = 0x20;
    const C: u32 = 0x43;

    /// A keyboard. It knows what Windows knows: a key that was kept from it is not
    /// down.
    struct Keyboard {
        board: Board,
        down: RefCell<HashSet<u32>>,
        /// What the program in front got.
        typed: Vec<(u32, bool)>,
        now: Instant,
    }

    impl Keyboard {
        /// As the user who reported it has it: Right Ctrl dictates, and Ctrl+Space is
        /// the assistant.
        fn new() -> Self {
            let mut board = Board::default();
            board.add(Dictate, Keys::Alone(RIGHT_CTRL));
            board.add(Assistant, ctrl_space());
            Self {
                board,
                down: RefCell::default(),
                typed: Vec::new(),
                now: Instant::now(),
            }
        }

        fn stroke(&mut self, key: u32, pressed: bool) -> Vec<HotkeyEvent> {
            self.now += Duration::from_millis(15);
            let stroke = Stroke {
                key,
                pressed,
                is_injected: false,
                at: self.now,
            };
            let meaning = {
                let down = self.down.borrow();
                self.board.hear(&stroke, &|key| down.contains(&key))
            };
            if !meaning.is_kept {
                self.typed.push((key, pressed));
                if pressed {
                    self.down.borrow_mut().insert(key);
                } else {
                    self.down.borrow_mut().remove(&key);
                }
            }
            meaning.events
        }

        fn press(&mut self, key: u32) -> Vec<HotkeyEvent> {
            self.stroke(key, true)
        }

        fn let_go(&mut self, key: u32) -> Vec<HotkeyEvent> {
            self.stroke(key, false)
        }

        fn wait(&mut self, time: Duration) -> Vec<HotkeyEvent> {
            self.now += time;
            let down = self.down.borrow();
            self.board.find_lost(self.now, &|key| down.contains(&key))
        }

        fn spaces(&self) -> usize {
            self.typed
                .iter()
                .filter(|stroke| **stroke == (SPACE, true))
                .count()
        }
    }

    fn ctrl_space() -> Keys {
        Keys::Together {
            modifiers: Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            key: SPACE,
        }
    }

    #[test]
    fn the_order_of_a_combination_does_not_matter() {
        for ctrl in [LEFT_CTRL, RIGHT_CTRL] {
            for (first, second) in [(ctrl, SPACE), (SPACE, ctrl)] {
                for (sooner, later) in [(ctrl, SPACE), (SPACE, ctrl)] {
                    let what = format!("{first:#x} {second:#x}, up {sooner:#x} {later:#x}");
                    let mut keyboard = Keyboard::new();
                    let mut events = keyboard.press(first);
                    events.extend(keyboard.press(second));
                    let begins = match (first, second) {
                        (RIGHT_CTRL, _) => vec![
                            Pressed(Dictate),
                            Turned {
                                from: Dictate,
                                into: Assistant,
                            },
                        ],
                        _ => vec![Pressed(Assistant)],
                    };
                    assert_eq!(events, begins, "{what}");
                    for _ in 0..5 {
                        assert_eq!(keyboard.press(second), [], "it repeats: {what}");
                    }
                    assert_eq!(keyboard.let_go(sooner), [], "one finger slips: {what}");
                    if later == SPACE {
                        assert_eq!(keyboard.press(SPACE), [], "and Space repeats: {what}");
                    }
                    assert_eq!(keyboard.let_go(later), [Released(Assistant)], "{what}");
                    assert!(keyboard.board.is_at_rest(), "{what}");
                    // Nobody can take back a space that came before Ctrl.
                    assert_eq!(keyboard.spaces(), usize::from(first == SPACE), "{what}");
                    let is_balanced = keyboard.down.borrow().is_empty();
                    assert!(is_balanced, "a program thinks a key is still down: {what}");
                }
            }
        }
    }

    #[test]
    fn it_works_every_time() {
        let mut keyboard = Keyboard::new();
        for round in 0..40 {
            let (first, second) = if round % 2 == 0 {
                (SPACE, RIGHT_CTRL)
            } else {
                (RIGHT_CTRL, SPACE)
            };
            keyboard.press(first);
            keyboard.press(second);
            assert!(keyboard.board.is_held(Assistant), "round {round}");
            assert!(!keyboard.board.is_held(Dictate), "round {round}");
            keyboard.let_go(first);
            assert_eq!(keyboard.let_go(second), [Released(Assistant)], "round {round}");
        }
    }

    #[test]
    fn a_lone_modifier_ignores_repeats_and_combinations() {
        let mut keyboard = Keyboard::new();
        assert_eq!(keyboard.press(RIGHT_CTRL), [Pressed(Dictate)]);
        assert_eq!(keyboard.press(RIGHT_CTRL), [], "key repeat");
        assert_eq!(keyboard.let_go(RIGHT_CTRL), [Released(Dictate)]);

        assert_eq!(keyboard.press(RIGHT_CTRL), [Pressed(Dictate)]);
        assert_eq!(keyboard.press(C), [Interrupted(Dictate)], "Ctrl+C");
        assert_eq!(keyboard.press(C), []);
        assert_eq!(keyboard.let_go(RIGHT_CTRL), [], "already interrupted");
        assert_eq!(keyboard.press(C), [], "other keys alone are ignored");
    }

    #[test]
    fn typing_is_left_alone() {
        let mut keyboard = Keyboard::new();
        for key in [C, SPACE, C] {
            assert_eq!(keyboard.press(key), []);
            assert_eq!(keyboard.let_go(key), []);
        }
        // Ctrl+Shift+Space is another combination.
        keyboard.press(LEFT_CTRL);
        keyboard.press(LEFT_SHIFT);
        assert_eq!(keyboard.press(SPACE), []);
        assert_eq!(keyboard.spaces(), 2);
        keyboard.let_go(SPACE);
        keyboard.let_go(LEFT_SHIFT);
        assert_eq!(keyboard.press(SPACE), [Pressed(Assistant)], "now it is");
        assert_eq!(keyboard.spaces(), 2, "and nobody else gets it");
    }

    #[test]
    fn after_the_combination_its_modifier_can_be_used_again() {
        let mut keyboard = Keyboard::new();
        keyboard.press(LEFT_CTRL);
        keyboard.press(SPACE);
        assert_eq!(keyboard.let_go(SPACE), [], "Ctrl is still held");
        assert_eq!(keyboard.press(C), [Released(Assistant)], "Ctrl+C ends it");
        assert_eq!(keyboard.typed.last(), Some(&(C, true)), "and is not lost");
    }

    #[test]
    fn keys_that_were_let_go_out_of_sight_are_noticed() {
        let long = Duration::from_secs(2);
        let mut keyboard = Keyboard::new();
        keyboard.press(RIGHT_CTRL);
        assert_eq!(keyboard.wait(long), [], "Windows says it is still down");
        keyboard.down.borrow_mut().clear();
        assert_eq!(keyboard.wait(long), [Released(Dictate)]);
        assert_eq!(
            keyboard.press(RIGHT_CTRL),
            [Pressed(Dictate)],
            "the next one counts"
        );
        keyboard.let_go(RIGHT_CTRL);

        // The same after Ctrl+C, where nothing has to be told.
        keyboard.press(RIGHT_CTRL);
        keyboard.press(C);
        keyboard.down.borrow_mut().clear();
        assert_eq!(keyboard.wait(long), []);
        assert_eq!(keyboard.press(RIGHT_CTRL), [Pressed(Dictate)]);
        keyboard.let_go(RIGHT_CTRL);

        keyboard.press(LEFT_CTRL);
        keyboard.press(SPACE);
        keyboard.down.borrow_mut().clear();
        assert_eq!(keyboard.wait(Duration::from_millis(400)), [], "not at once");
        assert_eq!(keyboard.wait(long), [Released(Assistant)]);
    }

    #[test]
    fn a_mouse_button_that_stands_for_a_key_may_be_held_for_long() {
        let mut keyboard = Keyboard::new();
        let stroke = Stroke {
            key: RIGHT_CTRL,
            pressed: true,
            is_injected: true,
            at: keyboard.now,
        };
        assert_eq!(
            keyboard.board.hear(&stroke, &|_| false).events,
            [Pressed(Dictate)]
        );
        assert_eq!(
            keyboard.wait(Duration::from_secs(60)),
            [],
            "it does not repeat, and that means nothing"
        );
    }

    #[test]
    fn caps_lock_is_kept_while_it_is_the_key_to_hold() {
        let caps_lock = code(VK_CAPITAL);
        let mut keyboard = Keyboard::new();
        keyboard.press(caps_lock);
        assert_eq!(keyboard.typed.len(), 1, "it is a normal key");
        keyboard.let_go(caps_lock);
        keyboard.board.add(Assistant, Keys::Alone(caps_lock));
        assert_eq!(keyboard.press(caps_lock), [Pressed(Assistant)]);
        assert_eq!(keyboard.let_go(caps_lock), [Released(Assistant)]);
        assert_eq!(keyboard.typed.len(), 2, "nothing was switched");
        keyboard.press(LEFT_SHIFT);
        keyboard.press(caps_lock);
        assert_eq!(keyboard.typed.last(), Some(&(caps_lock, true)));
    }

    #[test]
    fn alt_and_windows_would_open_a_menu() {
        let mut board = Board::default();
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let keys = Keys::Together {
            modifiers: alt,
            key: SPACE,
        };
        board.add(Assistant, keys);
        assert!(board.has(keys) && !board.has(ctrl_space()));
        let stroke = Stroke {
            key: SPACE,
            pressed: true,
            is_injected: false,
            at: Instant::now(),
        };
        let meaning = board.hear(&stroke, &|key| key == code(VK_LMENU));
        assert!(meaning.opens_menu && meaning.is_kept);
        board.remove(Assistant);
        assert!(board.is_empty());
    }
}
