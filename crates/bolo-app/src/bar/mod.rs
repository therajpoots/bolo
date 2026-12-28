//! The bar, drawn by Bolo itself: it slides out of the edge of the screen while
//! somebody speaks and shows the voice, the mode, the boost of a quiet
//! microphone, the time and the words so far. As a page it would keep a browser
//! engine busy for every dictation.
//!
//! It has a thread of its own, which sleeps while there is nothing to see. Its
//! window exists only while the bar is on the screen.

mod look;

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use bolo_platform::pane::{self, Letters, Pane};

use crate::mini::Place;
use look::{Colour, Frame, Kind, Panel, Stroke};

/// Between two pictures.
const FRAME: Duration = Duration::from_millis(25);
/// How long it takes to come out of the edge, and to go back.
const ENTER: f32 = 0.2;
const LEAVE: f32 = 0.17;
/// So long one bar of the voice listens, as in ui/scripts/wave.js.
const BAR_TIME: Duration = Duration::from_micros(66_667);
/// From one bar of the voice to the next, in units.
const PITCH: f32 = 4.0;
/// One sweep over the voice while the words are being written, in seconds.
const SWEEP: f32 = 1.4;
/// More would not fit on a screen.
const MOST_BARS: usize = 300;
/// Less of a boost is not worth mentioning.
const NOTICEABLE_DB: f32 = 3.0;
/// Only the end of the words so far fits; the rest is not drawn at all.
const LAST_WORDS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Listening,
    Working,
    Done,
    Problem,
    /// Something to know, and nothing wrong.
    Note,
    /// The assistant waits for an answer.
    Question,
}

impl Look {
    fn dot(self) -> Colour {
        match self {
            Self::Listening | Self::Question => look::LIVE,
            Self::Working | Self::Note => look::INK_3,
            Self::Done => look::DONE,
            Self::Problem => look::ALERT,
        }
    }
}

enum Command {
    Appear { place: Place, mode: String },
    Change(Look),
    Level { level: f32, seconds: f32, boost: f32 },
    Hear(String),
    Say(Words, Place),
    Finish(Duration),
    Demonstrate { place: Place, mode: String },
    Vanish,
}

struct Words {
    text: String,
    look: Look,
    until: Instant,
}

pub struct Bar {
    commands: Sender<Command>,
}

