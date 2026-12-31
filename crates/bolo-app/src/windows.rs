//! The main window, and the question whether to install a new version.
//!
//! Both are pages, drawn by a browser engine that needs more memory than all the
//! rest of Bolo. So a window exists only while somebody looks at it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bolo_core::config::{InterfaceConfig, Theme};
use tauri::window::Color;
use tauri::{
    AppHandle, DragDropEvent, Emitter, Manager, Monitor, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

use crate::state::{lock, AppState};
use crate::{overlay, updates};

const MAIN: &str = "main";
const UPDATE: &str = "update";
const UPDATE_SIZE: (f64, f64) = (430.0, 500.0);
/// Between that window and the edges of the screen.
const MARGIN: f64 = 14.0;
/// A closed window is kept for a moment, in case somebody wants it back.
const KEEP_CLOSED: Duration = Duration::from_secs(60);

/// WebView2 is a whole browser and contacts Microsoft by itself: safety lists,
/// experiments, component updates, and with `OneAuth` the account Windows is
/// signed in with. Bolo's pages are part of the program, so all of that is
/// switched off. These switches are not a promise from Microsoft; what would
/// still get past them is stopped by `Desktop::close_network`.
pub const BROWSER_ARGUMENTS: &str = "\
--host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE *.localhost, EXCLUDE localhost\" \
--disable-background-networking --disable-component-update --disable-domain-reliability \
--disable-sync --no-pings --no-first-run --disable-breakpad --metrics-recording-only \
--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,OptimizationHints,MediaRouter,Translate,\
msOneAuthWAM,msLazyLoadOneAuthInWebView,msLoadOneAuthInBackground,msForceOneAuthWAM \
--proxy-server=\"direct://\"";

/// Counts how often the main window was opened and closed.
static MAIN_TURN: AtomicU64 = AtomicU64::new(0);
/// Held while it is made or let go, so that this happens one after the other.
static MAIN_CHANGES: Mutex<()> = Mutex::new(());

/// All windows share one browser engine, and so its data.
pub fn browser_data(state: &AppState) -> PathBuf {
    state.paths.root().join("webview")
}

fn make_main(state: &Arc<AppState>) -> tauri::Result<WebviewWindow> {
    let interface = state.interface();
    let builder = WebviewWindowBuilder::new(&state.app, MAIN, WebviewUrl::App("index.html".into()))
        .title("Bolo")
        .inner_size(1060.0, 720.0)
        .min_inner_size(820.0, 560.0)
        .center()
        .decorations(false)
        .shadow(true)
        .visible(false)
        .theme(theme(interface.theme))
        .data_directory(browser_data(state))
        .additional_browser_args(BROWSER_ARGUMENTS);
    let main = builder.build()?;
    let weak = Arc::downgrade(state);
    let window = main.clone();
    main.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Some(state) = weak.upgrade() {
                hide_main(&state);
            }
        }
        WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => {
            let _ = window.emit("drag", true);
        }
        WindowEvent::DragDrop(DragDropEvent::Leave) => {
            let _ = window.emit("drag", false);
        }
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
            let _ = window.emit("drag", false);
            if let Some(state) = weak.upgrade() {
                state
                    .files
                    .add(paths.iter().filter(|path| path.is_file()).cloned());
                let _ = window.emit("show-page", "files");
            }
        }
        WindowEvent::ThemeChanged(_) => {
            if let Some(state) = weak.upgrade() {
                apply_appearance(&state.app, &state.interface());
            }
        }
        _ => {}
    });

    apply_appearance(&state.app, &interface);
    Ok(main)
}

fn theme(theme: Theme) -> Option<tauri::Theme> {
    match theme {
        Theme::System => None,
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
    }
}

pub fn apply_appearance(app: &AppHandle, interface: &InterfaceConfig) {
    let Some(window) = app.get_webview_window(MAIN) else {
        return;
    };
    let _ = window.set_theme(theme(interface.theme));
    let _ = window.set_background_color(Some(plain_colour(&window)));
}

/// Shown until a page has drawn itself; the same as --ground in base.css.
fn plain_colour(window: &WebviewWindow) -> Color {
    if window.theme().is_ok_and(|theme| theme == tauri::Theme::Dark) {
        Color(22, 25, 24, 255)
    } else {
        Color(255, 255, 255, 255)
    }
}

/// Bring the window to the front, and make it first if it is not there.
pub fn show_main(app: &AppHandle) {
    MAIN_TURN.fetch_add(1, Ordering::SeqCst);
    let state = Arc::clone(&app.state::<Arc<AppState>>());
    updates::look_soon(&state);
    // A window cannot be made while a click or a menu is being handled.
    std::thread::spawn(move || {
        let _turn = lock(&MAIN_CHANGES);
        let window = match state.app.get_webview_window(MAIN) {
            Some(window) => window,
            None => match make_main(&state) {
                Ok(window) => window,
                Err(problem) => {
                    bolo_platform::show_message(&format!("Bolo's window could not be opened: {problem}"));
                    return;
                }
            },
        };
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        state.adopt_helpers();
    });
}

