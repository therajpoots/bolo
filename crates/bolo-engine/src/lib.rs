//! Local speech recognition for Bolo.
//!
//! [`engine`] is a safe wrapper over transcribe.cpp, which runs Whisper,
//! Parakeet, Qwen3-ASR and other models on the CPU, Vulkan, CUDA or Metal.
//! [`tiny`] runs Telegram's small TinyASR models, with a library built in. The
//! app never calls either directly: models run in a separate [`worker`] process,
//! so running out of memory or a driver crash cannot take the app down, and
//! unloading a model gives back all of its memory.

pub mod client;
pub mod engine;
mod ffi;
pub mod gguf;
pub mod protocol;
pub mod segmenter;
pub mod tiny;
pub mod worker;

pub use engine::{
    Backend, Device, Diarizer, Engine, EngineError, Model, RunOptions, Segment, Session, SpeakerTurn,
    Transcript, Vad, SAMPLE_RATE,
};