impl Bar {
    /// `on_screen` is told when it appears and when it is gone.
    pub fn start(on_screen: impl Fn(bool) + Send + 'static) -> Self {
        let (commands, inbox) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("bolo-bar".into())
            .spawn(move || {
                while let Ok(command) = inbox.recv() {
                    let mut scene = Scene::default();
                    scene.take(command, Instant::now());
                    if scene.is_wanted() {
                        on_screen(true);
                        perform(&mut scene, &inbox);
                        on_screen(false);
                    }
                }
            });
        Self { commands }
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Somebody is about to speak. `mode` is what will be made of the words.
    pub fn appear(&self, place: Place, mode: &str) {
        self.send(Command::Appear {
            place,
            mode: mode.to_owned(),
        });
    }

    /// How loud it is from 0 to 1, how long the recording is, and how many
    /// decibels a quiet microphone gets.
    pub fn level(&self, level: f32, seconds: f32, boost: f32) {
        self.send(Command::Level {
            level,
            seconds,
            boost,
        });
    }

    /// The words so far.
    pub fn hear(&self, text: &str) {
        self.send(Command::Hear(last_words(text).replace(['\r', '\n'], " ")));
    }

    /// The dictation goes on like this. If the user has sent the bar away, it
    /// stays away.
    pub fn change(&self, look: Look) {
        self.send(Command::Change(look));
    }

    /// The dictation is over, and the bar leaves after `delay`.
    pub fn finish(&self, delay: Duration) {
        self.send(Command::Finish(delay));
    }

    /// A message for a while instead of everything else. A dictation is seen
    /// again afterwards.
    pub fn say(&self, text: &str, look: Look, time: Duration, place: Place) {
        let words = Words {
            text: text.chars().take(480).collect(),
            look,
            until: Instant::now() + time,
        };
        self.send(Command::Say(words, place));
    }

    /// What it looks like at work, for the settings. Nobody is listening.
    pub fn demonstrate(&self, place: Place, mode: &str) {
        self.send(Command::Demonstrate {
            place,
            mode: mode.to_owned(),
        });
    }

    /// Go away at once, whatever it shows.
    pub fn vanish(&self) {
        self.send(Command::Vanish);
    }
}

/// What it shows and for how long.
#[derive(Default)]
struct Scene {
    /// Until the dictation is over.
    dictation: Option<Look>,
    /// It is over, and gone at this moment.
    over: Option<Instant>,
    words: Option<Words>,
    demonstration: Option<Instant>,
    level: f32,
    seconds: f32,
    boost: f32,
    mode: String,
    heard: String,
    place: Place,
    voice: Voice,
}

impl Scene {
    fn take(&mut self, command: Command, now: Instant) {
        if !matches!(command, Command::Level { .. } | Command::Hear(_)) {
            self.demonstration = None;
        }
        match command {
            Command::Appear { place, mode } => {
                // Starting and recording are one and the same to the bar.
                let goes_on = self.dictation == Some(Look::Listening) && self.over.is_none();
                if goes_on {
                    self.place = place;
                    self.mode = mode;
                } else {
                    *self = Self {
                        dictation: Some(Look::Listening),
                        place,
                        mode,
                        voice: Voice::listening(now),
                        ..Self::default()
                    };
                }
            }
            Command::Demonstrate { place, mode } => {
                *self = Self {
                    dictation: Some(Look::Listening),
                    place,
                    mode,
                    voice: Voice::listening(now),
                    demonstration: Some(now),
                    ..Self::default()
                };
            }
            Command::Change(look) => {
                self.dictation = self.dictation.map(|_| look);
                if look == Look::Working {
                    self.voice.work(now);
                }
            }
            Command::Level {
                level,
                seconds,
                boost,
            } => {
                self.level = level;
                self.seconds = seconds;
                self.boost = boost;
                self.voice.push(level);
            }
            Command::Hear(text) => self.heard = text,
            Command::Say(words, place) => {
                self.words = Some(words);
                self.place = place;
            }
            Command::Finish(delay) => self.over = Some(now + delay),
            Command::Vanish => {
                self.dictation = None;
                self.words = None;
            }
        }
    }

    fn tick(&mut self, now: Instant) {
        /// The same as in ui/scripts/overlay.js.
        const SPEAKS: f32 = 2.5;
        const WORKS: f32 = 4.0;
        if let Some(begun) = self.demonstration {
            let seconds = now.duration_since(begun).as_secs_f32();
            match seconds {
                ..SPEAKS => {
                    self.level = loudness(seconds);
                    self.seconds = seconds;
                    self.voice.push(self.level);
                }
                ..WORKS => {
                    self.level = 0.0;
                    if self.dictation == Some(Look::Listening) {
                        self.dictation = Some(Look::Working);
                        self.voice.work(now);
                    }
                }
                _ => self.dictation = None,
            }
        }
        if self.over.is_some_and(|moment| now >= moment) {
            self.over = None;
            self.dictation = None;
        }
        if self.words.as_ref().is_some_and(|words| now >= words.until) {
            self.words = None;
        }
        self.voice.tick(now);
    }

    fn is_wanted(&self) -> bool {
        self.dictation.is_some() || self.words.is_some()
    }

