//! What shows above the other windows that Bolo listens and works. The user
//! chooses Bar, Orb or Mini. On Windows Bolo draws Bar and Mini itself, without a
//! webview; only the orb is a page. Other systems show all three with the page.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bolo_core::config::{InterfaceConfig, OverlayDesign, OverlayPosition};
use bolo_platform::pane;
use bolo_runtime::dictation::{Stage, Update};
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::bar::{self, Bar};
use crate::mini::{Look, Mini, Place};
use crate::state::{lock, AppState};
use crate::windows;

const PAGE: &str = "overlay";
/// Room for the orb and its caption or the bar. Empty parts pass clicks through.
const SIZE: (f64, f64) = (460.0, 184.0);
/// The bar needs this long to leave; see overlay.css.
const LEAVE: Duration = Duration::from_millis(260);
/// The text is in place already, so it gets out of the way.
const DONE: Duration = Duration::from_millis(420);
/// A message stays this long.
const READING: Duration = Duration::from_millis(3_600);
/// As long as the assistant waits for an answer, see `CONFIRM` in dictation.rs.
const QUESTION: Duration = Duration::from_millis(25_000);
/// As long as `demonstrate` in overlay.js.
const DEMONSTRATION: Duration = Duration::from_millis(4_000);

pub struct Overlay {
    mini: Mini,
    bar: Bar,
    /// Counts what the page is told to show, so only the latest one sends it away.
    turn: AtomicU64,
    is_loaded: AtomicBool,
    /// The page is to demonstrate itself as soon as it has loaded.
    is_awaited: AtomicBool,
    on_screen: Mutex<OnScreen>,
}

/// After a change of the design, both can be there for a moment.
#[derive(Default)]
struct OnScreen {
    page: bool,
    mini: bool,
    bar: bool,
}

impl Overlay {
    pub fn new(app: &AppHandle) -> Self {
        let tell = |app: AppHandle, change: fn(&mut OnScreen, bool)| {
            move |is_shown: bool| {
                set_on_screen(&app.state::<Arc<AppState>>(), |on_screen| {
                    change(on_screen, is_shown);
                });
            }
        };
        Self {
            mini: Mini::start(tell(app.clone(), |on_screen, is_shown| on_screen.mini = is_shown)),
            bar: Bar::start(tell(app.clone(), |on_screen, is_shown| on_screen.bar = is_shown)),
            turn: AtomicU64::new(0),
            is_loaded: AtomicBool::new(false),
            is_awaited: AtomicBool::new(false),
            on_screen: Mutex::default(),
        }
    }
}

/// Escape sends the overlay away, so Bolo needs that key as long as it is there.
fn set_on_screen(state: &AppState, change: impl FnOnce(&mut OnScreen)) {
    let mut on_screen = lock(&state.overlay.on_screen);
    change(&mut on_screen);
    state.watch_escape(on_screen.page || on_screen.mini || on_screen.bar);
}

/// Whether Bolo draws the chosen design itself, without a page.
fn is_drawn(interface: &InterfaceConfig) -> bool {
    pane::IS_AVAILABLE && matches!(interface.overlay_design, OverlayDesign::Mini | OverlayDesign::Bar)
}

/// What the bar says it makes of the words.
fn mode_name(state: &AppState) -> String {
    let config = state.config();
    config
        .mode(&config.active_mode)
        .map(|mode| mode.name.clone())
        .unwrap_or_default()
}

fn place(interface: &InterfaceConfig) -> Place {
    Place {
        at_bottom: interface.overlay == OverlayPosition::Bottom,
        is_clear: interface.glass,
    }
}

/// Get the page ready, if there has to be one. It takes a moment to load, so
/// that cannot wait until somebody speaks.
pub fn prepare(state: &Arc<AppState>) -> tauri::Result<()> {
    if is_drawn(&state.interface()) || state.app.get_webview_window(PAGE).is_some() {
        return Ok(());
    }
    let window = WebviewWindowBuilder::new(&state.app, PAGE, WebviewUrl::App("overlay.html".into()))
        .title("Bolo status")
        .inner_size(SIZE.0, SIZE.1)
        .resizable(false)
        .decorations(false)
        .shadow(false)
        .transparent(true)
        // Otherwise Windows 11 fills the transparent parts with white.
        .background_color(Color(0, 0, 0, 0))
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .data_directory(windows::browser_data(state))
        .additional_browser_args(windows::BROWSER_ARGUMENTS)
        .build()?;
    #[cfg(windows)]
    if let Ok(handle) = window.hwnd() {
        bolo_platform::overlay::prepare(handle.0);
    }
    let _ = window.set_ignore_cursor_events(true);
    Ok(())
}

