//! The language model: Bolo's own llama.cpp server, or one the user runs.
//!
//! Dictation never waits for a server that is not there. Its state is found out
//! in the background when recording starts, so by the time there is a
//! transcript it is known whether it can be rewritten.

use std::fs::{self, File};
use std::hash::{BuildHasher, RandomState};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bolo_core::catalog::{self, Component, ModelSpec, Role};
use bolo_core::config::{ComputeDevice, LlmConfig, LlmProvider, NetworkConfig};
use bolo_core::hardware::{self, Hardware};
use bolo_core::llm::{Endpoint, LlmClient, LlmError};
use bolo_core::net::Reach;
use bolo_core::prompt::Message;
use bolo_core::Paths;
use bolo_engine::Device;
use bolo_platform::Desktop;
use serde::Serialize;

use crate::launcher::{hide_console, Launcher};

const START_TIMEOUT: Duration = Duration::from_secs(120);
/// Tokens per second. A GPU slower than this keeps part of the model in normal
/// memory, because other programs fill the card. The CPU is faster then.
const SLOWEST_GPU: u32 = 12;
/// More than this is never in normal memory while the model has its place on the
/// GPU: about 100 MB are, for exchanging data.
const MOVED_OFF: u64 = 300 << 20;
/// After moving, the model stays where it is for at least this long.
const SETTLE: Duration = Duration::from_secs(60);
/// Context for dictation plus one background task.
const CONTEXT_TOKENS: u32 = 12_288;
/// A model that only cleans up has one slot, and dictation is short. Some of
/// them keep a lot per token, which would otherwise take more memory than the model.
const CLEANUP_CONTEXT_TOKENS: u32 = 4_096;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LanguageStatus {
    Off,
    NotInstalled {
        message: String,
    },
    #[default]
    Stopped,
    Starting,
    Ready {
        model: String,
        device: String,
    },
    Unavailable {
        message: String,
    },
}

struct Server {
    process: Child,
    /// What it runs.
    model: &'static ModelSpec,
    url: String,
    api_key: String,
    started: Instant,
    on_gpu: bool,
    /// It runs on the CPU only because the GPU was full.
    waits_for_gpu: bool,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct State {
    config: LlmConfig,
    reach: Reach,
    hardware: Hardware,
    status: LanguageStatus,
    /// Why a user-run server cannot be used, for the notice on a dictation.
    problem: Option<LlmError>,
    server: Option<Server>,
    /// Background work of an older configuration is ignored.
    generation: u64,
    /// The prompt prefix the server has cached.
    warmed: Option<String>,
    warming: bool,
    last_used: Instant,
    /// How many are using the model, see [`Hold`].
    holds: u32,
    /// How many of them somebody is waiting for.
    urgent: u32,
    /// Whether urgent work goes before other programs on the GPU.
    go_first: bool,
    /// The GPU turned out to be too full. The next start uses the CPU.
    is_crowded: bool,
}

struct Shared {
    paths: Paths,
    launcher: Launcher,
    desktop: Arc<dyn Desktop>,
    on_change: Box<dyn Fn(LanguageStatus) + Send + Sync>,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Clone)]
pub struct LanguageService {
    shared: Arc<Shared>,
}

/// Keeps the model where it is while it is being used.
#[must_use]
pub struct Hold {
    service: LanguageService,
    urgent: bool,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self.service.lock();
        state.last_used = Instant::now();
        state.holds -= 1;
        if self.urgent {
            state.urgent -= 1;
            self.service.set_priority(&state);
        }
    }
}

/// The configured model, or the best one that is installed.
pub fn choose_model(
    config: &LlmConfig,
    paths: &Paths,
    hardware: &Hardware,
) -> Result<&'static ModelSpec, String> {
    if let Some(spec) = catalog::find(config.model.trim()).filter(|spec| spec.role == Role::Language) {
        return if spec.is_installed(paths) {
            Ok(spec)
        } else {
            Err(format!("{} is not downloaded yet. Get it in Models.", spec.name))
        };
    }
    let recommended = hardware.recommend().language_model;
    let mut installed: Vec<&'static ModelSpec> = catalog::MODELS
        .iter()
        .filter(|spec| spec.role == Role::Language && spec.is_installed(paths))
        .collect();
    installed.sort_by_key(|spec| spec.id != recommended);
    installed
        .first()
        .copied()
        .ok_or_else(|| "No language model is downloaded yet. Get one in Models.".into())
}

