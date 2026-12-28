//! One dictation, from the key press to the text in the focused app.
//!
//! All state lives on one thread that reacts to messages, so there are no locks
//! to get wrong. Slow work happens elsewhere: recognition in the worker
//! process, rewriting and inserting on the finisher thread.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bolo_audio::capture::{Capture, Source};
use bolo_audio::{recorder, samples_to_ms, AudioError};
use bolo_core::assistant::{self, Plan};
use bolo_core::catalog::{self, Component};
use bolo_core::commands;
use bolo_core::config::{Config, HotkeyBehavior, InsertMethod};
use bolo_core::hardware::Hardware;
use bolo_core::history::{now_ms, Entry, EntryKind, History};
use bolo_core::llm::LlmError;
use bolo_core::modes::{ContextSource, Mode, ModeKind};
use bolo_core::net::Interrupt;
use bolo_core::{prompt, rewrite, Paths};
use bolo_engine::protocol::Event;
use bolo_engine::segmenter::LoudnessDetector;
use bolo_engine::Device;
use bolo_platform::{Action, AppInfo, Desktop, HotkeyEvent, InsertOptions, PlatformError};
use serde::Serialize;

use crate::assistant::{decide, Hand};
use crate::boost::MicrophoneBoost;
use crate::cue::{self, Cue};
use crate::language::LanguageService;
use crate::launcher::Launcher;
use crate::speech::{is_device_failure, run_options, SpeechService, SpeechStatus};

/// A key must be down this long to count as held. Taps and key combinations
/// are shorter, and never open the microphone.
const HOLD: Duration = Duration::from_millis(160);
/// With "hold or tap", a shorter press is a tap: recording goes on hands-free.
const TAP: Duration = Duration::from_millis(350);
/// A shorter press says yes to the assistant. Two keys take their time.
const ANSWER: Duration = Duration::from_millis(600);
/// A shorter hold is an accident.
const TOO_SHORT_MS: i64 = 220;
/// The same for a command. In half a second nobody says what is to be done, but a
/// speech model still hears something, such as "½".
const NO_COMMAND_MS: i64 = 500;
/// So long, or until somebody speaks, a dictation can still turn into a command: the
/// second key of the combination may come late.
const TURNING: Duration = Duration::from_millis(1_500);
/// The microphone stays open this long, so the next dictation starts at once.
const KEEP_MICROPHONE: Duration = Duration::from_secs(20);
const LEVEL_INTERVAL: Duration = Duration::from_millis(33);
/// Until the voice of a quiet microphone is known, its sound is not passed on, but
/// not longer than for so many samples.
const HOLD_BACK: usize = 2 * bolo_audio::SAMPLE_RATE as usize;
/// How often Bolo looks whether other programs have filled the graphics card.
const CHECK_PLACE: Duration = Duration::from_secs(5);
/// How often a full graphics card is looked at again.
const LOOK_FOR_ROOM: Duration = Duration::from_secs(30);
/// So long the assistant waits for the user to agree with what it will write.
const CONFIRM: Duration = Duration::from_secs(25);
/// Planning a command and writing a draft takes longer than fixing a sentence.
const PLAN_TIME: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Idle,
    /// The microphone is being opened.
    Starting,
    Recording,
    Transcribing,
    Rewriting,
    /// The assistant shows what it will write and waits for the key or Escape.
    Confirming,
    Done,
    /// Nothing was inserted, on purpose or because nothing was said.
    Dismissed,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Update {
    Stage {
        stage: Stage,
        mode: String,
        /// Shown under the stage; empty when there is nothing to add.
        message: String,
        hands_free: bool,
    },
    Level {
        level: f32,
        seconds: f32,
        /// Decibels that are added to a quiet microphone.
        boost: f32,
    },
    Preview {
        text: String,
    },
    Finished {
        entry: Box<Entry>,
    },
    Speech {
        status: SpeechStatus,
    },
}

enum Input {
    Hotkey(HotkeyEvent),
    Toggle,
    Cancel,
    PasteLast,
    SettingsChanged(Hardware),
    Audio(Vec<f32>),
    AudioProblem(AudioError),
    Speech(Event),
    Finished {
        text: String,
    },
    /// How full the graphics cards are now.
    Devices(Vec<Device>),
    Quit,
}

pub struct Services {
    pub config: Arc<RwLock<Config>>,
    pub paths: Paths,
    pub launcher: Launcher,
    pub desktop: Arc<dyn Desktop>,
    pub language: LanguageService,
    pub history: Arc<Mutex<History>>,
}

type Observer = Arc<dyn Fn(Update) + Send + Sync>;

/// What becomes of the words.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Purpose {
    #[default]
    Dictation,
    /// They are a command for the assistant.
    Command,
}

impl Purpose {
    fn of(action: Action) -> Self {
        match action {
            Action::Assistant => Self::Command,
            _ => Self::Dictation,
        }
    }
}

/// What the finisher has to know about recordings that come after the one it works
/// on.
#[derive(Default)]
struct Ahead {
    /// How many are not transcribed yet.
    under_way: AtomicUsize,
    /// How many have been transcribed since Bolo was started.
    transcribed: AtomicU64,
}

/// Whether the user agrees with a plan of the assistant.
#[derive(Default)]
struct Consent {
    state: Mutex<ConsentState>,
    changed: Condvar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Yes,
    No,
    /// The question is over for another reason.
    Over,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ConsentState {
    #[default]
    NotAsked,
    Asked,
    /// Somebody speaks. It may be the answer, or else the question comes again.
    Interrupted,
    Answered(bool),
}

impl Consent {
    fn state(&self) -> MutexGuard<'_, ConsentState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_asked(&self) -> bool {
        *self.state() == ConsentState::Asked
    }

    /// Whether a yes or no would be the answer to something.
    fn is_open(&self) -> bool {
        matches!(*self.state(), ConsentState::Asked | ConsentState::Interrupted)
    }

    /// The answer, if somebody waits for one.
    fn give(&self, yes: bool) {
        let mut state = self.state();
        if matches!(*state, ConsentState::Asked | ConsentState::Interrupted) {
            *state = ConsentState::Answered(yes);
            self.changed.notify_all();
        }
    }

    /// Whether it has been answered while somebody spoke.
    fn is_answered(&self) -> bool {
        matches!(*self.state(), ConsentState::Answered(_))
    }

    /// The question is over, however it ended.
    fn forget(&self) {
        *self.state() = ConsentState::NotAsked;
    }