/// Give back the memory of a window that stays closed.
fn let_go_of_main(state: &Arc<AppState>) {
    let turn = MAIN_TURN.fetch_add(1, Ordering::SeqCst) + 1;
    let state = Arc::clone(state);
    std::thread::spawn(move || loop {
        std::thread::sleep(KEEP_CLOSED);
        let _turn = lock(&MAIN_CHANGES);
        if MAIN_TURN.load(Ordering::SeqCst) != turn {
            return;
        }
        // Somebody will come back to see how that went.
        if state.unfinished_work().is_some() {
            continue;
        }
        if let Some(window) = state.app.get_webview_window(MAIN) {
            let _ = window.destroy();
            while state.app.get_webview_window(MAIN).is_some() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        return;
    });
}

/// Closing the window leaves Bolo in the notification area, where the key keeps
/// working. Only "Quit Bolo" ends it, and the first time Bolo says so.
pub fn hide_main(state: &Arc<AppState>) {
    state.stop_microphone_test();
    if let Some(window) = state.app.get_webview_window(MAIN) {
        let _ = window.hide();
    }
    let_go_of_main(state);
    if !state.memory().knows_the_tray {
        state.remember(|memory| memory.knows_the_tray = true);
        let text =
            "Bolo keeps working without its window. Its icon is next to the clock: right-click it to quit.";
        overlay::note(state, text.into(), Duration::from_secs(8));
    }
}

pub fn is_main_visible(app: &AppHandle) -> bool {
    app.get_webview_window(MAIN)
        .is_some_and(|window| window.is_visible().unwrap_or(false))
}

/// The question whether to install a new version.
const OFFER_TITLE: &str = "New version of Bolo";
/// What is new in the version that runs.
const NEWS_TITLE: &str = "What is new in Bolo";

/// Ask whether to install a new version, in the corner where Windows shows its
/// notifications. Unless the user is waiting for it, the window leaves the
/// keyboard to whatever is in front.
pub fn show_update(state: &Arc<AppState>, is_awaited: bool) {
    show_card(state, "update.html", OFFER_TITLE, is_awaited);
}

/// What is new in this version, in the same corner. Bolo has the notes with it,
/// so this needs no internet. After an update, the card says so.
pub fn show_news(state: &Arc<AppState>, is_awaited: bool) {
    let page = if is_awaited {
        "news.html"
    } else {
        "news.html?installed"
    };
    show_card(state, page, NEWS_TITLE, is_awaited);
}

/// Somebody is deciding whether to install a new version.
pub fn is_offer_open(app: &AppHandle) -> bool {
    app.get_webview_window(UPDATE)
        .is_some_and(|window| window.title().is_ok_and(|title| title == OFFER_TITLE))
}

fn show_card(state: &Arc<AppState>, page: &str, title: &str, is_awaited: bool) {
    state.updates.is_awaited.store(is_awaited, Ordering::SeqCst);
    if let Some(window) = state.app.get_webview_window(UPDATE) {
        // The other card waits until this one is closed.
        if window.title().is_ok_and(|shown| shown == title) {
            reveal_update(state);
        }
        return;
    }
    let interface = state.interface();
    let result = WebviewWindowBuilder::new(&state.app, UPDATE, WebviewUrl::App(page.into()))
        .title(title)
        .inner_size(UPDATE_SIZE.0, UPDATE_SIZE.1)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .shadow(true)
        .always_on_top(true)
        .focused(false)
        .visible(false)
        .theme(theme(interface.theme))
        .data_directory(browser_data(state))
        .additional_browser_args(BROWSER_ARGUMENTS)
        .build();
    let Ok(window) = result else {
        return;
    };
    let _ = window.set_background_color(Some(plain_colour(&window)));
    if title == OFFER_TITLE {
        let weak = Arc::downgrade(state);
        window.on_window_event(move |event| {
            // Alt+F4 is an answer too.
            if let (WindowEvent::CloseRequested { .. }, Some(state)) = (event, weak.upgrade()) {
                updates::postpone(&state);
            }
        });
    }
    if let Some(monitor) = current_monitor(&window, state) {
        let area = monitor.work_area();
        let scale = monitor.scale_factor();
        let edge = |size: f64| ((size + MARGIN) * scale).round() as i32;
        let _ = window.set_position(PhysicalPosition::new(
            area.position.x + area.size.width as i32 - edge(UPDATE_SIZE.0),
            area.position.y + area.size.height as i32 - edge(UPDATE_SIZE.1),
        ));
    }
    state.adopt_helpers();
}

/// The page asks for this when it has drawn itself, so that nobody sees an empty
/// window.
pub fn reveal_update(state: &AppState) {
    let Some(window) = state.app.get_webview_window(UPDATE) else {
        return;
    };
    #[cfg(windows)]
    if !state.updates.is_awaited.load(Ordering::SeqCst) {
        if let Ok(handle) = window.hwnd() {
            bolo_platform::overlay::show(handle.0);
        }
        return;
    }
    let _ = window.show();
    let _ = window.set_focus();
}

pub fn close_update(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(UPDATE) {
        let _ = window.destroy();
    }
}

/// The screen the user is working on.
pub fn current_monitor(window: &WebviewWindow, state: &AppState) -> Option<Monitor> {
    let app = state.desktop.foreground_app();
    let centre = app.map(|app| {
        let (left, top, width, height) = app.bounds;
        (left + width / 2, top + height / 2)
    });
    let monitors = window.available_monitors().unwrap_or_default();
    centre
        .and_then(|(x, y)| {
            monitors.into_iter().find(|monitor| {
                let (origin, size) = (monitor.position(), monitor.size());
                (origin.x..origin.x + size.width as i32).contains(&x)
                    && (origin.y..origin.y + size.height as i32).contains(&y)
            })
        })
        .or_else(|| window.primary_monitor().ok().flatten())
}
