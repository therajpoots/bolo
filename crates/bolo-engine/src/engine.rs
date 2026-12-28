//! Safe wrapper over the raw engine ABI.
//!
//! Ownership is expressed with `Arc`: a session keeps its model alive and a
//! model keeps the library alive, so nothing can be freed in the wrong order.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::ffi::{self, Api};

/// Every audio buffer handed to the engine is mono `f32` at this rate.
pub const SAMPLE_RATE: u32 = 16_000;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("speech engine not found at {0}. Run the installer or open Models → Install engine.")]
    LibraryMissing(PathBuf),
    #[error("speech engine could not be loaded: {0}")]
    Library(String),
    #[error("model file not found: {0}")]
    ModelMissing(PathBuf),
    #[error("not enough memory for {0}. Pick a smaller model or quantization, or close other apps.")]
    OutOfMemory(String),
    #[error("the compute device failed during {0}. Bolo can fall back to the CPU.")]
    Device(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{action}: {message}")]
    Failed { action: String, message: String },
}

impl EngineError {
    /// Errors that a retry on the CPU can plausibly fix.
    pub fn is_device_problem(&self) -> bool {
        matches!(self, Self::Device(_) | Self::OutOfMemory(_))
    }
}

type Result<T> = std::result::Result<T, EngineError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Auto,
    Cpu,
    Vulkan,
    Cuda,
    Metal,
}

