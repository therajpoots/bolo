//! Notification area icon.

use std::sync::Arc;

use bolo_core::config::HotkeyBehavior;
use bolo_core::Config;
use bolo_platform::Shortcut;
use bolo_runtime::dictation::Stage;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::state::AppState;
use crate::{updates, windows};

const ID: &str = "bolo";
const MODE: &str = "mode:";

pub fn create(app: &AppHandle, state: &Arc<AppState>) -> tauri::Result<()> {
    let config = state.config();
    let mut builder = TrayIconBuilder::with_id(ID)
        .menu(&menu(app, &config, None)?)
        .show_menu_on_left_click(false)
        .tooltip(tooltip(&config))
        .on_menu_event(|app, event| {
            let state = app.state::<Arc<AppState>>();
            match event.id().as_ref() {
                "update" => {
                    // A window cannot be made while a menu is being handled.
                    let state = Arc::clone(&state);
                    std::thread::spawn(move || windows::show_update(&state, true));
                }
                "news" => {
                    let state = Arc::clone(&state);
                    std::thread::spawn(move || windows::show_news(&state, true));
                }
                "dictate" => state.dictation().toggle(),
                "open" => windows::show_main(app),
                "quit" => app.exit(0),
                other => {
                    if let Some(mode) = other.strip_prefix(MODE) {
                        let _ = state.set_mode(mode);
                    }
                }
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                windows::show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn tooltip(config: &Config) -> String {
    let verb = match config.hotkeys.behavior {
        HotkeyBehavior::Toggle => "press",
        _ => "hold",
    };
    let key = Shortcut::parse(&config.hotkeys.dictate).map(|shortcut| shortcut.label());
    format!(
        "Bolo: {verb} {} to speak ({})",
        key.unwrap_or_default(),
        config.mode_for_app(None).name
    )
}

/// `update` is a new version that waits to be installed.
fn menu(app: &AppHandle, config: &Config, update: Option<&str>) -> tauri::Result<Menu<tauri::Wry>> {
    let modes = Submenu::new(app, "Mode", true)?;
    for mode in &config.modes {
        modes.append(&CheckMenuItem::with_id(
            app,
            format!("{MODE}{}", mode.id),
            &mode.name,
            true,
            mode.id == config.active_mode,
            None::<&str>,
        )?)?;
    }
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("open", "Open Bolo")?,
            &item("dictate", "Start or stop dictation")?,
            &modes,
            &PredefinedMenuItem::separator(app)?,
            &item("news", "What is new")?,
            &item("quit", "Quit Bolo")?,
        ],
    )?;
    if let Some(version) = update {
        menu.prepend_items(&[
            &item("update", &format!("Install Bolo {version}…"))?,
            &PredefinedMenuItem::separator(app)?,
        ])?;
    }
    Ok(menu)
}

/// Show changed modes or shortcuts, or a new version.
pub fn refresh(state: &AppState) {
    let config = state.config();
    if let Some(tray) = state.app.tray_by_id(ID) {
        if let Ok(menu) = menu(&state.app, &config, updates::on_offer(state).as_deref()) {
            let _ = tray.set_menu(Some(menu));
        }
        let _ = tray.set_tooltip(Some(tooltip(&config)));
    }
}

pub fn show_stage(app: &AppHandle, stage: Stage) {
    if let Some(tray) = app.tray_by_id(ID) {
        let text = match stage {
            Stage::Recording => "Bolo: listening".to_owned(),
            Stage::Transcribing | Stage::Rewriting => "Bolo: writing".to_owned(),
            Stage::Confirming => "Bolo: waiting for your answer".to_owned(),
            _ => tooltip(&app.state::<Arc<AppState>>().config()),
        };
        let _ = tray.set_tooltip(Some(text));
    }
}
