//! The live speech worker: started early, kept ready, replaced when it fails.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bolo_core::catalog::{self, Component, ModelSpec, Role};
use bolo_core::config::{ComputeDevice, SpeechConfig};
use bolo_core::hardware::{self, Hardware};
use bolo_core::vocabulary::Vocabulary;
use bolo_core::Paths;
use bolo_engine::client::Worker;
use bolo_engine::protocol::{DeviceChoice, Event, FailureKind, LoadRequest, Request};
use bolo_engine::{worker, Device, RunOptions};
use bolo_platform::Desktop as _;
use serde::Serialize;

use crate::launcher::Launcher;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SpeechStatus {
    /// Not in memory. The next dictation loads it.
    #[default]
    Unloaded,
    /// The engine or the model has not been downloaded.
    NotInstalled {
        message: String,
    },
    Loading {
        model: String,
    },
    Ready {
        model: String,
        device: String,
        window_seconds: u32,
        load_ms: u64,
        notice: Option<String>,
        waits_for_gpu: bool,
    },
    Failed {
        message: String,
    },
}

/// A speech model on disk and how to call it.
#[derive(Debug, Clone)]
pub struct SpeechModel {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub language: Option<String>,
    pub spec: Option<&'static ModelSpec>,
}

/// The configured model, or the best installed one.
pub fn choose_model(
    config: &SpeechConfig,
    paths: &Paths,
    hardware: &Hardware,
) -> Result<SpeechModel, String> {
    let spoken =
        || Some(config.language.clone()).filter(|language| language != "auto" && !language.is_empty());
    let from_catalog = |spec: &'static ModelSpec| SpeechModel {
        id: spec.id.into(),
        name: spec.name.into(),
        path: spec.path(paths),
        // Tuned models only work with the language they were tuned for. English
        // spoken to the Roman Urdu model still comes out as English.
        language: spec
            .language
            .map(str::to_owned)
            .or_else(|| spec.takes_language.then(spoken).flatten()),
        spec: Some(spec),
    };

    let chosen = config.model.trim();
    if !chosen.is_empty() && catalog::find(chosen).is_none() {
        // A model file of the user's own.
        let path = PathBuf::from(chosen);
        return if path.is_file() {
            Ok(SpeechModel {
                id: chosen.into(),
                name: path
                    .file_stem()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path,
                language: spoken(),
                spec: None,
            })
        } else {
            Err(format!(
                "The speech model {chosen} was not found. Choose another in Models."
            ))
        };
    }
    if let Some(spec) = catalog::find(chosen).filter(|spec| spec.is_installed(paths)) {
        return Ok(from_catalog(spec));
    }
    if let Some(spec) = catalog::find(chosen) {
        return Err(format!("{} is not downloaded yet. Get it in Models.", spec.name));
    }
    let recommended = hardware.recommend().speech_model;
    let mut candidates: Vec<&'static ModelSpec> = catalog::MODELS
        .iter()
        .filter(|spec| spec.role == Role::Speech && spec.is_installed(paths))
        .collect();
    candidates.sort_by_key(|spec| spec.id != recommended);
    candidates
        .first()
        .map(|spec| from_catalog(spec))
        .ok_or_else(|| "No speech model is downloaded yet. Get one in Models.".into())
}

/// Everything a worker needs to load `model`.
pub fn load_request(
    config: &SpeechConfig,
    model: &SpeechModel,
    paths: &Paths,
    hardware: &Hardware,
    live: bool,
) -> Result<LoadRequest, String> {
    let engine = catalog::engine(Component::Speech)
        .ok_or("Bolo has no speech engine for this kind of computer yet.")?;
    if engine.installed(paths).is_none() {
        return Err("The speech engine is not installed yet. Get it in Models.".into());
    }
    let voice = catalog::find(catalog::VOICE_DETECTION).filter(|spec| spec.is_installed(paths));
    // TinyASR needs voice detection of its own kind as well.
    let onnx_voice = if bolo_engine::tiny::Tiny::is_model(&model.path) {
        let spec = catalog::find(catalog::TINY_VOICE_DETECTION).filter(|spec| spec.is_installed(paths));
        Some(spec.ok_or(format!(
            "{} needs its voice detection, which is missing. Delete the model in Models and download it again.",
            model.name
        ))?)
    } else {
        None
    };
    let threads = match (config.threads, live) {
        (0, true) => hardware.live_threads(),
        (0, false) => hardware.background_threads(),
        (threads, _) => threads as usize,
    };
    Ok(LoadRequest {
        engine: engine.folder(paths),
        model: model.path.clone(),
        voice_model: voice.map(|spec| spec.path(paths)),
        onnx_voice_model: onnx_voice.map(|spec| spec.path(paths)),
        device: match config.device {
            ComputeDevice::Auto => DeviceChoice::Auto,
            ComputeDevice::Cpu => DeviceChoice::Cpu,
            ComputeDevice::Gpu => DeviceChoice::Gpu,
        },
        threads,
        // Files and meetings are often noisy, where the full window is better.
        window_seconds: if live { config.window_seconds } else { 30 },
    })
}