impl Backend {
    fn raw(self) -> c_int {
        match self {
            Self::Auto => ffi::BACKEND_AUTO,
            Self::Cpu => ffi::BACKEND_CPU,
            Self::Vulkan => ffi::BACKEND_VULKAN,
            Self::Cuda => ffi::BACKEND_CUDA,
            Self::Metal => ffi::BACKEND_METAL,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub index: i32,
    pub name: String,
    pub description: String,
    /// `cpu`, `vulkan`, `cuda`, `metal`…
    pub kind: String,
    pub is_gpu: bool,
    pub is_integrated: bool,
    pub memory_total: u64,
    pub memory_free: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Segment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    pub language: String,
    pub segments: Vec<Segment>,
    /// Encoder and decoder time as reported by the engine.
    pub encode_ms: f32,
    pub decode_ms: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpeakerTurn {
    pub start_ms: i64,
    pub end_ms: i64,
    pub speaker: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunOptions {
    /// ISO 639-1 code, or `None` to let the model detect it.
    pub language: Option<String>,
    /// Translate to English instead of transcribing.
    #[serde(default)]
    pub translate: bool,
    /// Ask for segment timestamps. Dictation leaves this off because it is faster.
    #[serde(default)]
    pub timestamps: bool,
    /// Spelling hints for Whisper models: names, jargon, preferred romanisation.
    #[serde(default)]
    pub prompt: Option<String>,
    /// How freely a Whisper model picks the next word. 0 takes the likeliest one.
    #[serde(default)]
    pub temperature: f32,
    /// The model writes everything in Latin letters, so any others are a mistake.
    #[serde(default)]
    pub latin_only: bool,
}

fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // SAFETY: the engine returns NUL-terminated strings that stay valid until
    // the next call on the same object; the bytes are copied immediately.
    unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
}

fn c_string(value: &str) -> CString {
    CString::new(value.replace('\0', " ")).unwrap_or_default()
}

unsafe extern "C" fn forward_log(level: c_int, message: *const c_char, _data: *mut c_void) {
    const WARN: c_int = 2;
    const ERROR: c_int = 3;
    if level == WARN || level == ERROR {
        eprintln!("[engine] {}", text(message).trim_end());
    }
}

/// The loaded engine library plus its compute backends.
pub struct Engine {
    api: Arc<Api>,
}

impl Engine {
    pub const LIBRARY_NAME: &'static str = if cfg!(windows) {
        "transcribe.dll"
    } else if cfg!(target_os = "macos") {
        "libtranscribe.dylib"
    } else {
        "libtranscribe.so"
    };

    /// Open the engine from the folder its archive was unpacked into.
    pub fn open(directory: &Path) -> Result<Self> {
        let library = directory.join(Self::LIBRARY_NAME);
        if !library.is_file() {
            return Err(EngineError::LibraryMissing(library));
        }
        let api = Arc::new(Api::open(&library).map_err(EngineError::Library)?);
        let engine = Self { api };
        // SAFETY: called once, before any model exists, as the header requires.
        unsafe { (engine.api.transcribe_log_set)(Some(forward_log), ptr::null_mut()) };
        let artifacts = c_string(&directory.to_string_lossy());
        // SAFETY: `artifacts` is a valid UTF-8 path that outlives the call.
        let status = unsafe { (engine.api.transcribe_init_backends)(artifacts.as_ptr()) };
        engine.check(status, "starting compute backends")?;
        Ok(engine)
    }

    pub fn version(&self) -> String {
        // SAFETY: returns a static string.
        text(unsafe { (self.api.transcribe_version)() })
    }

    pub fn devices(&self) -> Vec<Device> {
        // SAFETY: device handles belong to the library and live as long as it does.
        unsafe {
            let count = (self.api.transcribe_device_count)();
            (0..count)
                .filter_map(|index| {
                    let handle = (self.api.transcribe_device_get)(index);
                    let mut info: ffi::RawDeviceInfo = std::mem::zeroed();
                    (self.api.transcribe_device_info_init)(&mut info);
                    let status = (self.api.transcribe_device_get_info)(handle, &mut info);
                    (status == ffi::STATUS_OK).then(|| Device {
                        index,
                        name: text(info.name),
                        description: text(info.description),
                        kind: text(info.kind),
                        is_gpu: info.device_type == ffi::DEVICE_TYPE_GPU
                            || info.device_type == ffi::DEVICE_TYPE_IGPU,
                        is_integrated: info.device_type == ffi::DEVICE_TYPE_IGPU,
                        memory_total: info.memory_total,
                        memory_free: info.memory_free,
                    })
                })
                .collect()
        }
    }

    /// Load a GGUF model, or a whisper.cpp `.bin`, on the chosen device.
    pub fn load_model(&self, path: &Path, backend: Backend, device_index: Option<i32>) -> Result<Arc<Model>> {
        if !path.is_file() {
            return Err(EngineError::ModelMissing(path.to_path_buf()));
        }
        let path_text = c_string(&path.to_string_lossy());
        let mut raw = ptr::null_mut();
        // SAFETY: params are initialised by the library, the path outlives the
        // call and `raw` is only read when the status is OK.
        let status = unsafe {
            let mut params: ffi::ModelLoadParams = std::mem::zeroed();
            (self.api.transcribe_model_load_params_init)(&mut params);
            params.backend = backend.raw();
            if let Some(index) = device_index {
                params.device = (self.api.transcribe_device_get)(index);
            }
            (self.api.transcribe_model_load_file)(path_text.as_ptr(), &params, &mut raw)
        };
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.check(status, &format!("loading {label}"))?;
        Ok(Arc::new(Model {
            api: Arc::clone(&self.api),
            raw,
            compute: Mutex::new(()),
        }))
    }

    fn check(&self, status: ffi::Status, action: &str) -> Result<()> {
        check(&self.api, status, action)
    }
}

fn check(api: &Api, status: ffi::Status, action: &str) -> Result<()> {
    match status {
        ffi::STATUS_OK => Ok(()),
        ffi::STATUS_OUT_OF_MEMORY => Err(EngineError::OutOfMemory(action.to_owned())),
        ffi::STATUS_BACKEND => Err(EngineError::Device(action.to_owned())),
        ffi::STATUS_ABORTED => Err(EngineError::Cancelled),
        other => Err(EngineError::Failed {
            action: action.to_owned(),
            // SAFETY: returns a static string for any status value.
            message: text(unsafe { (api.transcribe_status_string)(other) }),
        }),
    }
}

pub struct Model {
    api: Arc<Api>,
    raw: *mut ffi::RawModel,
    /// The engine allows one compute call per model at a time.
    compute: Mutex<()>,
}

// SAFETY: `transcribe_model_*` functions are documented as thread-safe, and
// compute on the model is serialised by `compute`.
unsafe impl Send for Model {}
unsafe impl Sync for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: sessions hold an `Arc<Model>`, so none can still exist here.
        unsafe { (self.api.transcribe_model_free)(self.raw) };
    }
}

impl Model {
    pub fn architecture(&self) -> String {
        // SAFETY: `raw` is a live model for the lifetime of `self`.
        text(unsafe { (self.api.transcribe_model_arch_string)(self.raw) })
    }

