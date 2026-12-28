//! A dictation as in daily use, with a recording for the voice and both models
//! warm.

use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{ensure, Result};
use bolo_core::config::{Config, HotkeyBehavior};
use bolo_core::history::History;
use bolo_platform::Desktop;
use bolo_runtime::dictation::{Dictation, Services, Update};
use bolo_runtime::language::{LanguageService, LanguageStatus};
use bolo_runtime::speech::SpeechStatus;

use super::Bench;

pub struct Live {
    pub dictation: Dictation,
    pub history: Arc<Mutex<History>>,
    pub updates: mpsc::Receiver<(Instant, Update)>,
    language: LanguageService,
}

impl Live {
    /// `config` is that of the user, except for what a test must not depend on.
    pub fn start(bench: &Bench, mut config: Config, desktop: Arc<dyn Desktop>) -> Result<Self> {
        config.audio.microphone = Some(format!("file:{}", bench.audio.display()));
        config.audio.sounds = false;
        config.hotkeys.behavior = HotkeyBehavior::Hold;
        config.history.enabled = true;
        config.history.keep_audio = false;
        let language = LanguageService::new(
            bench.launcher.clone(),
            bench.paths.clone(),
            Arc::clone(&desktop),
            bench.hardware.clone(),
            |_| {},
        );
        let history = Arc::new(Mutex::new(History::in_memory()?));
        let (sender, updates) = mpsc::channel();
        let sender = Mutex::new(sender);
        let dictation = Dictation::start(
            Services {
                config: Arc::new(RwLock::new(config)),
                paths: bench.paths.clone(),
                launcher: bench.launcher.clone(),
                desktop,
                language: language.clone(),
                history: Arc::clone(&history),
            },
            move |update| {
                if let Ok(sender) = sender.lock() {
                    let _ = sender.send((Instant::now(), update));
                }
            },
        );
        dictation.settings_changed(bench.hardware.clone());
        // As in daily use, both models are warm before the first sentence.
        let ready = Instant::now();
        while !matches!(dictation.speech().status(), SpeechStatus::Ready { .. })
            || matches!(
                language.status(),
                LanguageStatus::Stopped | LanguageStatus::Starting
            )
        {
            ensure!(
                ready.elapsed() < Duration::from_secs(240),
                "the models did not load"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_secs(3));
        Ok(Self {
            dictation,
            history,
            updates,
            language,
        })
    }

    pub fn stop(self) {
        self.dictation.shutdown();
        self.language.stop();
    }
}