    /// Wait for the answer. No answer until `end` is a no.
    fn ask(&self, end: Instant, is_over: impl Fn() -> bool) -> Answer {
        let mut state = self.state();
        if !matches!(*state, ConsentState::Answered(_)) {
            *state = ConsentState::Asked;
        }
        loop {
            if let ConsentState::Answered(yes) = *state {
                *state = ConsentState::NotAsked;
                return if yes { Answer::Yes } else { Answer::No };
            }
            if is_over() {
                *state = ConsentState::Interrupted;
                return Answer::Over;
            }
            if Instant::now() >= end {
                *state = ConsentState::NotAsked;
                return Answer::No;
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(80))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }
}

/// The mode the assistant has for the overlay and the history. It is not one of
/// the user's modes.
fn assistant_mode() -> Mode {
    Mode {
        id: "assistant".into(),
        name: "Assistant".into(),
        kind: ModeKind::Rewrite,
        ..Mode::default()
    }
}

/// Handle to the dictation thread.
pub struct Dictation {
    inputs: Sender<Input>,
    speech: SpeechService,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Dictation {
    pub fn start(services: Services, observer: impl Fn(Update) + Send + Sync + 'static) -> Self {
        let (inputs, inbox) = mpsc::channel();
        let observer: Observer = Arc::new(observer);
        let events = Mutex::new(inputs.clone());
        let speech = SpeechService::new(services.launcher.clone(), services.paths.clone(), move |event| {
            let events = events.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = events.send(Input::Speech(event));
        });
        let recording = Arc::new(AtomicBool::new(false));
        let abandoned = Arc::new(AtomicU64::new(0));
        let ahead = Arc::new(Ahead::default());
        let consent = Arc::new(Consent::default());
        let finisher = start_finisher(
            &services,
            Arc::clone(&observer),
            Arc::clone(&recording),
            Arc::clone(&abandoned),
            Arc::clone(&ahead),
            Arc::clone(&consent),
            inputs.clone(),
        );
        let machine = Machine {
            boost: MicrophoneBoost::new(Arc::clone(&services.desktop), &services.paths),
            services,
            observer,
            speech: speech.clone(),
            finisher,
            inputs: inputs.clone(),
            recording,
            abandoned,
            ahead,
            consent,
            purpose: Purpose::default(),
            stand_in: None,
            keys: KeyLogic::default(),
            armed: None,
            early: Vec::new(),
            takes: VecDeque::new(),
            next_id: 1,
            microphone: None,
            microphone_idle_since: Instant::now(),
            last_level: Instant::now(),
            last_text: String::new(),
            gpus: Vec::new(),
            checked_place: Instant::now(),
            looked_for_room: Instant::now(),
        };
        let thread = std::thread::Builder::new()
            .name("bolo-dictation".into())
            .spawn(move || machine.run(&inbox))
            .ok();
        Self {
            inputs,
            speech,
            thread: Mutex::new(thread),
        }
    }

    fn send(&self, input: Input) {
        let _ = self.inputs.send(input);
    }

    pub fn hotkey(&self, event: HotkeyEvent) {
        self.send(Input::Hotkey(event));
    }

    /// A function to hand to the shortcut thread.
    pub fn hotkey_sender(&self) -> impl Fn(HotkeyEvent) + Send + 'static {
        let inputs = self.inputs.clone();
        move |event| {
            let _ = inputs.send(Input::Hotkey(event));
        }
    }

    /// Start or stop from a button.
    pub fn toggle(&self) {
        self.send(Input::Toggle);
    }

    pub fn cancel(&self) {
        self.send(Input::Cancel);
    }

    pub fn paste_last(&self) {
        self.send(Input::PasteLast);
    }

    /// Apply the current configuration. Also loads the models the first time.
    pub fn settings_changed(&self, hardware: Hardware) {
        self.send(Input::SettingsChanged(hardware));
    }

    pub fn speech(&self) -> &SpeechService {
        &self.speech
    }

    pub fn shutdown(&self) {
        self.send(Input::Quit);
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
        self.speech.unload();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    /// The key is down, but not yet long enough to count as held.
    Armed,
    Recording,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Nothing,
    /// Wait and see whether the key stays down.
    Arm,
    Disarm,
    /// A tap that says yes to the plan of the assistant.
    Agree,
    Start,
    Stop,
    Discard,
    HandsFree,
}

/// What a key press means, depending on the chosen behaviour.
#[derive(Default)]
struct KeyLogic {
    pressed_at: Option<Instant>,
    hands_free: bool,
    /// The assistant waited for an answer when the key went down. A tap says yes;
    /// who holds the key wants something else instead.
    is_answer: bool,
    /// The same, but this is the key for dictating. It may be the first one of the
    /// combination that gives the answer.
    may_be_answer: bool,
}

impl KeyLogic {
    /// The key must be down this long to count as held.
    fn patience(&self) -> Duration {
        if self.is_answer {
            ANSWER
        } else if self.may_be_answer {
            TAP
        } else {
            HOLD
        }
    }