    pub fn backend(&self) -> String {
        // SAFETY: as above.
        text(unsafe { (self.api.transcribe_model_backend)(self.raw) })
    }

    fn accepts_whisper_options(&self) -> bool {
        // SAFETY: as above.
        unsafe {
            (self.api.transcribe_model_accepts_ext_kind)(
                self.raw,
                ffi::EXT_SLOT_RUN,
                ffi::EXT_KIND_WHISPER_RUN,
            )
        }
    }

    /// The device's own name, such as "NVIDIA T1200 Laptop GPU".
    pub fn device_name(&self) -> String {
        // SAFETY: the handle belongs to the library, which `self` keeps alive.
        unsafe {
            let handle = (self.api.transcribe_model_device)(self.raw);
            let mut info: ffi::RawDeviceInfo = std::mem::zeroed();
            (self.api.transcribe_device_info_init)(&mut info);
            if (self.api.transcribe_device_get_info)(handle, &mut info) == ffi::STATUS_OK {
                text(info.description)
            } else {
                self.backend()
            }
        }
    }

    /// Whether hints and the temperature make a difference.
    pub fn is_whisper(&self) -> bool {
        self.accepts_whisper_options()
    }

    pub fn session(self: &Arc<Self>, threads: usize) -> Result<Session> {
        let mut raw = ptr::null_mut();
        // SAFETY: params are initialised by the library; the model outlives the
        // session because the session holds the `Arc`.
        let status = unsafe {
            let mut params: ffi::SessionParams = std::mem::zeroed();
            (self.api.transcribe_session_params_init)(&mut params);
            params.n_threads = threads as c_int;
            (self.api.transcribe_session_init)(self.raw, &params, &mut raw)
        };
        check(&self.api, status, "preparing the speech model")?;
        Ok(Session {
            model: Arc::clone(self),
            raw,
        })
    }

    pub fn vad(self: &Arc<Self>) -> Result<Vad> {
        let mut raw = ptr::null_mut();
        // SAFETY: as in `session`.
        let status = unsafe {
            let mut params: ffi::VadSessionParams = std::mem::zeroed();
            (self.api.transcribe_vad_session_params_init)(&mut params);
            params.n_threads = 1;
            (self.api.transcribe_vad_session_init)(self.raw, &params, &mut raw)
        };
        check(&self.api, status, "preparing voice activity detection")?;
        Ok(Vad {
            model: Arc::clone(self),
            raw,
        })
    }

    pub fn diarizer(self: &Arc<Self>, threads: usize) -> Result<Diarizer> {
        let mut raw = ptr::null_mut();
        // SAFETY: as in `session`.
        let status = unsafe {
            let mut params: ffi::DiarizeSessionParams = std::mem::zeroed();
            (self.api.transcribe_diarize_session_params_init)(&mut params);
            params.n_threads = threads as i32;
            (self.api.transcribe_diarize_session_init)(self.raw, &params, &mut raw)
        };
        check(&self.api, status, "preparing speaker detection")?;
        Ok(Diarizer {
            model: Arc::clone(self),
            raw,
        })
    }
}

unsafe extern "C" fn should_abort(data: *mut c_void) -> bool {
    // SAFETY: `data` is the `AtomicBool` borrowed for the duration of the run.
    unsafe { &*(data as *const AtomicBool) }.load(Ordering::Relaxed)
}

/// One transcription context. Not shareable between threads, but movable.
pub struct Session {
    model: Arc<Model>,
    raw: *mut ffi::RawSession,
}

// SAFETY: the header allows moving a session between threads as long as only
// one uses it at a time, which `&mut self` on every method guarantees.
unsafe impl Send for Session {}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: `raw` is live and no run is active while `self` is dropped.
        unsafe { (self.model.api.transcribe_session_free)(self.raw) };
    }
}

impl Session {
    pub fn model(&self) -> &Model {
        &self.model
    }

    pub fn run(&mut self, samples: &[f32], options: &RunOptions) -> Result<Transcript> {
        self.run_with(samples, options, &AtomicBool::new(false))
    }

