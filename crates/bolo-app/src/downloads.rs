//! Downloading models while the app runs.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use bolo_runtime::setup::{self, InstallProgress, Item};
use serde::Serialize;
use tauri::Emitter;

use crate::state::{AppState, Errand};

#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Event {
    Progress {
        /// The model this is for. `id` can be an engine it needs.
        wanted: String,
        #[serde(flatten)]
        file: InstallProgress,
        /// Of everything that was asked for together.
        all_received: u64,
        all_total: u64,
    },
    /// This one can be used, even if others are still on their way.
    Installed {
        id: String,
    },
    Finished,
    Failed {
        message: String,
    },
}

/// Download models with everything they need, one after the other.
pub fn start(state: &Arc<AppState>, ids: Vec<String>) -> Result<(), String> {
    let mut wanted = Vec::new();
    for id in ids {
        let item = Item::find(&id).ok_or("There is no such model for this computer.")?;
        let items = setup::with_requirements(item).map_err(|error| error.to_string())?;
        wanted.push((id, items));
    }
    if state.installing.swap(true, Ordering::SeqCst) {
        return Err("Another download is still running.".into());
    }
    state.cancel_install.store(false, Ordering::SeqCst);
    let state = Arc::clone(state);
    std::thread::spawn(move || {
        let result = run(&state, &wanted);
        state.installing.store(false, Ordering::SeqCst);
        let event = match result {
            Ok(()) => Event::Finished,
            Err(message) => Event::Failed { message },
        };
        let _ = state.app.emit("install", event);
    });
    Ok(())
}

fn run(state: &Arc<AppState>, wanted: &[(String, Vec<Item>)]) -> Result<(), String> {
    let _network = state.open_network(Errand::Models);
    // Two models can need the same engine, which is downloaded once.
    let mut everything: Vec<Item> = Vec::new();
    for item in wanted.iter().flat_map(|(_, items)| items) {
        if !everything.iter().any(|known| known.id() == item.id()) {
            everything.push(*item);
        }
    }
    let all_total = setup::missing_bytes(&everything, &state.paths);
    let mut before = 0;
    for (id, items) in wanted {
        let bytes = setup::missing_bytes(items, &state.paths);
        setup::install(items, &state.paths, &state.cancel_install, |file| {
            let event = Event::Progress {
                wanted: id.clone(),
                all_received: before + file.finished + file.received,
                all_total,
                file,
            };
            let _ = state.app.emit("install", event);
        })
        .map_err(|problem| problem.to_string())?;
        before += bytes;
        let _ = state.app.emit("install", Event::Installed { id: id.clone() });
        // A new engine shows the GPUs, and a new model can be used at once.
        state.load_in_background();
    }
    Ok(())
}

/// After an update, Bolo can need newer engines than those that came with the
/// models. Getting them is part of the update the user agreed to.
pub fn renew_engines(state: &Arc<AppState>) {
    // Models that are no longer offered could not be deleted under Models.
    bolo_core::catalog::remove_retired(&state.paths);
    let ids: Vec<String> = setup::outdated_engines(&state.paths)
        .iter()
        .map(|item| item.id().to_owned())
        .collect();
    if !ids.is_empty() {
        let _ = start(state, ids);
    }
}