    fn decide(
        &mut self,
        event: HotkeyEvent,
        behavior: HotkeyBehavior,
        phase: Phase,
        now: Instant,
    ) -> Decision {
        let held = self
            .pressed_at
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        match event {
            HotkeyEvent::Pressed(_) if phase == Phase::Recording => Decision::Stop,
            HotkeyEvent::Pressed(_) => {
                self.pressed_at = Some(now);
                self.hands_free = behavior == HotkeyBehavior::Toggle;
                if behavior == HotkeyBehavior::Hold || self.is_answer {
                    Decision::Arm
                } else {
                    Decision::Start
                }
            }
            HotkeyEvent::Released(_) if phase == Phase::Armed && self.is_answer => Decision::Agree,
            _ if phase == Phase::Armed => Decision::Disarm,
            _ if phase == Phase::Idle || self.hands_free => Decision::Nothing,
            HotkeyEvent::Released(_) if behavior == HotkeyBehavior::Smart && held < TAP => {
                self.hands_free = true;
                Decision::HandsFree
            }
            HotkeyEvent::Released(_) => Decision::Stop,
            // Ctrl+C with a lone Ctrl as the shortcut: not meant for Bolo.
            HotkeyEvent::Interrupted(_) if held < Duration::from_secs(1) => Decision::Discard,
            HotkeyEvent::Interrupted(_) => Decision::Stop,
            // Dealt with before it comes to this.
            HotkeyEvent::Turned { .. } => Decision::Nothing,
        }
    }
}

/// One recording on its way to becoming text.
struct Take {
    id: u64,
    purpose: Purpose,
    mode: Mode,
    app: Option<AppInfo>,
    audio: Vec<f32>,
    /// The loudest sample, before the boost.
    loudest: f32,
    /// The audio waits until it is known how much boost the voice needs.
    is_held: bool,
    /// Samples already passed to the worker.
    sent: usize,
    begun: bool,
    stopped: bool,
    finish_sent: bool,
    retried: bool,
    started: Instant,
    loudness: LoudnessDetector,
    last_voice: Instant,
    context: Option<Receiver<Option<String>>>,
}

struct FinishJob {
    id: u64,
    purpose: Purpose,
    mode: Mode,
    app: Option<AppInfo>,
    heard: String,
    audio: Vec<f32>,
    speech_ms: i64,
    model: String,
    context: Option<Receiver<Option<String>>>,
}

struct Machine {
    services: Services,
    observer: Observer,
    speech: SpeechService,
    finisher: Sender<FinishJob>,
    inputs: Sender<Input>,
    /// Shared with the finisher, so it does not cover up a new recording.
    recording: Arc<AtomicBool>,
    /// Shared with the finisher: what is older than this number is not wanted
    /// any more.
    abandoned: Arc<AtomicU64>,
    /// Shared with the finisher: what comes after the recording it works on.
    ahead: Arc<Ahead>,
    /// Shared with the finisher, which may wait for the user's answer.
    consent: Arc<Consent>,
    /// What the recording that runs, or the next one, is for.
    purpose: Purpose,
    /// Letting go of the key for this ends the recording as well.
    stand_in: Option<Purpose>,
    keys: KeyLogic,
    /// Since when the key is down without being held long enough yet.
    armed: Option<Instant>,
    /// Sound from before the key counted as held.
    early: Vec<f32>,
    /// The front one is with the speech worker; only the last can be recording.
    takes: VecDeque<Take>,
    next_id: u64,
    microphone: Option<Capture>,
    boost: MicrophoneBoost,
    microphone_idle_since: Instant,
    last_level: Instant,
    last_text: String,
    gpus: Vec<Device>,
    checked_place: Instant,
    looked_for_room: Instant,
}

impl Machine {
    fn run(mut self, inbox: &Receiver<Input>) {
        loop {
            let patience = match self.phase() {
                Phase::Armed => 10,
                Phase::Recording => 50,
                Phase::Idle => 500,
            };
            match inbox.recv_timeout(Duration::from_millis(patience)) {
                Ok(Input::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(input) => self.handle(input),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.tick();
            self.ahead.under_way.store(self.takes.len(), Ordering::SeqCst);
        }
    }

    fn config(&self) -> Config {
        self.services
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn is_recording(&self) -> bool {
        self.takes.back().is_some_and(|take| !take.stopped)
    }

    fn phase(&self) -> Phase {
        if self.is_recording() {
            Phase::Recording
        } else if self.armed.is_some() {
            Phase::Armed
        } else {
            Phase::Idle
        }
    }

    fn stage(&self, stage: Stage, mode: &str, message: impl Into<String>) {
        (self.observer)(Update::Stage {
            stage,
            mode: mode.to_owned(),
            message: message.into(),
            hands_free: self.keys.hands_free,
        });
    }

    fn handle(&mut self, input: Input) {
        match input {
            Input::Hotkey(event) => self.on_key(event),
            Input::Toggle if self.is_recording() => self.stop(),
            Input::Toggle => {
                self.purpose = Purpose::Dictation;
                self.keys.hands_free = true;
                self.start();
            }
            Input::Cancel => self.cancel(""),
            Input::PasteLast => self.paste_last(),
            Input::SettingsChanged(hardware) => self.apply_settings(&hardware),
            Input::Audio(samples) => self.on_audio(samples),
            Input::AudioProblem(problem) => {
                self.microphone = None;
                if self.is_recording() {
                    // Keep what was said up to now.
                    self.stop();
                    self.stage(Stage::Transcribing, "", problem.to_string());
                }
            }
            Input::Speech(event) => self.on_speech(event),
            Input::Finished { text } => self.last_text = text,
            Input::Devices(devices) => self.move_to_gpu(&devices),
            Input::Quit => {}
        }
    }

    fn on_key(&mut self, event: HotkeyEvent) {
        let action = match event {
            HotkeyEvent::Pressed(action)
            | HotkeyEvent::Released(action)
            | HotkeyEvent::Interrupted(action) => action,
            HotkeyEvent::Turned { into, .. } => {
                self.turn_into(into);
                return;
            }
        };
        match action {
            Action::Dictate | Action::Assistant => {
                let mut purpose = Purpose::of(action);
                if self.stand_in == Some(purpose) {
                    purpose = self.purpose;
                    self.stand_in = None;
                }
                let is_busy = self.is_recording() || self.armed.is_some();
                if is_busy && self.purpose != purpose {
                    // Each key ends only what it began.
                    return;
                }
                if matches!(event, HotkeyEvent::Pressed(_)) {
                    self.purpose = purpose;
                    self.expect_answer();
                }
                let behavior = self.config().hotkeys.behavior;
                match self.keys.decide(event, behavior, self.phase(), Instant::now()) {
                    Decision::Nothing => {}
                    Decision::Arm => self.arm(),
                    Decision::Disarm => self.disarm(),
                    Decision::Agree => {
                        self.disarm();
                        self.consent.give(true);
                    }
                    Decision::Start => self.start(),
                    Decision::Stop => self.stop(),
                    Decision::Discard => self.cancel(""),
                    Decision::HandsFree => {
                        let mode = self.takes.back().map(|take| take.mode.name.clone());
                        self.stage(Stage::Recording, &mode.unwrap_or_default(), "");
                    }
                }
            }
            Action::Cancel if matches!(event, HotkeyEvent::Pressed(_)) => {
                let is_no = self.consent.is_open();
                self.consent.give(false);
                self.cancel("");
                if is_no {
                    // The question does not come back either.
                    self.abandoned.store(self.next_id, Ordering::SeqCst);
                }
            }
            Action::PasteLast if matches!(event, HotkeyEvent::Pressed(_)) => self.paste_last(),
            // Changing the mode is up to the app, which owns the settings.
            _ => {}
        }
    }

    /// Whether the key that was just pressed can be an answer to the assistant.
    fn expect_answer(&mut self) {
        let is_asked = self.consent.is_asked();
        self.keys.is_answer = is_asked && self.purpose == Purpose::Command;
        self.keys.may_be_answer = is_asked && self.purpose == Purpose::Dictation;
    }

    /// The key that is down is the beginning of a combination: Right Ctrl, and then
    /// Space. What was said so far belongs to it.
    fn turn_into(&mut self, action: Action) {
        let purpose = Purpose::of(action);
        if !self.is_recording() && self.armed.is_none() {
            // Escape was pressed in between.
            self.on_key(HotkeyEvent::Pressed(action));
            return;
        }
        if self.purpose == purpose {
            return;
        }
        let is_settled = self.takes.back().is_some_and(|take| {
            !take.stopped && take.last_voice > take.started && take.started.elapsed() > TURNING
        });
        if is_settled {
            // In the middle of a dictation, the second key was hit by mistake.
            self.stand_in = Some(purpose);
            return;
        }
        self.purpose = purpose;
        self.expect_answer();
        if self.armed.is_some() {
            self.make_ready(purpose);
        }
        let config = self.config();
        let Some(take) = self.takes.back_mut().filter(|take| !take.stopped) else {
            return;
        };
        let app = take.app.as_ref().map(|app| app.executable.as_str());
        take.purpose = purpose;
        take.mode = match purpose {
            Purpose::Command => assistant_mode(),
            Purpose::Dictation => config.mode_for_app(app).clone(),
        };
        let mode = take.mode.clone();
        self.stage(Stage::Recording, &mode.name, "");
        self.make_ready(purpose);
        self.prepare_for(purpose, &mode);
    }

    /// What takes a moment and will be needed.
    fn make_ready(&self, purpose: Purpose) {
        if purpose == Purpose::Command {
            let desktop = Arc::clone(&self.services.desktop);
            // The list is kept, so that it is there when the command has been said.
            std::thread::spawn(move || desktop.installed_apps());
        }
    }

    fn apply_settings(&mut self, hardware: &Hardware) {
        let config = self.config();
        self.gpus.clone_from(&hardware.gpus);
        self.speech.configure(&config.speech, hardware);
        self.services
            .language
            .configure(&config.llm, &config.network, config.speech.go_first);
        // Another microphone may have been chosen.
        if !self.is_recording() {
            self.microphone = None;
        }
        let _ = self.speech.prepare();
        self.prepare_language(config.mode_for_app(None));
        self.report_speech();
    }

    /// Have the language model ready for what the words are for.
    fn prepare_for(&self, purpose: Purpose, mode: &Mode) {
        match purpose {
            Purpose::Dictation => self.prepare_language(mode),
            Purpose::Command if self.speech.is_loading() => {}
            Purpose::Command => self.services.language.prepare(assistant::preamble()),
        }
    }

    /// Have the language model ready for `mode`, if it needs one. The speech
    /// model loads first: it gains the most from the graphics card, and only then
    /// can the other one see whether there is room for both.
    fn prepare_language(&self, mode: &Mode) {
        if mode.kind == ModeKind::Raw || self.speech.is_loading() {
            return;
        }
        let config = self.config();
        self.services
            .language
            .prepare(prompt::preamble(mode, &config.vocabulary, config.llm.strict));
    }

    /// A model that found the graphics card full runs on the processor, which
    /// takes several times longer. Other programs come and go, so look again.
    fn look_for_room(&mut self) {
        let waits = self.speech.waits_for_gpu() || self.services.language.waits_for_gpu();
        if !waits || self.looked_for_room.elapsed() < LOOK_FOR_ROOM {
            return;
        }
        self.looked_for_room = Instant::now();
        if let Some(gpus) = self.gpus_now() {
            self.move_to_gpu(&gpus);
            return;
        }
        // Only the engine can tell on this system.
        let Some(engine) = catalog::engine(Component::Speech) else {
            return;
        };
        let folder = engine.folder(&self.services.paths);
        let (launcher, inputs) = (self.services.launcher.clone(), self.inputs.clone());
        std::thread::spawn(move || {
            let _ = inputs.send(Input::Devices(launcher.devices(&folder)));
        });
    }

    /// The graphics cards with their free memory, if the system tells it.
    fn gpus_now(&self) -> Option<Vec<Device>> {
        self.gpus
            .iter()
            .map(|gpu| {
                let in_use = self.services.desktop.graphics_memory_in_use(&gpu.description)?;
                Some(Device {
                    memory_free: gpu.memory_total.saturating_sub(in_use),
                    ..gpu.clone()
                })
            })
            .collect()
    }

    fn move_to_gpu(&mut self, devices: &[Device]) {
        if !self.takes.is_empty() {
            return;
        }
        // Speech gains the most. The language model gets its turn next time.
        if self.speech.move_to_gpu(devices) {
            self.report_speech();
        } else if self.services.language.leave_for_gpu(devices) {
            self.prepare_language(self.config().mode_for_app(None));
        }
    }

    fn report_speech(&self) {
        (self.observer)(Update::Speech {
            status: self.speech.status(),
        });
    }

    /// The key went down. Whether it is held or only tapped shows in a moment.
    fn arm(&mut self) {
        self.armed = Some(Instant::now());
        self.early.clear();
        self.make_ready(self.purpose);
        if self.purpose == Purpose::Command && !self.keys.is_answer {
            // Nobody presses this by accident, so do not lose the first word. A
            // problem is told when the recording begins.
            let _ = self.open_microphone(self.config().audio.microphone);
        } else if let Some(microphone) = &self.microphone {
            // Still open from the last dictation: listen from the very first sound.
            // Opening it for every tap instead would disturb Bluetooth headsets.
            let _ = microphone.play();
        }
    }

    fn disarm(&mut self) {
        self.armed = None;
        self.early.clear();
        if let Some(microphone) = &self.microphone {
            microphone.pause();
        }
        self.microphone_idle_since = Instant::now();
    }

    fn start(&mut self) {
        self.armed = None;
        let config = self.config();
        let app = self.services.desktop.foreground_app();
        let purpose = self.purpose;
        let mode = match purpose {
            Purpose::Command => assistant_mode(),
            Purpose::Dictation => config
                .mode_for_app(app.as_ref().map(|app| app.executable.as_str()))
                .clone(),
        };
        self.stage(Stage::Starting, &mode.name, "");
        if let Err(problem) = self.speech.prepare() {
            self.fail(&mode.name, problem);
            return;
        }
        self.prepare_for(purpose, &mode);
        if let Err(problem) = self.open_microphone(config.audio.microphone.clone()) {
            self.fail(&mode.name, problem.to_string());
            return;
        }
        self.boost.begin(&config.audio);
        if config.audio.sounds {
            cue::play(Cue::Start);
        }
        let now = Instant::now();
        let id = self.next_id;
        self.next_id += 1;
        let mut audio = Vec::with_capacity(16_000 * 20);
        audio.append(&mut self.early);
        let is_held = !self.boost.knows_voice();
        if is_held {
            self.boost.listen(&audio);
        } else {
            self.boost.make_up_early(&mut audio);
        }
        self.takes.push_back(Take {
            id,
            purpose,
            app,
            loudest: loudest(&audio),
            audio,
            is_held,
            sent: 0,
            begun: false,
            stopped: false,
            finish_sent: false,
            retried: false,
            started: now,
            loudness: LoudnessDetector::default(),
            last_voice: now,
            context: None,
            mode,
        });
        self.recording.store(true, Ordering::SeqCst);
        let mode = self
            .takes
            .back()
            .map(|take| take.mode.name.clone())
            .unwrap_or_default();
        self.stage(Stage::Recording, &mode, "");
        self.pump();
    }

    fn open_microphone(&mut self, id: Option<String>) -> Result<(), AudioError> {
        if let Some(microphone) = &self.microphone {
            if microphone.play().is_ok() {
                return Ok(());
            }
            // The device went away while it was idle.
            self.microphone = None;
        }
        let blocks = self.inputs.clone();
        let problems = self.inputs.clone();
        let microphone = Capture::open(
            Source::Microphone(id),
            move |block| {
                let _ = blocks.send(Input::Audio(block.samples.to_vec()));
            },
            move |problem| {
                let _ = problems.send(Input::AudioProblem(problem));
            },
        )?;
        microphone.play()?;
        self.microphone = Some(microphone);
        Ok(())
    }

    /// It stays open for a while, but does not listen any more.
    fn close_microphone(&mut self) {
        if let Some(microphone) = &self.microphone {
            microphone.pause();
        }
        self.boost.end();
        self.microphone_idle_since = Instant::now();
    }

    fn fail(&mut self, mode: &str, message: String) {
        if self.config().audio.sounds {
            cue::play(Cue::Problem);
        }
        self.keys.hands_free = false;
        self.stage(Stage::Failed, mode, message);
        self.report_speech();
    }

    fn on_audio(&mut self, mut samples: Vec<f32>) {
        if self.armed.is_some() {
            self.early.append(&mut samples);
            return;
        }
        let now = Instant::now();
        let Some(take) = self.takes.back_mut().filter(|take| !take.stopped) else {
            return;
        };
        take.loudest = take.loudest.max(loudest(&samples));
        if take.is_held {
            self.boost.listen(&samples);
            take.audio.extend_from_slice(&samples);
            if self.boost.knows_voice() || take.audio.len() > HOLD_BACK {
                take.is_held = false;
                self.boost.make_up(&mut take.audio);
            }
        } else {
            self.boost.process(&mut samples);
            take.audio.extend_from_slice(&samples);
        }
        if take
            .loudness
            .feed(&samples)
            .iter()
            .any(|probability| *probability > 0.5)
        {
            take.last_voice = now;
        }
        let seconds = take.audio.len() as f32 / bolo_audio::SAMPLE_RATE as f32;
        if now.duration_since(self.last_level) >= LEVEL_INTERVAL {
            self.last_level = now;
            // Speech is quiet on a linear scale; show it the way it is heard.
            let level = (bolo_audio::rms(&samples) * 9.0).min(1.0).powf(0.6);
            (self.observer)(Update::Level {
                level,
                seconds,
                boost: self.boost.total_db(),
            });
        }
        self.pump();
    }

    /// Pass audio of the front take on to the worker.
    fn pump(&mut self) {
        let config = self.config();
        let model = self.speech.model();
        let Some(take) = self.takes.front_mut().filter(|take| !take.is_held) else {
            return;
        };
        let Some(model) = model else { return };
        let mut result = Ok(());
        if !take.begun {
            let options = run_options(&config.speech, &model, &config.vocabulary, false);
            result = self
                .speech
                .begin(take.id, config.speech.transcribe_during_pauses, options);
            take.begun = true;
            take.sent = 0;
            take.finish_sent = false;
        }
        // Small blocks would mean hundreds of messages a second.
        let ready = take.audio.len() - take.sent;
        if result.is_ok() && (ready >= 1_600 || (take.stopped && ready > 0)) {
            result = self.speech.audio(take.id, &take.audio[take.sent..]);
            take.sent = take.audio.len();
        }
        if result.is_ok() && take.stopped && !take.finish_sent {
            result = self.speech.finish(take.id);
            take.finish_sent = true;
        }
        if let Err(problem) = result {
            self.retry_or_give_up(problem, true);
        }
    }

    fn stop(&mut self) {
        let config = self.config();
        self.close_microphone();
        self.recording.store(false, Ordering::SeqCst);
        self.keys.hands_free = false;
        let desktop = Arc::clone(&self.services.desktop);
        let Some(take) = self.takes.back_mut().filter(|take| !take.stopped) else {
            return;
        };
        let shortest = match take.purpose {
            Purpose::Dictation => TOO_SHORT_MS,
            Purpose::Command => NO_COMMAND_MS,
        };
        if samples_to_ms(take.audio.len()) < shortest {
            self.cancel("Keep holding the key while you speak.");
            return;
        }
        take.stopped = true;
        // Nobody was heard so far. Now the speech model has the last word.
        take.is_held = false;
        if take.mode.context != ContextSource::None {
            take.context = Some(read_context(desktop, take.mode.context));
        }
        let mode = take.mode.name.clone();
        if config.audio.sounds {
            cue::play(Cue::Stop);
        }
        self.stage(Stage::Transcribing, &mode, "");
        self.pump();
    }

    fn cancel(&mut self, message: &str) {
        let was_recording = self.is_recording();
        self.close_microphone();
        self.recording.store(false, Ordering::SeqCst);
        self.keys.hands_free = false;
        // While recording, only that recording is dropped. Otherwise everything
        // that is still on its way.
        let dropped: Vec<Take> = if was_recording {
            self.takes.pop_back().into_iter().collect()
        } else {
            self.abandoned.store(self.next_id, Ordering::SeqCst);
            self.takes.drain(..).collect()
        };
        for take in dropped.iter().filter(|take| take.begun) {
            self.speech.cancel(take.id);
        }
        if let Some(take) = dropped.last() {
            self.stage(Stage::Dismissed, &take.mode.name, message);
        }
        self.pump();
    }

    fn on_speech(&mut self, event: Event) {
        match event {
            Event::Loaded { .. } => {
                self.report_speech();
                match self.takes.back() {
                    Some(take) => self.prepare_for(take.purpose, &take.mode),
                    None => self.prepare_language(self.config().mode_for_app(None)),
                }
            }
            Event::Partial { id, text } => {
                let wanted = self.config().interface.live_preview;
                if wanted && self.takes.front().is_some_and(|take| take.id == id) {
                    (self.observer)(Update::Preview { text });
                }
            }
            Event::Done {
                id, text, wait_ms, ..
            } => {
                if self.takes.front().is_some_and(|take| take.id == id) {
                    if let Some(take) = self.takes.pop_front() {
                        self.hand_over(take, text, wait_ms as i64);
                    }
                    self.pump();
                }
            }
            Event::Failed { id, kind, message } => {
                self.report_speech();
                if id.is_none() || self.takes.front().map(|take| take.id) == id {
                    self.retry_or_give_up(message, is_device_failure(kind));
                }
            }
            Event::Exited { .. } => {
                self.report_speech();
                if !self.takes.is_empty() {
                    self.retry_or_give_up("Speech recognition stopped unexpectedly.".into(), true);
                }
            }
            _ => {}
        }
    }

    /// The audio is still here, so a failed worker can be replaced and given
    /// the whole take again.
    fn retry_or_give_up(&mut self, problem: String, worth_retrying: bool) {
        let Some(take) = self.takes.front_mut() else {
            return;
        };
        if worth_retrying && !take.retried {
            take.retried = true;
            take.begun = false;
            take.sent = 0;
            take.finish_sent = false;
            if self.speech.restart_on_cpu().is_ok() {
                self.pump();
                return;
            }
        }
        let Some(mut take) = self.takes.pop_front() else {
            return;
        };
        if !take.stopped {
            // The recording was still running.
            self.close_microphone();
            self.recording.store(false, Ordering::SeqCst);
            take.stopped = true;
        }
        let file = self
            .services
            .paths
            .recordings()
            .join(format!("not-transcribed-{}.wav", now_ms()));
        let saved = recorder::save_wav(&file, &take.audio).is_ok();
        let message = if saved {
            format!("{problem} Your recording is saved: {}", file.display())
        } else {
            problem
        };
        self.fail(&take.mode.name, message);
        self.pump();
    }

    fn hand_over(&mut self, take: Take, heard: String, speech_ms: i64) {
        if heard.trim().is_empty() {
            // A working microphone always picks up some noise.
            if take.loudest < 0.000_3 {
                let microphone = self.config().audio.microphone;
                let volume = self.services.desktop.input_volume(microphone.as_deref());
                let problem = if volume.is_some_and(|volume| volume.is_muted) {
                    "The microphone is muted in Windows. Press the mute key on your keyboard, or unmute \
                     it in Settings → System → Sound."
                } else {
                    "Only silence came from the microphone. It is probably muted: check the mute key and \
                     the sound settings."
                };
                self.fail(&take.mode.name, problem.into());
            } else {
                self.stage(Stage::Dismissed, &take.mode.name, "No speech was heard.");
            }
            return;
        }
        if take.purpose == Purpose::Command {
            // To the question of the assistant, "yes" does as well as the key.
            if let Some(yes) = commands::answer(&heard).filter(|_| self.consent.is_open()) {
                self.consent.give(yes);
                return;
            }
            if !commands::is_command(&heard) {
                self.stage(Stage::Dismissed, &take.mode.name, "No command was heard.");
                return;
            }
        }
        self.ahead.transcribed.fetch_add(1, Ordering::SeqCst);
        let _ = self.finisher.send(FinishJob {
            id: take.id,
            purpose: take.purpose,
            mode: take.mode,
            app: take.app,
            heard,
            audio: take.audio,
            speech_ms,
            model: self.speech.model().map(|model| model.name).unwrap_or_default(),
            context: take.context,
        });
    }

    fn paste_last(&mut self) {
        if self.last_text.is_empty() {
            return;
        }
        let config = self.config();
        let app = self.services.desktop.foreground_app();
        let options = insert_options(&config, app.as_ref());
        if let Err(problem) = self.services.desktop.insert(&self.last_text, &options) {
            self.stage(Stage::Failed, "", problem.to_string());
        }
    }

    fn tick(&mut self) {
        if self
            .armed
            .is_some_and(|since| since.elapsed() >= self.keys.patience())
        {
            self.start();
        }
        let config = self.config();
        if let Some(take) = self.takes.back().filter(|take| !take.stopped) {
            let too_long = take.started.elapsed() > Duration::from_secs(u64::from(config.audio.max_seconds));
            let silence = u64::from(config.audio.auto_stop_silence_ms);
            let went_quiet = silence > 0
                && self.keys.hands_free
                && take.last_voice > take.started
                && take.last_voice.elapsed() > Duration::from_millis(silence);
            if too_long || went_quiet {
                self.stop();
            }
            return;
        }
        if self.microphone.is_some() && self.microphone_idle_since.elapsed() > KEEP_MICROPHONE {
            self.microphone = None;
        }
        if self.takes.is_empty() {
            self.speech.unload_if_idle(config.speech.unload_after_minutes);
            self.services.language.maintain();
            if self.checked_place.elapsed() > CHECK_PLACE {
                self.checked_place = Instant::now();
                let mode = config.mode_for_app(None);
                self.services
                    .language
                    .check_place(|| prompt::preamble(mode, &config.vocabulary, config.llm.strict));
            }
            self.look_for_room();
        }
    }
}

fn loudest(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |most, sample| most.max(sample.abs()))
}

fn read_context(desktop: Arc<dyn Desktop>, source: ContextSource) -> Receiver<Option<String>> {
    let (reply, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let text = match source {
            ContextSource::Selection => desktop.selected_text().ok().flatten(),
            ContextSource::Clipboard => desktop.clipboard_text(),
            ContextSource::None => None,
        };
        let _ = reply.send(text);
    });
    answer
}

/// Settings for inserting into `app`, including the user's rule for it.
pub fn insert_options(config: &Config, app: Option<&AppInfo>) -> InsertOptions {
    let rule = app.and_then(|app| {
        config
            .output
            .apps
            .iter()
            .find(|rule| rule.app.eq_ignore_ascii_case(&app.executable))
    });
    InsertOptions {
        method: rule.map_or(config.output.method, |rule| rule.method),
        keys: rule.map(|rule| rule.keys).unwrap_or_default(),
        restore_clipboard: config.output.restore_clipboard,
        restore_delay: Duration::from_millis(u64::from(config.output.restore_delay_ms)),
        keep_copy: config.output.keep_copy,
    }
}

/// Rewrites and inserts finished transcripts, one after the other so they
/// arrive in the order they were spoken.
fn start_finisher(
    services: &Services,
    observer: Observer,
    recording: Arc<AtomicBool>,
    abandoned: Arc<AtomicU64>,
    ahead: Arc<Ahead>,
    consent: Arc<Consent>,
    inputs: Sender<Input>,
) -> Sender<FinishJob> {
    let (jobs, inbox) = mpsc::channel::<FinishJob>();
    let finisher = Finisher {
        config: Arc::clone(&services.config),
        paths: services.paths.clone(),
        desktop: Arc::clone(&services.desktop),
        language: services.language.clone(),
        history: Arc::clone(&services.history),
        observer,
        recording,
        abandoned,
        ahead,
        consent,
    };
    let _ = std::thread::Builder::new()
        .name("bolo-finisher".into())
        .spawn(move || {
            let mut done = 0;
            while let Ok(job) = inbox.recv() {
                done += 1;
                let text = match job.purpose {
                    Purpose::Dictation => Some(finisher.finish(job)),
                    Purpose::Command => finisher.assist(job, done),
                };
                if let Some(text) = text {
                    if inputs.send(Input::Finished { text }).is_err() {
                        return;
                    }
                }
            }
        });
    jobs
}

struct Finisher {
    config: Arc<RwLock<Config>>,
    paths: Paths,
    desktop: Arc<dyn Desktop>,
    language: LanguageService,
    history: Arc<Mutex<History>>,
    observer: Observer,
    recording: Arc<AtomicBool>,
    abandoned: Arc<AtomicU64>,
    ahead: Arc<Ahead>,
    consent: Arc<Consent>,
}

impl Finisher {
    /// Escape was pressed after this dictation.
    fn is_abandoned(&self, id: u64) -> bool {
        id < self.abandoned.load(Ordering::SeqCst)
    }

