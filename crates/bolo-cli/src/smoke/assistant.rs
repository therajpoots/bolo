//! A spoken command from the key to the last step, with both models and without
//! touching the desktop: the steps are only noted.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Context, Result};
use bolo_audio::{decode, samples_to_ms};
use bolo_core::assistant::Folder;
use bolo_platform::{
    Action, AppInfo, Connection, Desktop, HotkeyEvent, InsertOptions, InstalledApp, NativeDesktop,
    Permission, Shortcut,
};
use bolo_runtime::dictation::{Stage, Update};

use super::live::Live;
use super::{check_words, Bench, Verdict};

/// Knows the apps of this computer, but only pretends to open them. Bolo's own
/// helpers run as they do in the app.
struct Rehearsal {
    real: NativeDesktop,
    front: Mutex<AppInfo>,
    steps: Mutex<Vec<String>>,
}

impl Rehearsal {
    fn new() -> Self {
        Self {
            real: bolo_platform::desktop(),
            front: Mutex::new(window("rehearsal.exe", "Rehearsal")),
            steps: Mutex::default(),
        }
    }

    fn note(&self, step: String) {
        if let Ok(mut steps) = self.steps.lock() {
            steps.push(step);
        }
    }

    fn steps(&self) -> Vec<String> {
        self.steps.lock().map(|steps| steps.clone()).unwrap_or_default()
    }
}

fn window(executable: &str, title: &str) -> AppInfo {
    AppInfo {
        executable: executable.into(),
        title: title.into(),
        ..AppInfo::default()
    }
}

impl Desktop for Rehearsal {
    fn foreground_app(&self) -> Option<AppInfo> {
        self.front.lock().ok().map(|front| front.clone())
    }

    fn insert(&self, text: &str, _options: &InsertOptions) -> bolo_platform::Result<()> {
        self.note(format!("write {text:?}"));
        Ok(())
    }

    fn selected_text(&self) -> bolo_platform::Result<Option<String>> {
        Ok(None)
    }

    fn clipboard_text(&self) -> Option<String> {
        None
    }

    fn copy(&self, text: &str) -> bolo_platform::Result<()> {
        self.note(format!("keep {text:?}"));
        Ok(())
    }

    fn installed_apps(&self) -> Vec<InstalledApp> {
        let apps = self.real.installed_apps();
        if !apps.is_empty() {
            return apps;
        }
        ["Notepad", "Calculator"]
            .map(|name| InstalledApp {
                name: name.into(),
                id: name.into(),
            })
            .to_vec()
    }

    fn close(&self, window: &AppInfo) -> bolo_platform::Result<()> {
        self.note(format!("close {}", window.title));
        Ok(())
    }

    fn launch(&self, app: &InstalledApp, _for_text: bool) -> bolo_platform::Result<()> {
        self.note(format!("open {}", app.name));
        if let Ok(mut front) = self.front.lock() {
            *front = window(&format!("{}.exe", app.name), &format!("Untitled - {}", app.name));
        }
        Ok(())
    }

    fn press(&self, shortcut: &Shortcut) -> bolo_platform::Result<()> {
        self.note(format!("press {shortcut}"));
        Ok(())
    }

    fn permissions(&self) -> Vec<Permission> {
        self.real.permissions()
    }

    fn open_permission_settings(&self, _id: &str) {}

    fn adopt(&self, process_id: u32) {
        self.real.adopt(process_id);
    }

    fn may_go_first(&self, card: &str) -> bool {
        self.real.may_go_first(card)
    }

    fn go_first(&self, process_id: u32, first: bool) {
        self.real.go_first(process_id, first);
    }

    fn graphics_memory_in_use(&self, card: &str) -> Option<u64> {
        self.real.graphics_memory_in_use(card)
    }

    fn graphics_memory_moved_off(&self, card: &str, process_id: u32) -> Option<u64> {
        self.real.graphics_memory_moved_off(card, process_id)
    }

    fn set_start_with_system(&self, _enabled: bool) -> bolo_platform::Result<()> {
        Ok(())
    }

    fn reveal(&self, _path: &Path) {}

    fn open_page(&self, address: &str) {
        self.note(format!("page {address}"));
    }

    fn open_folder(&self, folder: Folder) {
        self.note(format!("folder {}", folder.name()));
    }

    fn connections(&self) -> Option<Vec<Connection>> {
        None
    }
}

/// The bundled recording asks a question; with `--audio` it can be any command.
pub fn assistant(bench: &Bench) -> Result<Verdict> {
    let length = samples_to_ms(decode::decode_file(&bench.audio)?.len());
    let desktop = Arc::new(Rehearsal::new());
    let mut config = bench.config.clone();
    config.assistant.quick_drafts = false;
    let live = Live::start(bench, config, Arc::clone(&desktop) as Arc<dyn Desktop>)?;

    live.dictation.hotkey(HotkeyEvent::Pressed(Action::Assistant));
    std::thread::sleep(Duration::from_millis(length as u64 + 500));
    let released = Instant::now();
    live.dictation.hotkey(HotkeyEvent::Released(Action::Assistant));

    let deadline = released + Duration::from_secs(90);
    let mut question = None;
    let mut last = String::new();
    let (at, entry) = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match live
            .updates
            .recv_timeout(left)
            .context("the assistant did nothing within 90 s")?
        {
            (at, Update::Finished { entry }) => break (at, entry),
            (
                at,
                Update::Stage {
                    stage: Stage::Confirming,
                    message,
                    ..
                },
            ) => {
                let early = desktop.steps();
                ensure!(early.is_empty(), "it began before it was allowed to: {early:?}");
                question = Some((at.duration_since(released), message));
                std::thread::sleep(Duration::from_millis(300));
                // The same key says yes.
                live.dictation.hotkey(HotkeyEvent::Pressed(Action::Assistant));
                std::thread::sleep(Duration::from_millis(40));
                live.dictation.hotkey(HotkeyEvent::Released(Action::Assistant));
            }
            (_, Update::Stage { stage, message, .. }) => {
                if stage == Stage::Failed {
                    bail!("it failed: {message}");
                }
                if !message.is_empty() {
                    last = message;
                }
            }
            _ => {}
        }
    };
    let steps = desktop.steps();
    let stored = live
        .history
        .lock()
        .map_err(|_| anyhow!("history lock"))?
        .list("", None, 10, 0)?;
    live.stop();

    check_words(bench, &entry.raw_text)?;
    ensure!(stored.len() == 1, "not in the history");
    let writes = steps.iter().any(|step| step.starts_with("write"));
    ensure!(
        !writes || question.is_some(),
        "it wrote without asking: {steps:?}"
    );
    Ok(Verdict::Passed(format!(
        "heard \"{}\"{}; {} after {} ms",
        entry.raw_text,
        question.map_or(String::new(), |(waited, text)| format!(
            ", asked after {} ms: {text}",
            waited.as_millis()
        )),
        if steps.is_empty() {
            format!("did nothing: {last}")
        } else {
            steps.join(", ")
        },
        at.duration_since(released).as_millis(),
    )))
}
