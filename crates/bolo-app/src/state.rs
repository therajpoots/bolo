//! Everything the windows and commands share.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::Duration;

use bolo_core::catalog::{self, Component};
use bolo_core::config::InterfaceConfig;
use bolo_core::hardware::{self, Hardware};
use bolo_core::history::History;
use bolo_core::memory::Memory;
use bolo_core::net::{self, Reach};
use bolo_core::{Config, Paths};
use bolo_platform::{package, Action, Desktop, Hotkeys, Shortcut};
use bolo_runtime::dictation::{Dictation, Services, Stage, Update};
use bolo_runtime::files::{FileQueue, JobState};
use bolo_runtime::language::LanguageService;
use bolo_runtime::microphone::MicrophoneTest;
use bolo_runtime::Launcher;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::meetings::Meetings;
use crate::overlay::{self, Overlay};
use crate::updates::Updates;
use crate::{tray, windows};

type Failure = Box<dyn std::error::Error>;

pub struct AppState {
    pub app: AppHandle,
    pub paths: Paths,
    pub desktop: Arc<dyn Desktop>,
    pub launcher: Launcher,
    pub history: Arc<Mutex<History>>,
    pub language: LanguageService,
    pub files: FileQueue,
    pub meetings: Meetings,
    pub updates: Updates,
    pub overlay: Overlay,
    /// Runs while the settings show how loud the microphone is.
    pub microphone_test: Mutex<Option<MicrophoneTest>>,
    config: Arc<RwLock<Config>>,
    memory: Mutex<Memory>,
    hardware: Mutex<Hardware>,
    dictation: OnceLock<Dictation>,
    hotkeys: Mutex<Option<Hotkeys>>,
    /// Shown until the user has dealt with them.
    config_problem: Mutex<Option<String>>,
    shortcut_problem: Mutex<Option<String>>,
    /// A program that ran as administrator, where Bolo cannot hear the key.
    out_of_reach: Mutex<Option<String>>,
    /// From the key until the text is in place.
    pub dictating: AtomicBool,
    escape_watched: AtomicBool,
    /// Set to stop the download that is running.
    pub cancel_install: AtomicBool,
    pub installing: AtomicBool,
    errands: Mutex<Vec<Errand>>,
    /// Whether the system itself keeps Bolo off the network right now.
    pub network_closed: AtomicBool,
}

/// What Bolo needs the internet for. At any other time its network is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Errand {
    /// Models and engines the user asked for.
    Models,
    /// A look for a new version, and its download.
    Update,
}

/// The network stays open for its errand until this is dropped.
#[must_use]
pub struct OpenNetwork {
    state: Arc<AppState>,
    errand: Errand,
}