    fn stage(&self, stage: Stage, mode: &str, message: String) {
        // The next recording has already started; leave its overlay alone.
        if !self.recording.load(Ordering::SeqCst) {
            (self.observer)(Update::Stage {
                stage,
                mode: mode.to_owned(),
                message,
                hands_free: false,
            });
        }
    }

    fn finish(&self, job: FinishJob) -> String {
        let config = self
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mode = &job.mode;
        let context = job
            .context
            .and_then(|answer| answer.recv_timeout(Duration::from_millis(1_500)).ok())
            .flatten();

        let outcome = {
            let _hold = self.language.hold(true);
            let client = if mode.kind == ModeKind::Raw || self.is_abandoned(job.id) {
                Err(LlmError::Loading)
            } else {
                self.stage(Stage::Rewriting, &mode.name, String::new());
                let patience = Duration::from_millis(u64::from(config.llm.timeout_ms));
                let (abandoned, id) = (Arc::clone(&self.abandoned), job.id);
                let interrupt = Interrupt::when(move || id < abandoned.load(Ordering::SeqCst));
                self.language
                    .client(patience)
                    .map(|client| client.until(interrupt))
            };
            rewrite::finish(
                &job.heard,
                context.as_deref(),
                mode,
                &config.vocabulary,
                &config.llm,
                client.as_ref().map_err(Clone::clone),
            )
        };

        let is_wanted = !self.is_abandoned(job.id);
        let (stage, message) = if is_wanted {
            self.insert(&outcome, job.app.as_ref(), &config)
        } else {
            // Nothing is lost: it can be copied there.
            (
                Stage::Dismissed,
                "Stopped with Esc, so it was not inserted.".to_owned(),
            )
        };

        let mut entry = Entry::new(EntryKind::Dictation);
        entry.title = title(&outcome.text);
        entry.mode = mode.name.clone();
        entry.app = job.app.map(|app| app.executable).unwrap_or_default();
        entry.raw_text = job.heard;
        entry.final_text = outcome.text.clone();
        entry.model = job.model;
        entry.duration_ms = samples_to_ms(job.audio.len());
        entry.speech_ms = job.speech_ms;
        entry.rewrite_ms = outcome.rewrite_ms;
        entry.notice = message.clone();
        if config.history.enabled {
            if config.history.keep_audio {
                let file = self
                    .paths
                    .recordings()
                    .join("dictations")
                    .join(format!("{}.wav", entry.created_ms));
                if recorder::save_wav(&file, &job.audio).is_ok() {
                    entry.source = file.display().to_string();
                }
            }
            let mut history = self
                .history
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            entry.id = history.add(&entry, &[]).unwrap_or(0);
            let _ = history.delete_older_than(config.history.keep_days);
        }
        // After Escape nothing comes back onto the screen.
        self.stage(stage, &mode.name, if is_wanted { message } else { String::new() });
        (self.observer)(Update::Finished {
            entry: Box::new(entry),
        });
        // The text is in place; there is time to put things right.
        self.language.check_speed(
            outcome.tokens_per_second,
            prompt::preamble(mode, &config.vocabulary, config.llm.strict),
        );
        outcome.text
    }

