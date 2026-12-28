//! New versions of Bolo: looks for them every half hour, gets them ready, and asks
//! before one is installed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bolo_core::download::DownloadError;
use bolo_core::update::{self, Packaging, Release};
use bolo_platform::package;
use serde::{Deserialize, Serialize};
use tauri::Emitter;

use crate::state::{lock, AppState, Errand};
use crate::{overlay, tray, windows};

/// The new version is started with this, so that it can say it is there.
pub const UPDATED: &str = "--updated";

/// Also how long the first look waits, so that it never slows down the start.
const TICK: Duration = Duration::from_secs(30);
const MINUTE_MS: u64 = 60 * 1_000;
/// GitHub is asked for one small file, which it may be as often as this.
const LOOK_EVERY_MS: u64 = 30 * MINUTE_MS;
/// Without internet, it is tried again sooner. So it is when the window is opened,
/// unless the last look is more recent than this.
const LOOK_AGAIN_MS: u64 = 10 * MINUTE_MS;
const DAY_MS: u64 = 24 * 60 * MINUTE_MS;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Step {
    #[default]
    Idle,
    Looking,
    /// There is nothing newer than this.
    Newest,
    Fetching {
        share: f64,
    },
    /// Downloaded and checked.
    Ready,
    Installing,
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, Default)]
struct Found {
    step: Step,
    release: Option<Release>,
    package: PathBuf,
}

#[derive(Default)]
pub struct Updates {
    found: Mutex<Found>,
    /// One look at a time.
    looking: AtomicBool,
    cancel: AtomicBool,
    /// The user asked for the window, so it may take the keyboard.
    pub is_awaited: AtomicBool,
    /// Somebody is there who would like to know.
    is_welcome: AtomicBool,
}