impl Drop for OpenNetwork {
    fn drop(&mut self) {
        let mut errands = lock(&self.state.errands);
        if let Some(index) = errands.iter().position(|errand| *errand == self.errand) {
            errands.remove(index);
        }
        self.state.set_network(&errands);
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl AppState {
    pub fn start(app: &AppHandle) -> Result<Arc<Self>, Failure> {
        let paths = Paths::discover(package::data_folder());
        std::fs::create_dir_all(paths.root())?;
        let loaded = Config::load(&paths.config());
        let launcher = Launcher::this_program()?;
        let desktop: Arc<dyn Desktop> = Arc::new(bolo_platform::desktop());
        let hardware = Hardware::detect(paths.root(), &[]);
        // A damaged history must not keep Bolo from starting.
        let mut problem = loaded.problem;
        let history = History::open(&paths.history()).or_else(|error| {
            let kept = paths.history().with_extension("damaged.db");
            let _ = std::fs::rename(paths.history(), &kept);
            problem = Some(format!(
                "The history could not be opened ({error}). It was set aside as {}.",
                kept.display()
            ));
            History::open(&paths.history())
        })?;
        let history = Arc::new(Mutex::new(history));
        let config = Arc::new(RwLock::new(loaded.config));

        let language = {
            let app = app.clone();
            LanguageService::new(
                launcher.clone(),
                paths.clone(),
                Arc::clone(&desktop),
                hardware.clone(),
                move |status| {
                    let _ = app.emit("language", status);
                },
            )
        };
        let files = {
            let app = app.clone();
            FileQueue::new(
                launcher.clone(),
                paths.clone(),
                Arc::clone(&config),
                hardware.clone(),
                Arc::clone(&history),
                move |jobs| {
                    let _ = app.emit("jobs", jobs);
                },
            )
        };
        let state = Arc::new(Self {
            app: app.clone(),
            memory: Mutex::new(Memory::load(&paths)),
            paths,
            desktop,
            launcher,
            history,
            language,
            files,
            meetings: Meetings::default(),
            updates: Updates::default(),
            overlay: Overlay::new(app),
            microphone_test: Mutex::new(None),
            config,
            hardware: Mutex::new(hardware),
            dictation: OnceLock::new(),
            hotkeys: Mutex::new(None),
            config_problem: Mutex::new(problem),
            shortcut_problem: Mutex::new(None),
            out_of_reach: Mutex::new(None),
            dictating: AtomicBool::new(false),
            escape_watched: AtomicBool::new(false),
            cancel_install: AtomicBool::new(false),
            installing: AtomicBool::new(false),
            errands: Mutex::default(),
            network_closed: AtomicBool::new(false),
        });
        // Before anything else is started, so that everything inherits it.
        state.guard_network();

        let observer = Arc::downgrade(&state);
        let dictation = Dictation::start(
            Services {
                config: Arc::clone(&state.config),
                paths: state.paths.clone(),
                launcher: state.launcher.clone(),
                desktop: Arc::clone(&state.desktop),
                language: state.language.clone(),
                history: Arc::clone(&state.history),
            },
            move |update| {
                if let Some(state) = observer.upgrade() {
                    state.on_dictation(&update);
                }
            },
        );
        let _ = state.dictation.set(dictation);
        Ok(state)
    }

    pub fn dictation(&self) -> &Dictation {
        self.dictation.get().expect("set before the state is shared")
    }

    pub fn config(&self) -> Config {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Only this part of the settings, for what has to be quick.
    pub fn interface(&self) -> InterfaceConfig {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .interface
            .clone()
    }

    pub fn hardware(&self) -> Hardware {
        lock(&self.hardware).clone()
    }

    pub fn memory(&self) -> Memory {
        lock(&self.memory).clone()
    }

    pub fn remember(&self, change: impl FnOnce(&mut Memory)) {
        let mut memory = lock(&self.memory);
        change(&mut memory);
        memory.save(&self.paths);
    }

    /// Work that would be lost if Bolo ended now, as a sentence for the user.
    pub fn unfinished_work(&self) -> Option<&'static str> {
        let meeting = self.meetings.status();
        let has_files = || {
            let jobs = self.files.jobs();
            jobs.iter()
                .any(|job| matches!(job.state, JobState::Waiting | JobState::Running))
        };
        if self.dictating.load(Ordering::SeqCst) {
            Some("Finish your dictation first.")
        } else if meeting.is_recording() {
            Some("A meeting is being recorded. Stop the recording first.")
        } else if meeting.is_working() {
            Some("Bolo is still working on a meeting. Try again when the notes are there.")
        } else if has_files() {
            Some("Bolo is still transcribing files. Try again when they are done.")
        } else if self.installing.load(Ordering::SeqCst) {
            Some("Bolo is still downloading a model. Try again when it is there.")
        } else {
            None
        }
    }

    pub fn stop_microphone_test(&self) {
        self.end_test(None);
    }

    /// An old timeout or a page being unloaded must not stop a later test.
    pub fn end_test(&self, id: Option<u64>) {
        let test = lock(&self.microphone_test).take_if(|test| id.is_none_or(|id| id == test.id));
        if let Some(test) = test {
            let id = test.id;
            drop(test);
            let _ = self.app.emit("microphone-test-ended", id);
        }
    }

    /// Runs on the dictation thread, so nothing here may wait for a window.
    fn on_dictation(self: &Arc<Self>, update: &Update) {
        if matches!(
            update,
            Update::Stage {
                stage: Stage::Starting,
                ..
            }
        ) {
            self.stop_microphone_test();
        }
        let _ = self.app.emit("dictation", update);
        overlay::follow(self, update);
        if let Update::Stage { stage, .. } = update {
            // Files and meetings step aside while the user is waiting for text.
            let busy = matches!(stage, Stage::Starting | Stage::Recording | Stage::Transcribing);
            self.files.set_paused(busy);
            self.meetings.set_paused(busy);
            let is_under_way = busy || matches!(stage, Stage::Rewriting | Stage::Confirming);
            self.dictating.store(is_under_way, Ordering::SeqCst);
            let (app, stage) = (self.app.clone(), *stage);
            let _ = self.app.run_on_main_thread(move || tray::show_stage(&app, stage));
        }
    }

    /// Close the network for all of Bolo. It opens only for an [`Errand`], or
    /// after allowing the local network, and then only for this process: the
    /// helpers stay locked in.
    pub fn guard_network(&self) {
        self.set_network(&lock(&self.errands));
    }

    /// Let this process reach the internet until the answer is dropped.
    pub fn open_network(self: &Arc<Self>, errand: Errand) -> OpenNetwork {
        let mut errands = lock(&self.errands);
        errands.push(errand);
        self.set_network(&errands);
        OpenNetwork {
            state: Arc::clone(self),
            errand,
        }
    }

    pub fn errands(&self) -> Vec<Errand> {
        lock(&self.errands).clone()
    }

    /// `errands` is what the lock guards, so that two threads cannot leave the
    /// network open by overtaking each other.
    fn set_network(&self, errands: &[Errand]) {
        let open = !errands.is_empty() || self.config().network.allow_lan;
        if open {
            self.adopt_helpers();
        }
        let enforced = self.desktop.close_network(!open);
        self.network_closed.store(enforced && !open, Ordering::SeqCst);
    }

    /// This includes the browser engine, which starts processes of its own.
    pub fn adopt_helpers(&self) {
        for process in hardware::process_tree().into_iter().skip(1) {
            self.desktop.adopt(process);
        }
    }

    /// Look for GPUs and load the models without holding up the window.
    pub fn load_in_background(self: &Arc<Self>) {
        let state = Arc::clone(self);
        std::thread::spawn(move || {
            state.adopt_helpers();
            state.detect_hardware();
            state.dictation().settings_changed(state.hardware());
            let _ = state.app.emit("hardware", state.hardware());
        });
    }

    pub fn detect_hardware(&self) {
        let devices = catalog::engine(Component::Speech)
            .filter(|engine| engine.installed(&self.paths).is_some())
            .map(|engine| self.launcher.devices(&engine.folder(&self.paths)))
            .unwrap_or_default();
        let hardware = Hardware::detect(self.paths.root(), &devices);
        self.files.set_hardware(hardware.clone());
        *lock(&self.hardware) = hardware;
    }

    /// Check, store and apply new settings. Problems come back as a sentence.
    pub fn save_config(self: &Arc<Self>, config: Config) -> Result<Config, String> {
        let config = config.normalized();
        let reach = if config.network.allow_lan {
            Reach::LocalNetwork
        } else {
            Reach::Loopback
        };
        for url in [&config.llm.ollama_url, &config.llm.llama_cpp_url] {
            net::check_url(url, reach)?;
        }
        for shortcut in [
            &config.hotkeys.dictate,
            &config.hotkeys.next_mode,
            &config.hotkeys.paste_last,
            &config.hotkeys.assistant,
        ] {
            if !shortcut.trim().is_empty() {
                Shortcut::parse(shortcut).map_err(|problem| problem.to_string())?;
            }
        }
        let assistant = config.hotkeys.assistant.trim();
        if !assistant.is_empty()
            && [
                &config.hotkeys.dictate,
                &config.hotkeys.next_mode,
                &config.hotkeys.paste_last,
            ]
            .iter()
            .any(|other| other.trim() == assistant)
        {
            return Err("The assistant needs a key of its own.".into());
        }
        let before = self.config();
        config
            .save(&self.paths.config())
            .map_err(|error| format!("Settings could not be saved: {error}"))?;
        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config.clone();
        // First, so the pages never draw the effects below with old settings.
        let _ = self.app.emit("config", &config);
        *lock(&self.config_problem) = None;

        if before.hotkeys != config.hotkeys {
            self.bind_shortcuts();
        }
        if before.network != config.network {
            self.guard_network();
        }
        if before.interface.start_with_system != config.interface.start_with_system {
            self.desktop
                .set_start_with_system(config.interface.start_with_system)
                .map_err(|problem| problem.to_string())?;
        }
        if before.interface != config.interface {
            windows::apply_appearance(&self.app, &config.interface);
        }
        if before.interface.overlay_design != config.interface.overlay_design {
            overlay::change_design(self);
        }
        self.dictation().settings_changed(self.hardware());
        tray::refresh(self);
        Ok(config)
    }

    pub fn set_mode(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let mut config = self.config();
        if config.mode(id).is_none() {
            return Err("That mode no longer exists.".into());
        }
        config.active_mode = id.to_owned();
        self.save_config(config).map(|_| ())
    }

    pub fn next_mode(self: &Arc<Self>) {
        let config = self.config();
        let current = config
            .modes
            .iter()
            .position(|mode| mode.id == config.active_mode)
            .unwrap_or(0);
        let next = &config.modes[(current + 1) % config.modes.len()];
        let name = next.name.clone();
        if self.set_mode(&next.id).is_ok() {
            overlay::note(self, name, Duration::from_millis(1_200));
        }
    }

    /// While a program that runs as administrator is in front, Windows hides
    /// every key from Bolo. Say so once, or the key just seems to be broken.
    pub fn watch_for_administrators(self: &Arc<Self>) {
        if !cfg!(windows) || self.desktop.is_administrator() {
            return;
        }
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || {
            let mut seen = None;
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let program = state
                    .desktop
                    .foreground_app()
                    .filter(|app| app.elevated)
                    .map(|app| app.executable.trim_end_matches(".exe").to_owned());
                // Not for something that is gone again in a moment.
                if program.is_some() && program == seen {
                    state.explain_silence(program.unwrap_or_default());
                    return;
                }
                seen = program;
            }
        });
    }