    /// Whether the user agrees with a plan. A tap of the key says yes. Who holds it can
    /// say yes or no, or wants something else. If then nothing is said, the question
    /// comes again: it was a slow tap. `number` is which transcript this command is.
    fn is_agreed(&self, id: u64, number: u64, mode: &str, question: &str) -> bool {
        let is_outdated = || self.is_abandoned(id) || self.ahead.transcribed.load(Ordering::SeqCst) > number;
        let is_recording = || self.recording.load(Ordering::SeqCst);
        let mut end = Instant::now() + CONFIRM;
        self.consent.forget();
        loop {
            if !self.consent.is_answered() {
                self.stage(Stage::Confirming, mode, question.to_owned());
            }
            match self.consent.ask(end, || is_outdated() || is_recording()) {
                Answer::Yes => return true,
                Answer::No => return false,
                Answer::Over => {}
            }
            let is_open = || is_recording() || self.ahead.under_way.load(Ordering::SeqCst) > 0;
            while is_open() && !is_outdated() && !self.consent.is_answered() {
                std::thread::sleep(Duration::from_millis(30));
            }
            if is_outdated() {
                self.consent.forget();
                return false;
            }
            end = end.max(Instant::now() + CONFIRM / 2);
        }
    }

    /// A command: rules or the language model propose a few steps, the user sees
    /// what would be written or closed, and Bolo carries them out. Returns what was
    /// written. `number` is which transcript this is since Bolo was started.
    fn assist(&self, job: FinishJob, number: u64) -> Option<String> {
        let config = self
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let name = job.mode.name.clone();
        let said = config.vocabulary.apply(job.heard.trim());
        self.stage(Stage::Rewriting, &name, String::new());
        let begun = Instant::now();
        let ask_the_model = || {
            let (abandoned, ahead, id) = (Arc::clone(&self.abandoned), Arc::clone(&self.ahead), job.id);
            // Something newer is waiting for the model, or for its turn.
            let interrupt = Interrupt::when(move || {
                id < abandoned.load(Ordering::SeqCst) || ahead.transcribed.load(Ordering::SeqCst) > number
            });
            let _hold = self.language.hold(true);
            self.language
                .client(PLAN_TIME)
                .map_err(|problem| format!("The assistant needs the language model: {problem}."))
                .and_then(|client| assistant::plan(&client.until(interrupt), &said, PLAN_TIME))
        };
        let planned = if self.is_abandoned(job.id) {
            Err(String::new())
        } else {
            decide(self.desktop.as_ref(), job.app.as_ref(), &said, ask_the_model)
        };
        let planning_ms = begun.elapsed().as_millis() as i64;

        // What it is about to do, and all that it writes.
        let mut summary = String::new();
        let mut draft = None;
        let mut is_written = false;
        let (stage, message) = match planned {
            _ if self.is_abandoned(job.id) => (Stage::Dismissed, String::new()),
            Err(_) if self.ahead.transcribed.load(Ordering::SeqCst) > number => {
                (Stage::Dismissed, "You went on to something else.".into())
            }
            Err(problem) => (Stage::Failed, problem),
            Ok(Plan {
                answer: Some(answer), ..
            }) => (Stage::Done, answer),
            Ok(plan) if plan.steps.is_empty() => (Stage::Dismissed, plan.refusal.unwrap_or_default()),
            Ok(plan) => {
                summary = assistant::describe(&plan);
                draft = assistant::text_of(&plan.steps);
                let may_go = !assistant::asks_first(&plan, config.assistant.quick_drafts)
                    || self.is_agreed(job.id, number, &name, &assistant::question(&plan));
                let hand = Hand {
                    desktop: self.desktop.as_ref(),
                    config: &config,
                    report: &|text| self.stage(Stage::Rewriting, &name, text),
                    is_stopped: &|| self.is_abandoned(job.id),
                    is_awaited: &|| {
                        !self.recording.load(Ordering::SeqCst)
                            && self.ahead.transcribed.load(Ordering::SeqCst) == number
                    },
                };
                if !may_go {
                    (Stage::Dismissed, "Nothing was done.".into())
                } else {
                    match hand.carry_out(&plan) {
                        Ok(remark) => {
                            is_written = true;
                            (Stage::Done, remark)
                        }
                        Err(problem) if self.is_abandoned(job.id) => (Stage::Dismissed, problem),
                        Err(problem) => (Stage::Failed, problem),
                    }
                }
            }
        };

        let mut entry = Entry::new(EntryKind::Dictation);
        entry.mode = name.clone();
        entry.app = job.app.map(|app| app.executable).unwrap_or_default();
        entry.raw_text = job.heard;
        // The draft is there even if it was turned down or could not be written.
        entry.final_text = match &draft {
            Some(draft) => format!("{summary}\n\n{draft}"),
            None if summary.is_empty() => said,
            None => summary,
        };
        entry.title = title(&entry.final_text);
        entry.model = job.model;
        entry.duration_ms = samples_to_ms(job.audio.len());
        entry.speech_ms = job.speech_ms;
        entry.rewrite_ms = planning_ms;
        entry.notice = message.clone();
        if config.history.enabled {
            let mut history = self
                .history
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            entry.id = history.add(&entry, &[]).unwrap_or(0);
            let _ = history.delete_older_than(config.history.keep_days);
        }
        let is_wanted = !self.is_abandoned(job.id);
        self.stage(stage, &name, if is_wanted { message } else { String::new() });
        (self.observer)(Update::Finished {
            entry: Box::new(entry),
        });
        draft.filter(|_| is_written)
    }