/// The user has chosen another design: the other one goes at once.
pub fn change_design(state: &Arc<AppState>) {
    state.overlay.mini.vanish();
    state.overlay.bar.vanish();
    if is_drawn(&state.interface()) {
        state.overlay.is_loaded.store(false, Ordering::SeqCst);
        if let Some(page) = state.app.get_webview_window(PAGE) {
            let _ = page.destroy();
        }
        set_on_screen(state, |on_screen| on_screen.page = false);
    } else {
        let _ = prepare(state);
        state.adopt_helpers();
    }
}

/// The page is there and hears what it is told.
pub fn on_loaded(state: &Arc<AppState>) {
    state.overlay.is_loaded.store(true, Ordering::SeqCst);
    if state.overlay.is_awaited.swap(false, Ordering::SeqCst) {
        demonstrate(state);
    }
}

/// Follow a dictation. Runs on its thread, so nothing here may wait for a window.
pub fn follow(state: &Arc<AppState>, update: &Update) {
    let interface = state.interface();
    if is_drawn(&interface) {
        let place = place(&interface);
        match interface.overlay_design {
            OverlayDesign::Bar => draw_bar(&state.overlay.bar, update, place, interface.live_preview),
            _ => draw(&state.overlay.mini, update, place),
        }
    } else if let Update::Stage { stage, message, .. } = update {
        // The page hears for itself what happens. It only has to be seen.
        let (owner, stage) = (Arc::clone(state), *stage);
        let reading = (!message.is_empty()).then(|| reading(message));
        let _ = state
            .app
            .run_on_main_thread(move || follow_with_page(&owner, stage, reading));
    }
}

/// How long a message stays that ends a dictation: "Nothing was heard." is read
/// sooner than what the assistant can do.
fn reading(message: &str) -> Duration {
    match message.chars().count() {
        0..=40 => READING / 2,
        length => READING + Duration::from_millis(45) * length.saturating_sub(80).min(120) as u32,
    }
}

fn draw(mini: &Mini, update: &Update, place: Place) {
    let (stage, message) = match update {
        Update::Level { level, .. } => return mini.level(*level),
        Update::Stage { stage, message, .. } => (*stage, message.as_str()),
        _ => return,
    };
    let say = |look, time| {
        if !message.is_empty() {
            mini.say(message, look, time, place);
        }
    };
    match stage {
        Stage::Starting | Stage::Recording => mini.appear(place),
        Stage::Transcribing | Stage::Rewriting => {
            mini.change(Look::Working);
            say(Look::Note, READING);
        }
        Stage::Confirming => {
            mini.change(Look::Working);
            say(Look::Note, QUESTION);
        }
        Stage::Done => {
            say(Look::Note, reading(message).max(READING));
            mini.finish(DONE);
        }
        Stage::Dismissed | Stage::Idle => {
            say(Look::Note, reading(message));
            mini.finish(Duration::ZERO);
        }
        Stage::Failed => {
            say(Look::Problem, READING * 2);
            mini.finish(Duration::ZERO);
        }
    }
}

fn draw_bar(bar: &Bar, update: &Update, place: Place, live_preview: bool) {
    let (stage, mode, message) = match update {
        Update::Level {
            level,
            seconds,
            boost,
        } => return bar.level(*level, *seconds, *boost),
        Update::Preview { text } if live_preview => return bar.hear(text),
        Update::Stage {
            stage, mode, message, ..
        } => (*stage, mode, message.as_str()),
        _ => return,
    };
    let say = |look, time| {
        if !message.is_empty() {
            bar.say(message, look, time, place);
        }
    };
    match stage {
        Stage::Starting | Stage::Recording => bar.appear(place, mode),
        Stage::Transcribing | Stage::Rewriting => {
            bar.change(bar::Look::Working);
            say(bar::Look::Note, READING);
        }
        Stage::Confirming => {
            bar.change(bar::Look::Working);
            say(bar::Look::Question, QUESTION);
        }
        Stage::Done => {
            if message.is_empty() {
                bar.change(bar::Look::Done);
            }
            say(bar::Look::Note, reading(message).max(READING));
            bar.finish(DONE);
        }
        Stage::Dismissed | Stage::Idle => {
            say(bar::Look::Note, reading(message));
            bar.finish(Duration::ZERO);
        }
        Stage::Failed => {
            say(bar::Look::Problem, READING * 2);
            bar.finish(Duration::ZERO);
        }
    }
}

