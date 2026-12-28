//! The parts of Bolo that do not touch the screen, keyboard or microphone.

pub mod assistant;
mod calendar;
pub mod catalog;
pub mod commands;
pub mod config;
pub mod download;
pub mod export;
pub mod gguf_check;
pub mod guard;
pub mod hardware;
pub mod history;
mod language;
pub mod llm;
pub mod memory;
pub mod modes;
pub mod net;
pub mod notes;
mod numbers;
pub mod paths;
pub mod phone;
pub mod prompt;
mod repair;
pub mod rewrite;
mod socket;
pub mod talk;
#[cfg(test)]
mod testing;
pub mod update;
pub mod vocabulary;

pub use bolo_engine as engine;
pub use config::Config;
pub use paths::Paths;