    /// Put the text where the cursor is. Returns what to say about it.
    fn insert(&self, outcome: &rewrite::Outcome, app: Option<&AppInfo>, config: &Config) -> (Stage, String) {
        let mut text = outcome.text.clone();
        if config.output.trailing_space && !text.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        let mut options = insert_options(config, app);
        // Started with the button in Bolo's window: there is nowhere to type.
        let nowhere = self.desktop.foreground_app().is_some_and(|app| app.is_bolo);
        if nowhere {
            options.method = InsertMethod::CopyOnly;
        }
        match self.desktop.insert(&text, &options) {
            Ok(()) if nowhere && outcome.notice.is_none() => {
                (Stage::Done, "Copied. Paste it where you want it.".to_owned())
            }
            Ok(()) => (Stage::Done, outcome.notice.clone().unwrap_or_default()),
            // The text is safe on the clipboard; say so instead of "failed".
            Err(problem @ PlatformError::ElevatedTarget { .. }) => (Stage::Done, problem.to_string()),
            Err(problem) => {
                let _ = self.desktop.copy(&text);
                (Stage::Failed, format!("{problem} The text is on the clipboard."))
            }
        }
    }
}

/// The beginning of a text, cut at a word.
pub fn title(text: &str) -> String {
    const LENGTH: usize = 64;
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= LENGTH {
        return line.to_owned();
    }
    let cut: String = line.chars().take(LENGTH).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(start, _)| start);
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESS: HotkeyEvent = HotkeyEvent::Pressed(Action::Dictate);
    const RELEASE: HotkeyEvent = HotkeyEvent::Released(Action::Dictate);
    const INTERRUPT: HotkeyEvent = HotkeyEvent::Interrupted(Action::Dictate);