    fn explain_silence(self: &Arc<Self>, program: String) {
        overlay::note(
            self,
            format!("The key does nothing in {program}, because it runs as administrator. Open Bolo to change that."),
            Duration::from_secs(7),
        );
        let _ = self.app.emit("out-of-reach", &program);
        *lock(&self.out_of_reach) = Some(program);
    }

    pub fn out_of_reach(&self) -> Option<String> {
        lock(&self.out_of_reach).clone()
    }

    pub fn set_hotkeys(&self, hotkeys: Hotkeys) {
        *lock(&self.hotkeys) = Some(hotkeys);
    }

    /// Escape sends away what Bolo shows above the other windows. As long as
    /// there is nothing to send away, the key belongs to the app in front.
    pub fn watch_escape(&self, wanted: bool) {
        if self.escape_watched.swap(wanted, Ordering::SeqCst) == wanted {
            return;
        }
        if let Some(hotkeys) = lock(&self.hotkeys).as_ref() {
            let _ = hotkeys.bind(Action::Cancel, wanted.then(crate::escape));
        }
    }

    pub fn release_shortcuts(&self) {
        if let Some(hotkeys) = lock(&self.hotkeys).as_ref() {
            for action in [
                Action::Dictate,
                Action::NextMode,
                Action::PasteLast,
                Action::Assistant,
            ] {
                let _ = hotkeys.bind(action, None);
            }
        }
    }