    /// Transcribe, stopping early with [`EngineError::Cancelled`] once `cancel`
    /// becomes true.
    pub fn run_with(
        &mut self,
        samples: &[f32],
        options: &RunOptions,
        cancel: &AtomicBool,
    ) -> Result<Transcript> {
        let api = &self.model.api;
        let _compute = self
            .model
            .compute
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let language = options.language.as_deref().map(c_string);
        let prompt = options
            .prompt
            .as_deref()
            .filter(|prompt| !prompt.trim().is_empty())
            .map(c_string);

        // SAFETY: both structs are initialised by the library and every pointer
        // stored in them (language, prompt, whisper options) outlives the call.
        let status = unsafe {
            let mut whisper: ffi::WhisperRunExt = std::mem::zeroed();
            (api.transcribe_whisper_run_ext_init)(&mut whisper);
            // Dictation chunks stand alone. Carrying tokens over from the last
            // chunk is what makes Whisper repeat itself.
            whisper.condition_on_prev_tokens = false;
            // When the engine is not sure, it tries again on its own and picks words
            // more and more at random, up to 1.0. That is how Korean and Chinese
            // got into the middle of sentences. The worker has a better second try.
            whisper.temperature = options.temperature;
            whisper.temperature_inc = 0.0;
            if let Some(prompt) = &prompt {
                whisper.initial_prompt = prompt.as_ptr();
            }

            let mut params: ffi::RunParams = std::mem::zeroed();
            (api.transcribe_run_params_init)(&mut params);
            params.task = if options.translate {
                ffi::TASK_TRANSLATE
            } else {
                ffi::TASK_TRANSCRIBE
            };
            params.timestamps = if options.timestamps {
                ffi::TIMESTAMPS_AUTO
            } else {
                ffi::TIMESTAMPS_NONE
            };
            params.language = language
                .as_ref()
                .map_or(ptr::null(), |language| language.as_ptr());
            if self.model.accepts_whisper_options() {
                params.family = &whisper.ext;
            }
            // The flag is only borrowed, so it is unregistered before returning.
            let flag = ptr::from_ref(cancel) as *mut c_void;
            (api.transcribe_set_abort_callback)(self.raw, Some(should_abort), flag);
            let status = (api.transcribe_run)(self.raw, samples.as_ptr(), samples.len() as c_int, &params);
            (api.transcribe_set_abort_callback)(self.raw, None, ptr::null_mut());
            status
        };

        // A truncated or repetition-guarded decode still carries usable text.
        if !matches!(
            status,
            ffi::STATUS_OK | ffi::STATUS_OUTPUT_TRUNCATED | ffi::STATUS_OUTPUT_REPETITION
        ) {
            check(api, status, "transcribing")?;
        }
        Ok(self.read_result())
    }

    fn read_result(&self) -> Transcript {
        let api = &self.model.api;
        // SAFETY: result accessors are valid after a run; strings are copied out.
        unsafe {
            let segments = (0..(api.transcribe_n_segments)(self.raw))
                .filter_map(|index| {
                    let mut segment: ffi::RawSegment = std::mem::zeroed();
                    (api.transcribe_segment_init)(&mut segment);
                    let status = (api.transcribe_get_segment)(self.raw, index, &mut segment);
                    (status == ffi::STATUS_OK).then(|| Segment {
                        start_ms: segment.t0_ms,
                        end_ms: segment.t1_ms,
                        text: text(segment.text).trim().to_owned(),
                    })
                })
                .filter(|segment| !segment.text.is_empty())
                .collect();
            let mut timings: ffi::RawTimings = std::mem::zeroed();
            (api.transcribe_timings_init)(&mut timings);
            (api.transcribe_get_timings)(self.raw, &mut timings);
            Transcript {
                text: text((api.transcribe_full_text)(self.raw)).trim().to_owned(),
                language: text((api.transcribe_detected_language)(self.raw)),
                segments,
                encode_ms: timings.encode_ms,
                decode_ms: timings.decode_ms,
            }
        }
    }
}

/// Silero voice activity detection.
pub struct Vad {
    model: Arc<Model>,
    raw: *mut ffi::RawVadSession,
}

// SAFETY: same contract as `Session`.
unsafe impl Send for Vad {}

impl Drop for Vad {
    fn drop(&mut self) {
        // SAFETY: `raw` is live and unused elsewhere.
        unsafe { (self.model.api.transcribe_vad_session_free)(self.raw) };
    }
}