    /// Plays `(milliseconds, event)` pairs and returns the decisions.
    fn play(behavior: HotkeyBehavior, events: &[(u64, HotkeyEvent)]) -> Vec<Decision> {
        let origin = Instant::now();
        let mut keys = KeyLogic::default();
        let mut phase = Phase::Idle;
        let mut armed_at = 0;
        events
            .iter()
            .map(|(at, event)| {
                if phase == Phase::Armed && at - armed_at >= HOLD.as_millis() as u64 {
                    phase = Phase::Recording;
                }
                let now = origin + Duration::from_millis(*at);
                let decision = keys.decide(*event, behavior, phase, now);
                match decision {
                    Decision::Arm => {
                        phase = Phase::Armed;
                        armed_at = *at;
                    }
                    Decision::Start => phase = Phase::Recording,
                    Decision::Stop | Decision::Discard | Decision::Disarm => phase = Phase::Idle,
                    _ => {}
                }
                decision
            })
            .collect()
    }

    #[test]
    fn smart_key_holds_to_talk() {
        assert_eq!(
            play(HotkeyBehavior::Smart, &[(0, PRESS), (2_000, RELEASE)]),
            [Decision::Start, Decision::Stop]
        );
    }

    #[test]
    fn smart_key_taps_to_go_hands_free() {
        assert_eq!(
            play(
                HotkeyBehavior::Smart,
                &[
                    (0, PRESS),
                    (120, RELEASE),
                    (9_000, PRESS),
                    (9_100, RELEASE),
                    (12_000, PRESS)
                ]
            ),
            [
                Decision::Start,
                Decision::HandsFree,
                Decision::Stop,
                Decision::Nothing,
                Decision::Start
            ]
        );
    }

