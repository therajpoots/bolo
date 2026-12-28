#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bar;
mod commands;
mod downloads;
mod meetings;
mod mini;
mod overlay;
mod recordings;
mod state;
mod tray;
mod updates;
mod windows;

use std::sync::Arc;

use bolo_platform::{Action, HotkeyEvent, Hotkeys, Shortcut};
use bolo_runtime::launcher;
use tauri::{Manager, RunEvent};

use state::AppState;

fn main() {
    // The same program also serves as the speech worker, and as the installer of
    // a new version.
    if launcher::run_as_helper() {
        return;
    }
    if let Some(result) = bolo_platform::package::run_as_installer() {
        std::process::exit(result);
    }
    bolo_platform::wait_for_predecessor();
    // Before the first window, so that the taskbar puts them under Bolo's entry.
    bolo_platform::start_menu::claim_app_id();
    let context = tauri::generate_context!();
    // The name comes from the single-instance plugin.
    if bolo_platform::has_privileged_twin(&format!("{}-sic", context.config().identifier)) {
        bolo_platform::show_message(
            "Bolo is already running as administrator. Its icon is in the notification area.",
        );
        return;
    }
    let has_argument = |wanted: &str| std::env::args().any(|argument| argument == wanted);
    let hidden = has_argument("--hidden") || bolo_platform::package::started_with_system();
    let is_new = has_argument(updates::UPDATED);
    let app = tauri::Builder::default()
        // Must be the first plugin: a second start only shows the window.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            windows::show_main(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol(recordings::SCHEME, recordings::serve)
        .invoke_handler(commands::handler())
        .setup(move |app| {
            let state = AppState::start(app.handle())?;
            let start_hidden = hidden || state.config().interface.start_hidden;
            app.manage(Arc::clone(&state));
            overlay::prepare(&state)?;
            if !start_hidden {
                windows::show_main(app.handle());
            }
            tray::create(app.handle(), &state)?;
            start_hotkeys(&state);
            state.watch_for_administrators();
            state.load_in_background();
            updates::finish(&state, is_new);
            downloads::renew_engines(&state);
            updates::watch(&state);
            keep_start_menu_entry();
            Ok(())
        })
        .build(context);
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            bolo_platform::show_message(&format!("Bolo could not start: {error}"));
            std::process::exit(1);
        }
    };
    app.run(|app, event| match event {
        // The last window is gone. Bolo stays: only "Quit Bolo" ends it.
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::Exit => app.state::<Arc<AppState>>().shutdown(),
        _ => {}
    });
}

/// Windows Search finds Bolo through it. Nobody waits for this.
fn keep_start_menu_entry() {
    std::thread::spawn(|| {
        if let Ok(program) = std::env::current_exe() {
            let _ = bolo_platform::start_menu::keep_entry(&program);
        }
    });
}

fn start_hotkeys(state: &Arc<AppState>) {
    let to_dictation = state.dictation().hotkey_sender();
    let weak = Arc::downgrade(state);
    let hotkeys = Hotkeys::start(move |event| match event {
        HotkeyEvent::Pressed(Action::NextMode) => {
            if let Some(state) = weak.upgrade() {
                // Settings are written to disk; keep that off the key thread.
                std::thread::spawn(move || state.next_mode());
            }
        }
        HotkeyEvent::Pressed(Action::Cancel) => {
            to_dictation(event);
            if let Some(state) = weak.upgrade() {
                overlay::dismiss(&state);
            }
        }
        other => to_dictation(other),
    });
    match hotkeys {
        Ok(hotkeys) => {
            state.set_hotkeys(hotkeys);
            state.bind_shortcuts();
        }
        Err(problem) => state.report_shortcut_problem(problem.to_string()),
    }
}

/// The key that cancels a dictation and sends the overlay away, bound only while it
/// is on the screen.
fn escape() -> Shortcut {
    Shortcut::Combination {
        modifiers: Default::default(),
        key: "Escape".into(),
    }
}