impl Updates {
    pub fn shutdown(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// The version that waits for an answer.
    pub fn ready(&self) -> Option<String> {
        let found = lock(&self.found);
        (found.step == Step::Ready).then(|| found.release.as_ref().map(|release| release.version.clone()))?
    }
}

#[derive(Clone, Serialize)]
pub struct UpdateStatus {
    /// Whether there are releases for this computer.
    supported: bool,
    #[serde(flatten)]
    step: Step,
    release: Option<Release>,
    looked_ms: u64,
}

pub fn status(state: &AppState) -> UpdateStatus {
    let found = lock(&state.updates.found).clone();
    UpdateStatus {
        supported: update::is_supported(),
        step: found.step,
        release: found.release,
        looked_ms: state.memory().looked_ms,
    }
}

fn change(state: &AppState, change: impl FnOnce(&mut Found)) {
    change(&mut lock(&state.updates.found));
    let _ = state.app.emit("update", status(state));
}

fn packaging() -> Packaging {
    if package::is_package() {
        Packaging::Msix
    } else {
        Packaging::Files
    }
}

/// The window was opened, which is a good moment to hear of a new version.
pub fn look_soon(state: &AppState) {
    state.updates.is_welcome.store(true, Ordering::SeqCst);
}

/// Every half hour, unless the user has switched that off.
pub fn watch(state: &Arc<AppState>) {
    if !update::is_supported() {
        return;
    }
    let weak = Arc::downgrade(state);
    std::thread::spawn(move || {
        let mut next_look_ms = 0;
        loop {
            std::thread::sleep(TICK);
            let Some(state) = weak.upgrade() else {
                return;
            };
            if !state.config().updates.automatic {
                continue;
            }
            let now = update::now_ms();
            let is_welcome = state.updates.is_welcome.swap(false, Ordering::SeqCst)
                && now >= state.memory().looked_ms + LOOK_AGAIN_MS;
            if now >= next_look_ms || is_welcome {
                let pause = if look(&state) {
                    LOOK_EVERY_MS
                } else {
                    LOOK_AGAIN_MS
                };
                next_look_ms = now + pause;
            }
            let is_wanted = state
                .updates
                .ready()
                .is_some_and(|version| state.memory().may_ask(&version, now));
            if is_wanted && state.unfinished_work().is_none() && state.desktop.may_interrupt() {
                windows::show_update(&state, false);
            }
        }
    });
}

/// The user wants to know now, whatever was answered before.
pub fn look_now(state: &Arc<AppState>) {
    let state = Arc::clone(state);
    std::thread::spawn(move || {
        look(&state);
        if state.updates.ready().is_some() {
            windows::show_update(&state, true);
        }
    });
}

/// Look for a new version and download it. Returns whether that worked.
fn look(state: &Arc<AppState>) -> bool {
    if state.updates.looking.swap(true, Ordering::SeqCst) {
        return true;
    }
    let before = lock(&state.updates.found).clone();
    let result = look_and_fetch(state);
    if let Err(problem) = &result {
        change(state, |found| {
            if before.step == Step::Ready {
                // That one is still there.
                *found = before;
            } else {
                found.step = Step::Failed {
                    message: problem.to_string(),
                };
            }
        });
    }
    state.updates.looking.store(false, Ordering::SeqCst);
    tray::refresh(state);
    result.is_ok()
}

fn look_and_fetch(state: &Arc<AppState>) -> Result<(), DownloadError> {
    let _network = state.open_network(Errand::Update);
    change(state, |found| found.step = Step::Looking);
    let release = update::look(packaging())?;
    state.remember(|memory| memory.looked_ms = update::now_ms());
    let Some(release) = release else {
        change(state, |found| {
            *found = Found {
                step: Step::Newest,
                ..Found::default()
            };
        });
        return Ok(());
    };
    change(state, |found| {
        found.release = Some(release.clone());
        found.step = Step::Fetching { share: 0.0 };
    });
    let package = update::fetch(&release, &state.paths, &state.updates.cancel, |progress| {
        let share = progress.received as f64 / progress.total.max(1) as f64;
        change(state, |found| found.step = Step::Fetching { share });
    })?;
    change(state, |found| {
        found.package = package;
        found.step = Step::Ready;
    });
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Install,
    /// Ask again tomorrow, or as soon as there is an even newer one.
    Later,
    /// Not this version.
    Skip,
}

pub fn answer(state: &Arc<AppState>, answer: Answer) -> Result<(), String> {
    match answer {
        Answer::Install => return install(state),
        Answer::Later => postpone(state),
        Answer::Skip => {
            let version = state.updates.ready();
            state.remember(|memory| memory.skipped = version);
            tray::refresh(state);
        }
    }
    windows::close_update(&state.app);
    Ok(())
}

/// Where the new version is described. Nothing but Bolo's own pages.
pub fn page(state: &AppState) -> Option<String> {
    let release = lock(&state.updates.found).release.clone()?;
    release
        .page
        .starts_with("https://github.com/therajpoots/bolo/")
        .then_some(release.page)
}

pub fn postpone(state: &AppState) {
    let version = state.updates.ready();
    state.remember(|memory| {
        memory.quiet_until_ms = update::now_ms() + DAY_MS;
        memory.postponed = version;
    });
}

/// The version to offer in the menu of the notification area.
pub fn on_offer(state: &AppState) -> Option<String> {
    let skipped = state.memory().skipped;
    state
        .updates
        .ready()
        .filter(|version| skipped.as_ref() != Some(version))
}

/// Replace this version by the one that was downloaded, and start that. Returns
/// only if it did not work.
fn install(state: &Arc<AppState>) -> Result<(), String> {
    if let Some(reason) = state.unfinished_work() {
        return Err(reason.into());
    }
    let found = lock(&state.updates.found).clone();
    if found.step != Step::Ready {
        return Err("The new version is not there yet.".into());
    }
    change(state, |found| found.step = Step::Installing);
    let mut arguments = vec![UPDATED];
    if !windows::is_main_visible(&state.app) {
        arguments.push("--hidden");
    }
    let result = replace_program(&found.package, &arguments);
    match result {
        Ok(()) => state.app.exit(0),
        Err(_) => change(state, |found| found.step = Step::Ready),
    }
    result
}

fn replace_program(new: &Path, arguments: &[&str]) -> Result<(), String> {
    if package::is_package() {
        // This process is ended on the way, and the new version is started.
        return package::install(new, Some(arguments)).map_err(|problem| problem.to_string());
    }
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let folder = program.parent().ok_or("Bolo does not know its own folder.")?;
    update::replace_files(new, folder).map_err(|error| {
        format!(
            "The files in {} could not be replaced: {error}.",
            folder.display()
        )
    })?;
    bolo_platform::start_successor(arguments).map_err(|problem| problem.to_string())
}

/// Tidy up after an update, and say that it worked.
pub fn finish(state: &Arc<AppState>, is_new: bool) {
    let state = Arc::clone(state);
    std::thread::spawn(move || {
        if let Some(folder) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
            update::tidy_up(folder, &state.paths);
        }
        if is_new {
            // The bar's page has to be there first.
            std::thread::sleep(Duration::from_secs(3));
            overlay::note(
                &state,
                format!("Bolo is now version {}.", update::current()),
                Duration::from_secs(4),
            );
        }
    });
}
