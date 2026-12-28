//! Bolo's moving parts, shared by the desktop app and the command line.
//!
//! ```text
//!  shortcut ─▶ dictation ─▶ speech worker (live, own process)
//!                  │             │ transcript
//!                  ▼             ▼
//!              finisher ─▶ language server (own process) ─▶ focused app
//!
//!  files, meetings ─▶ speech worker (background, own process, paused while
//!                     dictating)
//!
//!  phone ─▶ ntfy or Discord ─▶ assistant ─▶ answer to the phone
//! ```

pub mod assistant;
pub mod batch;
pub mod boost;
pub mod condition;
pub mod cue;
pub mod dictation;
pub mod files;
pub mod language;
pub mod launcher;
pub mod meeting;
pub mod microphone;
pub mod phone;
pub mod setup;
pub mod speech;

pub use launcher::Launcher;