impl Vad {
    /// Feed the next samples of a live stream; returns the speech probability
    /// of every frame the call completed.
    pub fn feed(&mut self, samples: &[f32]) -> Result<Vec<f32>> {
        let api = &self.model.api;
        // SAFETY: the probability pointer is valid until the next call on this
        // session and `n_probs` elements long; it is copied before returning.
        unsafe {
            let status = (api.transcribe_vad_stream_feed)(self.raw, samples.as_ptr(), samples.len() as c_int);
            check(api, status, "detecting speech")?;
            let mut result: ffi::VadResult = std::mem::zeroed();
            (api.transcribe_vad_result_init)(&mut result);
            check(
                api,
                (api.transcribe_vad_get_result)(self.raw, &mut result),
                "detecting speech",
            )?;
            let probabilities = (api.transcribe_vad_probs)(self.raw);
            if probabilities.is_null() || result.n_probs <= 0 {
                return Ok(Vec::new());
            }
            Ok(std::slice::from_raw_parts(probabilities, result.n_probs as usize).to_vec())
        }
    }

    pub fn reset(&mut self) {
        // SAFETY: `raw` is live.
        unsafe { (self.model.api.transcribe_vad_stream_reset)(self.raw) };
    }

    /// Speech regions of a complete clip, as sample ranges.
    pub fn speech_regions(
        &mut self,
        samples: &[f32],
        min_silence_ms: i32,
        max_speech_ms: i32,
    ) -> Result<Vec<(usize, usize)>> {
        let api = &self.model.api;
        // SAFETY: params are initialised by the library and results are copied.
        unsafe {
            let mut params: ffi::VadParams = std::mem::zeroed();
            (api.transcribe_vad_params_init)(&mut params);
            params.min_silence_ms = min_silence_ms;
            params.max_speech_ms = max_speech_ms;
            let status =
                (api.transcribe_vad_run)(self.raw, samples.as_ptr(), samples.len() as c_int, &params);
            check(api, status, "detecting speech")?;
            let mut result: ffi::VadResult = std::mem::zeroed();
            (api.transcribe_vad_result_init)(&mut result);
            check(
                api,
                (api.transcribe_vad_get_result)(self.raw, &mut result),
                "detecting speech",
            )?;
            Ok((0..result.n_segments)
                .filter_map(|index| {
                    let mut segment: ffi::VadSegment = std::mem::zeroed();
                    (api.transcribe_vad_segment_init)(&mut segment);
                    let status = (api.transcribe_vad_get_segment)(self.raw, index, &mut segment);
                    (status == ffi::STATUS_OK).then_some((
                        segment.start_sample.max(0) as usize,
                        (segment.end_sample.max(0) as usize).min(samples.len()),
                    ))
                })
                .collect())
        }
    }
}

/// Speaker diarization ("who spoke when") for meetings.
pub struct Diarizer {
    model: Arc<Model>,
    raw: *mut ffi::RawDiarizeSession,
}

// SAFETY: same contract as `Session`.
unsafe impl Send for Diarizer {}

impl Drop for Diarizer {
    fn drop(&mut self) {
        // SAFETY: `raw` is live and unused elsewhere.
        unsafe { (self.model.api.transcribe_diarize_session_free)(self.raw) };
    }
}

impl Diarizer {
    pub fn run(&mut self, samples: &[f32]) -> Result<Vec<SpeakerTurn>> {
        let api = &self.model.api;
        // SAFETY: params are initialised by the library and results are copied.
        unsafe {
            let mut params: ffi::DiarizeParams = std::mem::zeroed();
            (api.transcribe_diarize_params_init)(&mut params);
            let status =
                (api.transcribe_diarize_run)(self.raw, samples.as_ptr(), samples.len() as c_int, &params);
            check(api, status, "detecting speakers")?;
            Ok((0..(api.transcribe_diarize_n_segments)(self.raw))
                .filter_map(|index| {
                    let mut turn: ffi::SpeakerSegment = std::mem::zeroed();
                    (api.transcribe_speaker_segment_init)(&mut turn);
                    let status = (api.transcribe_diarize_get_segment)(self.raw, index, &mut turn);
                    (status == ffi::STATUS_OK).then_some(SpeakerTurn {
                        start_ms: turn.t0_ms,
                        end_ms: turn.t1_ms,
                        speaker: turn.speaker_id,
                    })
                })
                .collect())
        }
    }
}