    fn look(&self) -> Look {
        self.words
            .as_ref()
            .map(|words| words.look)
            .or(self.dictation)
            .unwrap_or(Look::Working)
    }
}

/// Loudness that rises and falls like speech; also in ui/scripts/voice.js.
fn loudness(seconds: f32) -> f32 {
    (0.55 + 0.35 * (seconds * 5.1).sin() + 0.25 * (seconds * 13.7).sin()).clamp(0.05, 1.0)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Motion {
    #[default]
    Rest,
    Listen,
    Work,
}

/// The voice as bars that move to the left, like `createWave` in ui/scripts/wave.js.
#[derive(Default)]
struct Voice {
    /// One value from 0 to 1 for each bar, the newest last.
    bars: VecDeque<f32>,
    current: f32,
    begun: Option<Instant>,
    since: Option<Instant>,
    motion: Motion,
}

impl Voice {
    fn listening(now: Instant) -> Self {
        Self {
            begun: Some(now),
            since: Some(now),
            motion: Motion::Listen,
            ..Self::default()
        }
    }

    fn push(&mut self, level: f32) {
        self.current = self.current.max(level);
    }

    fn work(&mut self, now: Instant) {
        if self.motion != Motion::Work {
            self.motion = Motion::Work;
            self.since = Some(now);
        }
    }

    fn tick(&mut self, now: Instant) {
        if self.motion != Motion::Listen {
            return;
        }
        let begun = self.begun.get_or_insert(now);
        // Nobody looked for a while.
        if now.duration_since(*begun) > Duration::from_secs(1) {
            *begun = now;
        }
        while now.duration_since(*begun) >= BAR_TIME {
            *begun += BAR_TIME;
            self.bars.push_back(self.current);
            self.current *= 0.35;
        }
        while self.bars.len() > MOST_BARS {
            self.bars.pop_front();
        }
    }

    /// The bars that fit into `room` units, from the right.
    fn strokes(&self, room: f32, now: Instant, is_calm: bool) -> Vec<Stroke> {
        let listens = self.motion == Motion::Listen;
        let part = |since: Option<Instant>, length: f32| {
            since.map_or(0.0, |since| {
                now.saturating_duration_since(since).as_secs_f32() / length
            })
        };
        // The newest bar slides in during its time.
        let shift = if listens {
            part(self.begun, BAR_TIME.as_secs_f32()).min(1.0) * PITCH
        } else {
            0.0
        };
        let sweep = part(self.since, SWEEP).fract();
        let count = (room / PITCH).ceil() as usize + 1;
        (0..count)
            .map(|index| {
                let level = self
                    .bars
                    .len()
                    .checked_sub(index + 1)
                    .map_or(0.0, |place| self.bars[place]);
                let x = room - (index + 1) as f32 * PITCH - shift + PITCH;
                let is_voice = level > 0.04;
                let colour = match self.motion {
                    Motion::Listen if is_voice => look::LIVE,
                    Motion::Work if is_voice => {
                        // What has been said is gone through from left to right.
                        let near = 1.0 - ((x / room - sweep * 1.3 + 0.15).abs() / 0.15).min(1.0);
                        if is_calm || near <= 0.0 {
                            look::INK_3
                        } else {
                            look::LIVE
                        }
                    }
                    _ => look::QUIET,
                };
                let height = if is_voice {
                    3.0 + (look::WAVE_HEIGHT - 3.0) * level.powf(0.85)
                } else {
                    look::STROKE
                };
                Stroke { x, height, colour }
            })
            .collect()
    }
}

/// Text that is drawn into letters again only when it changes.
#[derive(Default)]
struct Written {
    text: String,
    letters: Letters,
}

impl Written {
    fn set(&mut self, text: &str, size: f32, scale: f32, room: f32) {
        if text != self.text {
            text.clone_into(&mut self.text);
            self.letters = if text.is_empty() {
                Letters::default()
            } else {
                pane::letters(text, size * scale, (room * scale) as usize)
            };
        }
    }
}

/// What the strip is made of, so it is built again only when that changes.
#[derive(Debug, Clone, PartialEq)]
enum Content {
    Line,
    Words,
    Message(String, Look),
}

/// From the first picture until it is out of sight again.
fn perform(scene: &mut Scene, inbox: &Receiver<Command>) {
    let (Some(mut pane), Some(screen)) = (Pane::new(), pane::screen_in_use()) else {
        return;
    };
    let scale = screen.scale;
    let is_calm = pane::prefers_calm();
    let (mut mode, mut boost, mut time, mut heard) = (
        Written::default(),
        Written::default(),
        Written::default(),
        Written::default(),
    );
    let mut built: Option<(Content, bool, Panel)> = None;
    let mut drawn: Option<(i32, u8)> = None;
    let mut shown = 0.0f32;
    let mut last = Instant::now();
    loop {
        inbox
            .try_iter()
            .for_each(|command| scene.take(command, Instant::now()));
        let now = Instant::now();
        scene.tick(now);
        let step = now.duration_since(last).as_secs_f32().min(0.05);
        last = now;

        let is_wanted = scene.is_wanted();
        shown = if is_wanted {
            (shown + step / ENTER).min(1.0)
        } else {
            (shown - step / LEAVE).max(0.0)
        };
        if !is_wanted && shown == 0.0 {
            return;
        }

        // On its way out it keeps what it showed.
        if is_wanted || built.is_none() {
            let content = match &scene.words {
                Some(words) => Content::Message(words.text.clone(), words.look),
                None if !scene.heard.is_empty() => Content::Words,
                None => Content::Line,
            };
            let at_bottom = scene.place.at_bottom;
            let fits = built
                .as_ref()
                .is_some_and(|(before, bottom, _)| *before == content && *bottom == at_bottom);
            if !fits {
                let panel = match &content {
                    Content::Message(text, look) => {
                        let letters = pane::letters(
                            text,
                            look::WORDS_SIZE * scale,
                            (look::MESSAGE_ROOM * scale) as usize,
                        );
                        Panel::new(scale, at_bottom, Kind::Message, Some((&letters, look.dot())))
                    }
                    Content::Words => Panel::new(scale, at_bottom, Kind::Words, None),
                    Content::Line => Panel::new(scale, at_bottom, Kind::Line, None),
                };
                built = Some((content, at_bottom, panel));
                drawn = None;
            }
            let label: String = scene.mode.chars().take(16).collect();
            mode.set(&label, look::FACTS_SIZE, scale, look::WIDTH);
            let added = if scene.boost >= NOTICEABLE_DB {
                format!("+{} dB", scene.boost.round())
            } else {
                String::new()
            };
            boost.set(&added, look::FACTS_SIZE, scale, look::WIDTH);
            time.set(&clock(scene.seconds), look::FACTS_SIZE, scale, look::WIDTH);
            heard.set(&scene.heard, look::WORDS_SIZE, scale, 10_000.0);
        }
        let Some((content, at_bottom, panel)) = built.as_mut() else {
            return;
        };

        // It slides out of the edge, unless the user wants less movement.
        let eased = 1.0 - (1.0 - shown).powi(3);
        let hidden = if is_calm {
            0
        } else {
            ((1.0 - eased) * panel.strip_height as f32).round() as i32
        };
        let opacity = if is_calm { shown } else { (shown * 3.0).min(1.0) };
        let left = screen.left + (screen.width - panel.width as i32) / 2;
        let top = if *at_bottom {
            screen.top + screen.height - panel.height as i32 + hidden
        } else {
            screen.top - hidden
        };
        let moves = matches!(scene.voice.motion, Motion::Listen | Motion::Work);
        let still = matches!(content, Content::Message(..)) || !moves;
        let picture = (top, (opacity * 255.0) as u8);
        if !still || drawn != Some(picture) {
            drawn = Some(picture);
            let room = panel.wave_room(&mode.letters, &boost.letters, &time.letters);
            let strokes = scene.voice.strokes(room, now, is_calm);
            let listens = scene.look() == Look::Listening;
            let frame = Frame {
                dot: scene.look().dot(),
                dot_size: 1.0 + if listens { scene.level * 0.35 } else { 0.0 },
                strokes: &strokes,
                mode: &mode.letters,
                boost: &boost.letters,
                time: &time.letters,
                words: &heard.letters,
            };
            let width = panel.width;
            pane.show(panel.draw(&frame), width, (left, top), opacity);
        }
        pane.rest(FRAME);
    }
}

/// `0:07` or `1:02:07`.
fn clock(seconds: f32) -> String {
    let whole = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (whole / 3600, whole / 60 % 60, whole % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The end of the words so far, from the beginning of a word.
fn last_words(text: &str) -> &str {
    let text = text.trim();
    let count = text.chars().count();
    if count <= LAST_WORDS {
        return text;
    }
    let (start, _) = text.char_indices().nth(count - LAST_WORDS).unwrap_or_default();
    let rest = &text[start..];
    rest.split_once(' ').map_or(rest, |(_, words)| words)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: Place = Place {
        at_bottom: false,
        is_clear: false,
    };

    fn appear(scene: &mut Scene, now: Instant) {
        scene.take(
            Command::Appear {
                place: PLACE,
                mode: "Clean".into(),
            },
            now,
        );
    }

    #[test]
    fn starting_and_recording_are_one_dictation() {
        let now = Instant::now();
        let mut scene = Scene::default();
        appear(&mut scene, now);
        scene.take(
            Command::Level {
                level: 0.8,
                seconds: 1.4,
                boost: 12.0,
            },
            now,
        );
        scene.take(Command::Hear("salam".into()), now);
        appear(&mut scene, now);
        assert_eq!(scene.heard, "salam");
        assert_eq!(scene.seconds, 1.4);
        // After it is over, the next one starts afresh.
        scene.take(Command::Finish(Duration::ZERO), now);
        appear(&mut scene, now);
        assert!(scene.heard.is_empty() && scene.seconds == 0.0);
    }

    #[test]
    fn a_message_is_seen_for_a_while_and_then_the_dictation_again() {
        let now = Instant::now();
        let mut scene = Scene::default();
        appear(&mut scene, now);
        let words = Words {
            text: "Email".into(),
            look: Look::Note,
            until: now + Duration::from_secs(1),
        };
        scene.take(Command::Say(words, PLACE), now);
        assert_eq!(scene.look(), Look::Note);
        scene.tick(now + Duration::from_secs(2));
        assert_eq!(scene.look(), Look::Listening);
        scene.take(Command::Vanish, now);
        assert!(!scene.is_wanted());
    }

    #[test]
    fn a_demonstration_speaks_writes_and_leaves() {
        let now = Instant::now();
        let mut scene = Scene::default();
        scene.take(
            Command::Demonstrate {
                place: PLACE,
                mode: "Clean".into(),
            },
            now,
        );
        scene.tick(now + Duration::from_secs(1));
        assert!(scene.level > 0.0 && scene.seconds > 0.9);
        scene.tick(now + Duration::from_secs(3));
        assert_eq!(scene.look(), Look::Working);
        scene.tick(now + Duration::from_secs(5));
        assert!(!scene.is_wanted());
    }

    #[test]
    fn the_voice_moves_left_and_keeps_its_colours() {
        let begun = Instant::now();
        let mut voice = Voice::listening(begun);
        voice.push(0.9);
        voice.tick(begun + BAR_TIME);
        voice.tick(begun + BAR_TIME * 2);
        assert_eq!(voice.bars.len(), 2);
        let strokes = voice.strokes(100.0, begun + BAR_TIME * 2, false);
        assert_eq!(strokes.len(), 26);
        // The newest bar is on the right; the loud one before it.
        let loud = &strokes[1];
        assert_eq!(loud.colour, look::LIVE);
        assert!(loud.height > 15.0 && loud.x > 90.0);
        assert!(strokes[5..].iter().all(|stroke| stroke.colour == look::QUIET));
        voice.work(begun);
        let calm = voice.strokes(100.0, begun, true);
        assert_eq!(calm[1].colour, look::INK_3, "no sweep for those who want calm");
    }

    /// Pictures of the bar in every state, for whoever changes how it looks.
    #[cfg(windows)]
    #[test]
    #[ignore = "writes pictures into target/bar-pictures"]
    fn pictures() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/bar-pictures");
        std::fs::create_dir_all(&folder).unwrap();
        let save = |name: &str, panel: &Panel, pixels: &[u32]| {
            let bytes: Vec<u8> = pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).collect();
            let file = format!("{name}-{}x{}.bgra", panel.width, panel.height);
            std::fs::write(folder.join(file), bytes).unwrap();
        };
        let begun = Instant::now();
        let after = |seconds: f32| begun + Duration::from_secs_f32(seconds);
        for scale in [1.25f32, 2.0] {
            let letters =
                |text: &str, size: f32, room: f32| pane::letters(text, size * scale, (room * scale) as usize);
            let mut voice = Voice::listening(begun);
            for tick in 0..90 {
                let seconds = tick as f32 / 30.0;
                voice.push(if seconds < 0.6 { 0.02 } else { loudness(seconds) });
                voice.tick(after(seconds));
            }
            let (mode, boost, time) = (
                letters("Clean", look::FACTS_SIZE, look::WIDTH),
                letters("+17 dB", look::FACTS_SIZE, look::WIDTH),
                letters("0:03", look::FACTS_SIZE, look::WIDTH),
            );
            let words = letters(
                "yaar um deployment abhi fail ho gayi hai logs mein timeout aa raha hai",
                look::WORDS_SIZE,
                10_000.0,
            );
            let none = Letters::default();
            for (name, kind, look, moment, at_bottom) in [
                ("listening", Kind::Line, Look::Listening, 3.0, false),
                ("words", Kind::Words, Look::Listening, 3.0, false),
                ("working", Kind::Words, Look::Working, 3.4, false),
                ("bottom", Kind::Words, Look::Listening, 3.0, true),
            ] {
                if look == Look::Working {
                    voice.work(after(3.0));
                }
                let mut panel = Panel::new(scale, at_bottom, kind, None);
                let strokes = voice.strokes(panel.wave_room(&mode, &boost, &time), after(moment), false);
                let frame = Frame {
                    dot: look.dot(),
                    dot_size: 1.2,
                    strokes: &strokes,
                    mode: &mode,
                    boost: &boost,
                    time: &time,
                    words: if kind == Kind::Words { &words } else { &none },
                };
                let pixels = panel.draw(&frame).to_vec();
                save(&format!("{name}-{scale}"), &panel, &pixels);
            }
            for (name, text, look) in [
                (
                    "question",
                    "Open Notepad, then write \u{201c}Agenda for tomorrow's meeting 1. Updates from each \
                     person 2. Open problems 3. Next steps and owners\u{201d}. Tap the key again to do it, or Esc.",
                    Look::Question,
                ),
                ("problem", "Notepad did not come to the front.", Look::Problem),
            ] {
                let message = letters(text, look::WORDS_SIZE, look::MESSAGE_ROOM);
                let mut panel = Panel::new(scale, false, Kind::Message, Some((&message, look.dot())));
                let frame = Frame {
                    dot: look.dot(),
                    dot_size: 1.0,
                    strokes: &[],
                    mode: &none,
                    boost: &none,
                    time: &none,
                    words: &none,
                };
                let pixels = panel.draw(&frame).to_vec();
                save(&format!("{name}-{scale}"), &panel, &pixels);
            }
        }
    }

    #[test]
    fn times_and_words_are_cut_for_the_bar() {
        assert_eq!(clock(7.9), "0:07");
        assert_eq!(clock(3_727.0), "1:02:07");
        let long = "kal subah das baje meeting hai ".repeat(20);
        let end = last_words(&long);
        assert!(end.chars().count() <= LAST_WORDS && long.trim().ends_with(end));
        assert!(!end.starts_with(' '));
        assert_eq!(last_words(" salam "), "salam");
    }
}