    pub fn bind_shortcuts(&self) {
        let config = self.config().hotkeys;
        let mut problems = Vec::new();
        if let Some(hotkeys) = lock(&self.hotkeys).as_ref() {
            for (action, text) in [
                (Action::Dictate, &config.dictate),
                (Action::NextMode, &config.next_mode),
                (Action::PasteLast, &config.paste_last),
                (Action::Assistant, &config.assistant),
            ] {
                let shortcut = if text.trim().is_empty() {
                    Ok(None)
                } else {
                    Shortcut::parse(text).map(Some)
                };
                if let Err(problem) = shortcut.and_then(|shortcut| hotkeys.bind(action, shortcut)) {
                    problems.push(problem.to_string());
                }
            }
        }
        *lock(&self.shortcut_problem) = (!problems.is_empty()).then(|| problems.join(" "));
        let _ = self.app.emit("problems", self.problems());
    }

    pub fn report_shortcut_problem(&self, problem: String) {
        *lock(&self.shortcut_problem) = Some(problem);
        let _ = self.app.emit("problems", self.problems());
    }

    /// Things the user should know about, in plain sentences.
    pub fn problems(&self) -> Vec<String> {
        [&self.config_problem, &self.shortcut_problem]
            .into_iter()
            .filter_map(|problem| lock(problem).clone())
            .collect()
    }

    pub fn export_folder(&self) -> PathBuf {
        self.paths.exports()
    }

    pub fn shutdown(&self) {
        self.cancel_install.store(true, Ordering::Relaxed);
        self.updates.shutdown();
        lock(&self.hotkeys).take();
        self.stop_microphone_test();
        self.meetings.shutdown();
        self.files.shutdown();
        self.dictation().shutdown();
        self.language.stop();
    }
}