pub fn run_options(
    config: &SpeechConfig,
    model: &SpeechModel,
    vocabulary: &Vocabulary,
    timestamps: bool,
) -> RunOptions {
    let is_english = model.language.as_deref() == Some("en");
    RunOptions {
        language: model.language.clone(),
        timestamps,
        prompt: config.hint_vocabulary.then(|| vocabulary.speech_hint()).flatten(),
        latin_only: is_english || model.spec.is_some_and(|spec| spec.latin_only),
        ..RunOptions::default()
    }
}

type Listener = dyn Fn(Event) + Send + Sync;

struct Shared {
    launcher: Launcher,
    paths: Paths,
    listener: Box<Listener>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    worker: Option<Arc<Worker>>,
    /// Events of replaced workers are ignored by comparing this number.
    generation: u64,
    status: SpeechStatus,
    wanted: Option<(SpeechModel, LoadRequest)>,
    /// Before other programs on the graphics card.
    go_first: bool,
    last_used: Option<Instant>,
}

#[derive(Clone)]
pub struct SpeechService {
    shared: Arc<Shared>,
}

impl SpeechService {
    /// `listener` receives every worker event, on the worker's reader thread.
    pub fn new(launcher: Launcher, paths: Paths, listener: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self {
            shared: Arc::new(Shared {
                launcher,
                paths,
                listener: Box::new(listener),
                state: Mutex::default(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn status(&self) -> SpeechStatus {
        self.lock().status.clone()
    }

    /// The model in use or about to be used.
    pub fn model(&self) -> Option<SpeechModel> {
        self.lock().wanted.as_ref().map(|(model, _)| model.clone())
    }

    /// Apply settings. A running worker is only replaced when it has to be.
    pub fn configure(&self, config: &SpeechConfig, hardware: &Hardware) {
        let wanted = choose_model(config, &self.shared.paths, hardware).and_then(|model| {
            let request = load_request(config, &model, &self.shared.paths, hardware, true)?;
            Ok((model, request))
        });
        let go_first = config.go_first
            && hardware
                .discrete_gpu()
                .is_some_and(|gpu| bolo_platform::desktop().may_go_first(&gpu.description));
        let mut state = self.lock();
        let order_changed = std::mem::replace(&mut state.go_first, go_first) != go_first;
        match wanted {
            Ok((model, request)) => {
                let changed = state.wanted.as_ref().is_none_or(|(_, current)| {
                    order_changed
                        || current.model != request.model
                        || current.device != request.device
                        || current.threads != request.threads
                        || current.window_seconds != request.window_seconds
                        || current.voice_model != request.voice_model
                });
                state.wanted = Some((model, request));
                if changed || matches!(state.status, SpeechStatus::NotInstalled { .. }) {
                    self.replace(state, SpeechStatus::Unloaded);
                }
            }
            Err(message) => {
                state.wanted = None;
                self.replace(state, SpeechStatus::NotInstalled { message });
            }
        }
    }

    /// Stop the worker and note why. The lock is released first, because
    /// stopping waits for the process.
    fn replace(&self, mut state: MutexGuard<'_, State>, status: SpeechStatus) {
        state.generation += 1;
        state.status = status;
        let old = state.worker.take();
        drop(state);
        drop(old);
    }

    /// Have the model in memory. Returns at once; loading goes on by itself.
    pub fn prepare(&self) -> Result<(), String> {
        let mut state = self.lock();
        state.last_used = Some(Instant::now());
        if state.worker.is_some() {
            return Ok(());
        }
        let Some((model, request)) = state.wanted.clone() else {
            return Err(match &state.status {
                SpeechStatus::NotInstalled { message } | SpeechStatus::Failed { message } => message.clone(),
                _ => "Speech recognition is not set up yet.".into(),
            });
        };
        if let Some(warning) = model
            .spec
            .and_then(|spec| hardware::memory_warning(spec, hardware::available_memory()))
        {
            state.status = SpeechStatus::Failed {
                message: warning.clone(),
            };
            return Err(warning);
        }
        state.generation += 1;
        let generation = state.generation;
        let service = self.clone();
        let worker = self
            .shared
            .launcher
            .speech_worker(false, state.go_first, move |event| {
                service.receive(generation, event)
            })
            .map_err(|error| format!("The speech worker could not start: {error}"))?;
        state.status = SpeechStatus::Loading {
            model: model.name.clone(),
        };
        let worker = Arc::new(worker);
        state.worker = Some(Arc::clone(&worker));
        drop(state);
        worker
            .send(&Request::Load(request), &[])
            .map_err(|error| error.to_string())
    }

    fn receive(&self, generation: u64, event: Event) {
        let mut state = self.lock();
        if state.generation != generation {
            return;
        }
        match &event {
            Event::Loaded {
                device,
                window_seconds,
                load_ms,
                notice,
                waits_for_gpu,
                ..
            } => {
                state.status = SpeechStatus::Ready {
                    model: state
                        .wanted
                        .as_ref()
                        .map(|(model, _)| model.name.clone())
                        .unwrap_or_default(),
                    device: device.clone(),
                    window_seconds: *window_seconds,
                    load_ms: *load_ms,
                    notice: notice.clone(),
                    waits_for_gpu: *waits_for_gpu,
                };
                // This worker only works while somebody waits for it.
                if let Some(worker) = state.worker.as_ref().filter(|_| state.go_first) {
                    bolo_platform::desktop().go_first(worker.process_id, true);
                }
            }
            // Loading failed: nothing can work until the settings change.
            Event::Failed {
                id: None, message, ..
            } => {
                state.status = SpeechStatus::Failed {
                    message: message.clone(),
                };
                state.generation += 1;
                let old = state.worker.take();
                // This runs on the worker's reader thread, which must not wait
                // for the worker to end.
                std::thread::spawn(move || drop(old));
            }
            Event::Exited { .. } => {
                state.generation += 1;
                let old = state.worker.take();
                std::thread::spawn(move || drop(old));
                if !matches!(state.status, SpeechStatus::Failed { .. }) {
                    state.status = SpeechStatus::Unloaded;
                }
            }
            _ => {}
        }
        drop(state);
        (self.shared.listener)(event);
    }

    fn send(&self, request: &Request, samples: &[f32]) -> Result<(), String> {
        let worker = {
            let mut state = self.lock();
            state.last_used = Some(Instant::now());
            state.worker.clone()
        };
        worker
            .ok_or_else(|| "Speech recognition is not running.".to_owned())?
            .send(request, samples)
            .map_err(|error| error.to_string())
    }

    pub fn begin(&self, id: u64, drafts: bool, options: RunOptions) -> Result<(), String> {
        self.send(
            &Request::Begin {
                id,
                live: true,
                drafts,
                options,
                turns: Vec::new(),
            },
            &[],
        )
    }

    pub fn audio(&self, id: u64, samples: &[f32]) -> Result<(), String> {
        self.send(&Request::Audio { id }, samples)
    }

    pub fn finish(&self, id: u64) -> Result<(), String> {
        self.send(&Request::Finish { id }, &[])
    }

    pub fn cancel(&self, id: u64) {
        let _ = self.send(&Request::Cancel { id }, &[]);
    }

    /// Start over on the CPU after a GPU problem.
    pub fn restart_on_cpu(&self) -> Result<(), String> {
        let mut state = self.lock();
        if let Some((_, request)) = state.wanted.as_mut() {
            request.device = DeviceChoice::Cpu;
        }
        self.replace(state, SpeechStatus::Unloaded);
        self.prepare()
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.lock().status, SpeechStatus::Loading { .. })
    }

    /// The model is on the CPU only because the GPU was full.
    pub fn waits_for_gpu(&self) -> bool {
        matches!(
            self.lock().status,
            SpeechStatus::Ready {
                waits_for_gpu: true,
                ..
            }
        )
    }

    /// Load the model again if the GPU has room for it now. Must not be called
    /// during a dictation.
    pub fn move_to_gpu(&self, devices: &[Device]) -> bool {
        if !self.waits_for_gpu() {
            return false;
        }
        let mut state = self.lock();
        let has_room = state
            .wanted
            .as_ref()
            .is_some_and(|(_, request)| worker::choose_gpu(devices, request).is_some());
        if !has_room {
            return false;
        }
        state.generation += 1;
        state.status = SpeechStatus::Unloaded;
        let old = state.worker.take();
        drop(state);
        // It holds nothing on the GPU, so the new one need not wait for its end.
        std::thread::spawn(move || drop(old));
        self.prepare().is_ok()
    }

    /// Give the memory back.
    pub fn unload(&self) {
        let state = self.lock();
        if state.worker.is_some() {
            self.replace(state, SpeechStatus::Unloaded);
        }
    }

    pub fn unload_if_idle(&self, minutes: u32) {
        if minutes == 0 {
            return;
        }
        let idle = self
            .lock()
            .last_used
            .is_some_and(|used| used.elapsed() > Duration::from_secs(u64::from(minutes) * 60));
        if idle {
            self.unload();
        }
    }
}

/// Failures that trying again on the CPU may solve.
pub fn is_device_failure(kind: FailureKind) -> bool {
    matches!(kind, FailureKind::OutOfMemory | FailureKind::Device)
}