impl LanguageService {
    pub fn new(
        launcher: Launcher,
        paths: Paths,
        desktop: Arc<dyn Desktop>,
        hardware: Hardware,
        on_change: impl Fn(LanguageStatus) + Send + Sync + 'static,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                paths,
                launcher,
                desktop,
                on_change: Box::new(on_change),
                state: Mutex::new(State {
                    config: LlmConfig::default(),
                    reach: Reach::Loopback,
                    hardware,
                    status: LanguageStatus::Stopped,
                    problem: None,
                    server: None,
                    generation: 0,
                    warmed: None,
                    warming: false,
                    last_used: Instant::now(),
                    holds: 0,
                    urgent: 0,
                    go_first: false,
                    is_crowded: false,
                }),
                changed: Condvar::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn status(&self) -> LanguageStatus {
        self.lock().status.clone()
    }

    fn set_status(&self, mut state: MutexGuard<'_, State>, status: LanguageStatus) {
        let changed = state.status != status;
        state.status = status.clone();
        drop(state);
        self.shared.changed.notify_all();
        if changed {
            (self.shared.on_change)(status);
        }
    }

    /// `go_first` lets urgent work go before other programs on the GPU.
    pub fn configure(&self, config: &LlmConfig, network: &NetworkConfig, go_first: bool) {
        let reach = if network.allow_lan {
            Reach::LocalNetwork
        } else {
            Reach::Loopback
        };
        let mut state = self.lock();
        state.go_first = go_first;
        let same_server = state.config.provider == config.provider
            && state.config.model == config.model
            && state.config.device == config.device
            && state.config.ollama_url == config.ollama_url
            && state.config.ollama_model == config.ollama_model
            && state.config.llama_cpp_url == config.llama_cpp_url
            && state.reach == reach;
        state.config = config.clone();
        state.reach = reach;
        if same_server && state.generation > 0 {
            return;
        }
        state.generation += 1;
        state.warmed = None;
        state.problem = None;
        state.is_crowded = false;
        let old = state.server.take();
        let status = if config.provider == LlmProvider::Off {
            LanguageStatus::Off
        } else {
            LanguageStatus::Stopped
        };
        self.set_status(state, status);
        drop(old);
    }

    /// Get ready for a dictation in a mode whose fixed prompt is `preamble`.
    /// Returns at once.
    pub fn prepare(&self, preamble: Vec<Message>) {
        self.maintain();
        let mut state = self.lock();
        state.last_used = Instant::now();
        if state.config.provider == LlmProvider::Off || state.status == LanguageStatus::Starting {
            return;
        }
        let fingerprint = serde_json::to_string(&preamble).unwrap_or_default();
        let ready = matches!(state.status, LanguageStatus::Ready { .. });
        let own_server = state.config.provider == LlmProvider::BuiltIn;
        if ready && own_server {
            if state.warmed.as_ref() == Some(&fingerprint) || state.warming {
                return;
            }
            state.warming = true;
        }
        let generation = state.generation;
        let service = self.clone();
        // The first look at somebody else's server is worth waiting for. After
        // that, the last known state will do while it is looked at again.
        let is_unknown = state.status == LanguageStatus::Stopped;
        if is_unknown || (own_server && !ready) {
            self.set_status(state, LanguageStatus::Starting);
        } else {
            drop(state);
        }
        std::thread::spawn(move || {
            if own_server {
                if !ready {
                    service.start_server(generation);
                }
            } else {
                service.check_server(generation);
            }
            let speed = {
                // The first sentence has to wait for this.
                let _hold = service.hold(true);
                service.warm_up(generation, &preamble, fingerprint)
            };
            service.check_speed(speed, preamble);
        });
    }

    /// Move the model to the CPU if it wrote so slowly that the GPU must be too
    /// full for it. `preamble` is for the next dictation.
    pub fn check_speed(&self, tokens_per_second: Option<u32>, preamble: Vec<Message>) {
        if tokens_per_second.is_some_and(|speed| speed < SLOWEST_GPU) {
            self.leave_gpu(preamble);
        }
    }

    /// Called now and then. Other programs may have filled the GPU, and it is
    /// better to notice before the next dictation than by being slow.
    pub fn check_place(&self, preamble: impl FnOnce() -> Vec<Message>) {
        let moved_off = {
            let state = self.lock();
            match (&state.server, &state.status) {
                (Some(server), LanguageStatus::Ready { device, .. }) if server.on_gpu => self
                    .shared
                    .desktop
                    .graphics_memory_moved_off(device, server.process.id()),
                _ => None,
            }
        };
        if moved_off.is_some_and(|bytes| bytes > MOVED_OFF) {
            self.leave_gpu(preamble());
        }
    }

    fn leave_gpu(&self, preamble: Vec<Message>) {
        {
            let mut state = self.lock();
            let is_movable = state.config.device == ComputeDevice::Auto
                && state.holds == 0
                && state.server.as_ref().is_some_and(|server| server.on_gpu);
            // Without enough normal memory, slow is better than nothing.
            let has_room = choose_model(&state.config, &self.shared.paths, &state.hardware)
                .is_ok_and(|model| hardware::memory_warning(model, hardware::available_memory()).is_none());
            if !is_movable || !has_room {
                return;
            }
            state.is_crowded = true;
        }
        self.stop();
        self.prepare(preamble);
    }

    /// Use the model until the result is dropped. Meanwhile it is neither
    /// unloaded nor moved. If the work is urgent, because somebody waits for a
    /// sentence, it also goes before other programs on the GPU.
    pub fn hold(&self, urgent: bool) -> Hold {
        let mut state = self.lock();
        state.holds += 1;
        if urgent {
            state.urgent += 1;
            self.set_priority(&state);
        }
        drop(state);
        Hold {
            service: self.clone(),
            urgent,
        }
    }

    fn set_priority(&self, state: &State) {
        let (Some(server), LanguageStatus::Ready { device, .. }) = (&state.server, &state.status) else {
            return;
        };
        if server.on_gpu && state.go_first && self.shared.desktop.may_go_first(device) {
            self.shared
                .desktop
                .go_first(server.process.id(), state.urgent > 0);
        }
    }

    /// A client for the running model, waiting up to `patience` if it is just
    /// starting.
    pub fn client(&self, patience: Duration) -> Result<LlmClient, LlmError> {
        let deadline = Instant::now() + patience;
        let mut state = self.lock();
        state.last_used = Instant::now();
        while state.status == LanguageStatus::Starting {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(LlmError::Loading);
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        match &state.status {
            LanguageStatus::Ready { .. } => client_of(&state).ok_or(LlmError::Loading),
            LanguageStatus::Off => Err(LlmError::Server("rewriting is turned off".into())),
            LanguageStatus::NotInstalled { message } | LanguageStatus::Unavailable { message } => Err(state
                .problem
                .clone()
                .unwrap_or_else(|| LlmError::Server(message.clone()))),
            LanguageStatus::Stopped | LanguageStatus::Starting => Err(LlmError::Loading),
        }
    }

    /// Start the model if it is not running, and wait for it. For work that has
    /// time: if new settings or a move to the processor stop the model meanwhile,
    /// this waits for the next one.
    pub fn start(&self, patience: Duration) -> Result<LlmClient, LlmError> {
        let deadline = Instant::now() + patience;
        loop {
            self.prepare(Vec::new());
            let left = deadline.saturating_duration_since(Instant::now());
            match self.client(left) {
                Err(LlmError::Loading) if !left.is_zero() => {
                    std::thread::sleep(Duration::from_millis(200));
                }
                result => return result,
            }
        }
    }

    /// Models an Ollama server offers, for the picker in Settings.
    pub fn list_models(url: &str, network: &NetworkConfig) -> Result<Vec<String>, LlmError> {
        let reach = if network.allow_lan {
            Reach::LocalNetwork
        } else {
            Reach::Loopback
        };
        let endpoint = Endpoint::Ollama {
            url: url.to_owned(),
            model: String::new(),
        };
        LlmClient::new(endpoint, reach).list_models()
    }

    /// Find out whether a server that Bolo does not run can be used.
    fn check_server(&self, generation: u64) {
        let (client, name) = {
            let state = self.lock();
            let Some(endpoint) = endpoint(&state) else {
                return;
            };
            let name = match &endpoint {
                Endpoint::Ollama { model, .. } => model.clone(),
                Endpoint::LlamaCpp { .. } => String::new(),
            };
            (LlmClient::new(endpoint, state.reach), name)
        };
        let result = client.health();
        let mut state = self.lock();
        if state.generation != generation {
            return;
        }
        let status = match result {
            Ok(health) => {
                state.problem = None;
                LanguageStatus::Ready {
                    model: if name.is_empty() {
                        health
                            .models
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "llama.cpp".into())
                    } else {
                        name
                    },
                    device: "your server".into(),
                }
            }
            Err(error) => {
                let message = error.to_string();
                state.problem = Some(error);
                LanguageStatus::Unavailable { message }
            }
        };
        self.set_status(state, status);
    }

    /// Returns how fast the model writes.
    fn warm_up(&self, generation: u64, preamble: &[Message], fingerprint: String) -> Option<u32> {
        let client = {
            let state = self.lock();
            let ready = matches!(state.status, LanguageStatus::Ready { .. });
            let needed = !preamble.is_empty() && state.warmed.as_ref() != Some(&fingerprint);
            (ready && needed && state.generation == generation)
                .then(|| client_of(&state))
                .flatten()
        };
        let reply = client.and_then(|client| client.warm_up(preamble).ok());
        let mut state = self.lock();
        state.warming = false;
        if state.generation != generation {
            return None;
        }
        let reply = reply?;
        state.warmed = Some(fingerprint);
        reply.tokens_per_second
    }

    fn start_server(&self, generation: u64) {
        let (config, hardware, is_crowded) = {
            let state = self.lock();
            (state.config.clone(), state.hardware.clone(), state.is_crowded)
        };
        let result = self.launch(&config, &hardware, is_crowded);
        let mut state = self.lock();
        if state.generation != generation {
            // Settings changed meanwhile; `result` is dropped and its process ends.
            drop(state);
            drop(result);
            return;
        }
        let status = match result {
            Ok((server, model, device)) => {
                state.server = Some(server);
                state.problem = None;
                LanguageStatus::Ready { model, device }
            }
            Err(LaunchError::NotInstalled(message)) => LanguageStatus::NotInstalled { message },
            Err(LaunchError::Failed(message)) => LanguageStatus::Unavailable { message },
        };
        self.set_status(state, status);
        self.set_priority(&self.lock());
    }

    fn launch(
        &self,
        config: &LlmConfig,
        hardware: &Hardware,
        is_crowded: bool,
    ) -> Result<(Server, String, String), LaunchError> {
        let paths = &self.shared.paths;
        let program = catalog::engine(Component::LanguageServer)
            .and_then(|engine| engine.installed(paths))
            .ok_or_else(|| {
                LaunchError::NotInstalled(
                    "The language engine is not installed yet. Get it in Models.".into(),
                )
            })?;
        let model = choose_model(config, paths, hardware).map_err(LaunchError::NotInstalled)?;
        if let Some(warning) = hardware::memory_warning(model, hardware::available_memory()) {
            return Err(LaunchError::Failed(warning));
        }

        let mut devices = catalog::engine(Component::Speech)
            .filter(|_| config.device != ComputeDevice::Cpu && !is_crowded)
            .map(|engine| self.shared.launcher.devices(&engine.folder(paths)))
            .unwrap_or_default();
        for device in &mut devices {
            // The graphics driver promises memory that others will not give up.
            if let Some(in_use) = self.shared.desktop.graphics_memory_in_use(&device.description) {
                let free = device.memory_total.saturating_sub(in_use);
                device.memory_free = device.memory_free.min(free);
            }
        }
        let gpu = choose_gpu(&devices, model.bytes, config.device);
        let waits_for_gpu =
            is_crowded || (gpu.is_none() && is_gpu_full(&devices, model.bytes, config.device));
        let mut attempts = Vec::new();
        if let Some(gpu) = gpu {
            attempts.push(Some(gpu));
        }
        attempts.push(None);
        let mut failure = String::new();
        for device in attempts {
            match self.run_server(&program, model, device.as_ref(), hardware) {
                Ok(mut server) => {
                    server.on_gpu = device.is_some();
                    server.waits_for_gpu = waits_for_gpu;
                    let device = device.map_or_else(|| "CPU".to_owned(), |device| device.description);
                    return Ok((server, model.name.into(), device));
                }
                Err(message) => failure = message,
            }
        }
        Err(LaunchError::Failed(failure))
    }

    fn run_server(
        &self,
        program: &std::path::Path,
        model: &'static ModelSpec,
        gpu: Option<&Device>,
        hardware: &Hardware,
    ) -> Result<Server, String> {
        let logs = self.shared.paths.logs();
        let _ = fs::create_dir_all(&logs);
        let log_path = logs.join("language-server.log");
        let log = File::create(&log_path).map_err(|error| error.to_string())?;
        // The system picks a free port; the server then opens it itself.
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map_err(|error| error.to_string())?
            .port();
        let api_key = random_key();

        let (slots, context) = match model.cleanup {
            None => ("2", CONTEXT_TOKENS),
            Some(_) => ("1", CLEANUP_CONTEXT_TOKENS),
        };
        let mut command = Command::new(program);
        command
            .arg("--model")
            .arg(model.path(&self.shared.paths))
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--api-key", &api_key])
            // No downloads, no web page, no monitoring endpoint.
            .args(["--offline", "--no-ui", "--no-slots"])
            .args(["--reasoning", "off"])
            .args(["--parallel", slots, "--ctx-size", &context.to_string()])
            .args(["--cache-ram", "128"])
            .args(["--threads", &hardware.live_threads().to_string()]);
        match gpu {
            Some(device) => {
                command.args(["--gpu-layers", "99", "--fit", "off"]);
                if device.kind != "metal" {
                    // Otherwise a second copy of the model stays in memory.
                    command.args(["--load-mode", "none"]);
                    command.args(["--device", &device.name]);
                }
            }
            None => {
                command.args(["--device", "none", "--gpu-layers", "0"]);
            }
        }
        hide_console(&mut command);
        let process = command
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|error| error.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|error| format!("The language engine could not start: {error}"))?;
        self.shared.desktop.adopt(process.id());
        let mut server = Server {
            process,
            model,
            url: format!("http://127.0.0.1:{port}"),
            api_key,
            started: Instant::now(),
            on_gpu: false,
            waits_for_gpu: false,
        };

        let client = LlmClient::new(server_endpoint(&server), Reach::Loopback);
        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = server.process.try_wait() {
                return Err(explain_exit(&log_path, status.code()));
            }
            if client.health().is_ok() {
                return Ok(server);
            }
            if started.elapsed() > START_TIMEOUT {
                return Err("The language model took too long to load.".into());
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    }

    pub fn stop(&self) {
        let mut state = self.lock();
        if state.server.is_none() {
            return;
        }
        state.generation += 1;
        state.warmed = None;
        let server = state.server.take();
        self.set_status(state, LanguageStatus::Stopped);
        drop(server);
    }

    /// Called now and then: free the model when it has not been used for a
    /// while, and notice when the server has ended by itself, for example because
    /// memory ran out. The next dictation then starts a new one.
    pub fn maintain(&self) {
        let is_over = {
            let mut state = self.lock();
            let minutes = u64::from(state.config.unload_after_minutes);
            let is_idle = minutes > 0
                && state.holds == 0
                && state.last_used.elapsed() > Duration::from_secs(minutes * 60);
            let has_ended = state
                .server
                .as_mut()
                .is_some_and(|server| matches!(server.process.try_wait(), Ok(Some(_))));
            is_idle || has_ended
        };
        if is_over {
            self.stop();
        }
    }

    /// The model is on the CPU only because the GPU was full.
    pub fn waits_for_gpu(&self) -> bool {
        self.lock()
            .server
            .as_ref()
            .is_some_and(|server| server.waits_for_gpu)
    }

    /// Unload the model if the GPU has room for it now, so that the next
    /// [`Self::prepare`] loads it there. Not while it is being used.
    pub fn leave_for_gpu(&self, devices: &[Device]) -> bool {
        {
            let mut state = self.lock();
            let is_waiting = state.holds == 0
                && state
                    .server
                    .as_ref()
                    .is_some_and(|server| server.waits_for_gpu && server.started.elapsed() > SETTLE);
            let has_room = || {
                choose_model(&state.config, &self.shared.paths, &state.hardware)
                    .is_ok_and(|model| choose_gpu(devices, model.bytes, state.config.device).is_some())
            };
            if !is_waiting || !has_room() {
                return false;
            }
            state.is_crowded = false;
        }
        self.stop();
        true
    }
}

enum LaunchError {
    NotInstalled(String),
    Failed(String),
}

fn server_endpoint(server: &Server) -> Endpoint {
    Endpoint::LlamaCpp {
        url: server.url.clone(),
        api_key: Some(server.api_key.clone()),
    }
}

/// A client for the server in use, which knows the model when Bolo runs it.
fn client_of(state: &State) -> Option<LlmClient> {
    let client = LlmClient::new(endpoint(state)?, state.reach);
    Some(match (&state.config.provider, &state.server) {
        (LlmProvider::BuiltIn, Some(server)) => client.running(server.model),
        _ => client,
    })
}

fn endpoint(state: &State) -> Option<Endpoint> {
    match state.config.provider {
        LlmProvider::BuiltIn => state.server.as_ref().map(server_endpoint),
        LlmProvider::Ollama => Some(Endpoint::Ollama {
            url: state.config.ollama_url.clone(),
            model: state.config.ollama_model.clone(),
        }),
        LlmProvider::LlamaCpp => Some(Endpoint::LlamaCpp {
            url: state.config.llama_cpp_url.clone(),
            api_key: None,
        }),
        LlmProvider::Off => None,
    }
}

/// The model and what it needs to work with, in bytes.
fn gpu_memory_needed(model_bytes: u64) -> u64 {
    model_bytes + model_bytes / 10 + (200 << 20)
}

/// Whether the model would run on a GPU if other programs left some memory.
fn is_gpu_full(devices: &[Device], model_bytes: u64, choice: ComputeDevice) -> bool {
    let needed = gpu_memory_needed(model_bytes);
    choice == ComputeDevice::Auto
        && devices.iter().any(|device| {
            device.is_gpu
                && !device.is_integrated
                && device.memory_total >= needed
                && device.memory_free < needed
        })
}

/// A GPU that still has room next to the speech model.
fn choose_gpu(devices: &[Device], model_bytes: u64, choice: ComputeDevice) -> Option<Device> {
    let needed = gpu_memory_needed(model_bytes);
    devices
        .iter()
        .filter(|device| device.is_gpu && (!device.is_integrated || device.kind == "metal"))
        .filter(|device| choice == ComputeDevice::Gpu || device.memory_free >= needed)
        .max_by_key(|device| device.memory_free)
        .cloned()
}

/// Other programs on this computer cannot use the server without this key.
fn random_key() -> String {
    // `RandomState` is seeded by the operating system's random generator.
    (0..4u8)
        .map(|part| format!("{:016x}", RandomState::new().hash_one(part)))
        .collect()
}

/// Turn the end of the server's log into one sentence.
fn explain_exit(log: &std::path::Path, code: Option<i32>) -> String {
    let text = fs::read_to_string(log).unwrap_or_default().to_lowercase();
    if [
        "out of memory",
        "failed to allocate",
        "outofdevicememory",
        "bad_alloc",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
    {
        return "Not enough memory for the language model. Choose a smaller one in Models, or close other apps.".into();
    }
    if text.contains("unknown model architecture") || text.contains("failed to load model") {
        return "The language model file could not be read. Download it again in Models.".into();
    }
    format!(
        "The language engine stopped unexpectedly (code {}). Details: {}",
        code.map_or_else(|| "unknown".into(), |code| code.to_string()),
        log.display()
    )
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    fn device(name: &str, integrated: bool, free_mb: u64) -> Device {
        Device {
            index: 0,
            name: name.into(),
            description: name.into(),
            kind: "vulkan".into(),
            is_gpu: true,
            is_integrated: integrated,
            memory_total: free_mb << 20,
            memory_free: free_mb << 20,
        }
    }

    #[test]
    fn the_gpu_must_have_room() {
        let model = 1_280 << 20;
        let devices = [device("Vulkan0", true, 16_000), device("Vulkan1", false, 2_600)];
        assert_eq!(
            choose_gpu(&devices, model, ComputeDevice::Auto).unwrap().name,
            "Vulkan1"
        );
        let mut full = devices.clone();
        full[1].memory_free = 1_200 << 20;
        assert!(
            choose_gpu(&full, model, ComputeDevice::Auto).is_none(),
            "falls back to the CPU"
        );
        assert!(is_gpu_full(&full, model, ComputeDevice::Auto), "and looks again");
        assert!(!is_gpu_full(&devices, model, ComputeDevice::Auto));
        let small = [device("Vulkan0", true, 16_000), device("Vulkan1", false, 1_200)];
        assert!(!is_gpu_full(&small, model, ComputeDevice::Auto), "never fits");
        assert!(
            choose_gpu(&full, model, ComputeDevice::Gpu).is_some(),
            "unless it is demanded"
        );
    }

    /// Answers every request like a llama.cpp server with one model.
    fn serve() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let body = r#"{"data":[{"id":"my-model"}]}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    #[test]
    fn the_first_request_waits_until_the_users_own_server_was_checked() {
        let folder = std::env::temp_dir();
        let service = LanguageService::new(
            Launcher::this_program().unwrap(),
            Paths::at(&folder),
            Arc::new(bolo_platform::desktop()),
            Hardware::detect(&folder, &[]),
            |_| {},
        );
        let mut config = LlmConfig {
            provider: LlmProvider::LlamaCpp,
            llama_cpp_url: serve(),
            ..LlmConfig::default()
        };
        service.configure(&config, &NetworkConfig::default(), true);
        service.prepare(Vec::new());
        assert!(service.client(Duration::from_secs(20)).is_ok());
        assert!(matches!(service.status(), LanguageStatus::Ready { model, .. } if model == "my-model"));

        // Nobody listens on this port any more.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        config.llama_cpp_url = format!("http://127.0.0.1:{port}");
        service.configure(&config, &NetworkConfig::default(), true);
        service.prepare(Vec::new());
        assert!(matches!(
            service.client(Duration::from_secs(20)),
            Err(LlmError::Unreachable(_))
        ));
    }

    #[test]
    fn work_that_has_time_waits_through_new_settings() {
        let folder = std::env::temp_dir();
        let service = LanguageService::new(
            Launcher::this_program().unwrap(),
            Paths::at(&folder),
            Arc::new(bolo_platform::desktop()),
            Hardware::detect(&folder, &[]),
            |_| {},
        );
        // Takes the question and never answers.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut config = LlmConfig {
            provider: LlmProvider::LlamaCpp,
            llama_cpp_url: format!("http://{}", silent.local_addr().unwrap()),
            ..LlmConfig::default()
        };
        service.configure(&config, &NetworkConfig::default(), true);
        let settings = service.clone();
        let other = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            config.llama_cpp_url = serve();
            settings.configure(&config, &NetworkConfig::default(), true);
        });
        assert!(service.start(Duration::from_secs(20)).is_ok());
        assert!(matches!(service.status(), LanguageStatus::Ready { .. }));
        other.join().unwrap();
    }

    #[test]
    fn keys_are_long_and_different() {
        let (first, second) = (random_key(), random_key());
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
    }
}