/// Runs on the main thread, like everything that shows or hides the page.
/// `reading` is how long its message stays, if there is one.
fn follow_with_page(state: &AppState, stage: Stage, reading: Option<Duration>) {
    state.overlay.turn.fetch_add(1, Ordering::SeqCst);
    match stage {
        Stage::Starting | Stage::Recording | Stage::Confirming => show(state),
        Stage::Transcribing | Stage::Rewriting => {}
        Stage::Done => hide_after(state, reading.map_or(DONE, |time| time.max(READING))),
        Stage::Dismissed => hide_after(state, reading.unwrap_or_default()),
        Stage::Failed => {
            show(state);
            hide_after(state, READING * 2);
        }
        Stage::Idle => hide_after(state, Duration::ZERO),
    }
}

/// A few words without a dictation.
pub fn note(state: &Arc<AppState>, text: String, time: Duration) {
    let interface = state.interface();
    if is_drawn(&interface) {
        let place = place(&interface);
        match interface.overlay_design {
            OverlayDesign::Bar => state.overlay.bar.say(&text, bar::Look::Note, time, place),
            _ => state.overlay.mini.say(&text, Look::Note, time, place),
        }
        return;
    }
    let owner = Arc::clone(state);
    let _ = state.app.run_on_main_thread(move || {
        owner.overlay.turn.fetch_add(1, Ordering::SeqCst);
        let _ = owner.app.emit_to(PAGE, "note", text);
        show(&owner);
        // Somebody who speaks wants to see that Bolo still listens.
        if !owner.dictating.load(Ordering::SeqCst) {
            hide_after(&owner, time);
        }
    });
}

/// What the chosen design looks like at work, for the settings.
pub fn demonstrate(state: &AppState) {
    let interface = state.interface();
    if is_drawn(&interface) {
        let place = place(&interface);
        match interface.overlay_design {
            OverlayDesign::Bar => state.overlay.bar.demonstrate(place, &mode_name(state)),
            _ => state.overlay.mini.demonstrate(place),
        }
    } else if state.overlay.is_loaded.load(Ordering::SeqCst) {
        state.overlay.turn.fetch_add(1, Ordering::SeqCst);
        let _ = state.app.emit_to(PAGE, "demonstrate", ());
        show(state);
        hide_after(state, DEMONSTRATION);
    } else {
        state.overlay.is_awaited.store(true, Ordering::SeqCst);
    }
}

/// Escape was pressed: gone, whatever it shows.
pub fn dismiss(state: &Arc<AppState>) {
    state.overlay.mini.vanish();
    state.overlay.bar.vanish();
    let owner = Arc::clone(state);
    let _ = state.app.run_on_main_thread(move || {
        owner.overlay.turn.fetch_add(1, Ordering::SeqCst);
        hide_after(&owner, Duration::ZERO);
    });
}

fn show(state: &AppState) {
    let Some(page) = state.app.get_webview_window(PAGE) else {
        return;
    };
    set_on_screen(state, |on_screen| on_screen.page = true);
    move_into_place(&page, state);
    #[cfg(windows)]
    if let Ok(handle) = page.hwnd() {
        bolo_platform::overlay::show(handle.0);
    }
    #[cfg(not(windows))]
    let _ = page.show();
}

fn hide_after(state: &AppState, delay: Duration) {
    let turn = state.overlay.turn.load(Ordering::SeqCst);
    let app = state.app.clone();
    std::thread::spawn(move || {
        let state = Arc::clone(&app.state::<Arc<AppState>>());
        let is_latest = move || state.overlay.turn.load(Ordering::SeqCst) == turn;
        std::thread::sleep(delay);
        if !is_latest() {
            return;
        }
        let _ = app.emit_to(PAGE, "leave", ());
        std::thread::sleep(LEAVE);
        let owner = app.clone();
        // It is shown on the main thread too, so nothing can come in between.
        let _ = app.run_on_main_thread(move || {
            if is_latest() {
                hide(&owner);
            }
        });
    });
}

fn hide(app: &AppHandle) {
    if let Some(page) = app.get_webview_window(PAGE) {
        #[cfg(windows)]
        if let Ok(handle) = page.hwnd() {
            bolo_platform::overlay::hide(handle.0);
        }
        #[cfg(not(windows))]
        let _ = page.hide();
    }
    set_on_screen(&app.state::<Arc<AppState>>(), |on_screen| on_screen.page = false);
}

/// The middle of the top edge, right below a laptop's camera, on the screen the
/// user is working on. Or the middle of the bottom edge.
fn move_into_place(page: &WebviewWindow, state: &AppState) {
    let (Some(monitor), Ok(size)) = (windows::current_monitor(page, state), page.outer_size()) else {
        return;
    };
    // Without the taskbar, wherever that is.
    let area = monitor.work_area();
    let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
    let y = match state.interface().overlay {
        OverlayPosition::Top => area.position.y,
        OverlayPosition::Bottom => area.position.y + area.size.height as i32 - size.height as i32,
    };
    let _ = page.set_position(PhysicalPosition::new(x, y));
}