    #[test]
    fn a_held_key_records_and_a_tap_does_nothing() {
        assert_eq!(
            play(HotkeyBehavior::Hold, &[(0, PRESS), (90, RELEASE)]),
            [Decision::Arm, Decision::Disarm]
        );
        assert_eq!(
            play(HotkeyBehavior::Hold, &[(0, PRESS), (2_500, RELEASE)]),
            [Decision::Arm, Decision::Stop]
        );
        // Right Ctrl + C, and a second hold afterwards.
        assert_eq!(
            play(
                HotkeyBehavior::Hold,
                &[
                    (0, PRESS),
                    (80, INTERRUPT),
                    (200, RELEASE),
                    (900, PRESS),
                    (3_000, RELEASE)
                ]
            ),
            [
                Decision::Arm,
                Decision::Disarm,
                Decision::Nothing,
                Decision::Arm,
                Decision::Stop
            ]
        );
    }

    #[test]
    fn toggle_starts_and_stops_on_press() {
        assert_eq!(
            play(
                HotkeyBehavior::Toggle,
                &[(0, PRESS), (3_000, RELEASE), (5_000, PRESS), (5_100, RELEASE)]
            ),
            [
                Decision::Start,
                Decision::Nothing,
                Decision::Stop,
                Decision::Nothing
            ]
        );
    }

    #[test]
    fn a_key_combination_is_not_a_dictation() {
        assert_eq!(
            play(HotkeyBehavior::Smart, &[(0, PRESS), (150, INTERRUPT)]),
            [Decision::Start, Decision::Discard]
        );
        // After real speech the words are kept.
        assert_eq!(
            play(HotkeyBehavior::Smart, &[(0, PRESS), (4_000, INTERRUPT)]),
            [Decision::Start, Decision::Stop]
        );
    }

    #[test]
    fn a_plan_waits_for_the_key_and_gives_up_by_itself() {
        let consent = Arc::new(Consent::default());
        consent.give(true);
        let asked = Arc::clone(&consent);
        let soon = |milliseconds| Instant::now() + Duration::from_millis(milliseconds);
        let later = soon(5_000);
        let waiting = std::thread::spawn(move || asked.ask(later, || false));
        while !consent.is_asked() {
            std::thread::sleep(Duration::from_millis(5));
        }
        consent.give(true);
        assert_eq!(waiting.join().unwrap(), Answer::Yes);
        assert!(!consent.is_asked());
        let begun = Instant::now();
        assert_eq!(consent.ask(soon(120), || false), Answer::No, "no answer is a no");
        assert!(begun.elapsed() >= Duration::from_millis(120));
        assert_eq!(
            consent.ask(soon(5_000), || true),
            Answer::Over,
            "a new recording interrupts it"
        );
        assert!(!consent.is_asked() && consent.is_open());
        // What was said meanwhile was "yes".
        consent.give(true);
        assert!(consent.is_answered());
        assert_eq!(consent.ask(soon(5_000), || false), Answer::Yes);
        assert!(!consent.is_open());
        consent.give(true);
        assert!(!consent.is_answered(), "nobody asked");
    }

    #[test]
    fn there_is_time_to_tap_two_keys() {
        let mut keys = KeyLogic::default();
        assert_eq!(keys.patience(), HOLD);
        // Right Ctrl may be followed by Space, and both together say yes.
        keys.may_be_answer = true;
        assert!(keys.patience() > HOLD && keys.patience() < ANSWER);
        keys.is_answer = true;
        assert_eq!(keys.patience(), ANSWER);
    }

    #[test]
    fn a_tap_answers_the_assistant_and_a_held_key_says_something_else() {
        for behavior in [
            HotkeyBehavior::Hold,
            HotkeyBehavior::Smart,
            HotkeyBehavior::Toggle,
        ] {
            let mut keys = KeyLogic {
                is_answer: true,
                ..KeyLogic::default()
            };
            let begun = Instant::now();
            let after = |milliseconds| begun + Duration::from_millis(milliseconds);
            assert_eq!(
                keys.decide(PRESS, behavior, Phase::Idle, begun),
                Decision::Arm,
                "it does not listen yet"
            );
            assert_eq!(
                keys.decide(RELEASE, behavior, Phase::Armed, after(120)),
                Decision::Agree
            );
            assert_eq!(
                keys.decide(INTERRUPT, behavior, Phase::Armed, after(120)),
                Decision::Disarm,
                "Ctrl+C is no answer"
            );
            // Longer than its patience, so it listens by now.
            assert!(keys.patience() > HOLD);
            let ends_it = if behavior == HotkeyBehavior::Toggle {
                Decision::Nothing
            } else {
                Decision::Stop
            };
            assert_eq!(
                keys.decide(RELEASE, behavior, Phase::Recording, after(2_000)),
                ends_it
            );
        }
    }

    #[test]
    fn titles_are_cut_at_words() {
        assert_eq!(title("Salam sab ko.\nDoosri line"), "Salam sab ko.");
        let long = title(&"lafz ".repeat(40));
        assert!(long.ends_with("lafz…") && long.chars().count() <= 65);
    }

    #[test]
    fn app_rules_override_the_defaults() {
        let config = Config::default();
        let app = |name: &str| AppInfo {
            executable: name.into(),
            ..AppInfo::default()
        };
        let normal = insert_options(&config, Some(&app("notepad.exe")));
        assert_eq!(normal.keys, bolo_core::config::PasteKeys::CtrlV);
        let git_bash = insert_options(&config, Some(&app("MinTTY.exe")));
        assert_eq!(git_bash.keys, bolo_core::config::PasteKeys::ShiftInsert);
    }
}
