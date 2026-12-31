//! Functions the pages can call.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use bolo_audio::capture::{self, InputDevice};
use bolo_audio::decode::MEDIA_EXTENSIONS;
use bolo_core::assistant::{self, Step};
use bolo_core::catalog::{self, ModelSpec};
use bolo_core::export::{self, Format};
use bolo_core::hardware::{self, Hardware, Recommendation};
use bolo_core::history::{Entry, EntryKind, Statistics, TimedText};
use bolo_core::modes::{self, Mode, ModeKind};
use bolo_core::news::{self, News};
use bolo_core::rewrite::{self, Outcome};
use bolo_core::talk::Overview;
use bolo_core::{notes, prompt, Config};
use bolo_platform::{Permission, Shortcut};
use bolo_runtime::assistant::decide;
use bolo_runtime::files::Job;
use bolo_runtime::language::{LanguageService, LanguageStatus};
use bolo_runtime::meeting::{self, Loudness, Recording};
use bolo_runtime::microphone::MicrophoneTest;
use bolo_runtime::setup::{self, Item};
use bolo_runtime::speech::SpeechStatus;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::meetings::{self, MeetingStatus};
use crate::state::{lock, AppState, Errand};
use crate::updates::{self, Answer as UpdateAnswer, UpdateStatus};
use crate::{downloads, overlay, windows};

type App<'a> = State<'a, Arc<AppState>>;
type Answer<T> = Result<T, String>;

fn sentence(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        snapshot,
        save_config,
        set_mode,
        default_mode,
        check_shortcut,
        pause_shortcuts,
        toggle_dictation,
        cancel_dictation,
        demonstrate_overlay,
        overlay_loaded,
        try_mode,
        plan_assistant,
        list_history,
        open_entry,
        rename_entry,
        rename_speaker,
        save_notes,
        recording_loudness,
        delete_entry,
        clear_history,
        statistics,
        copy_text,
        export_entry,
        reveal,
        open_data_folder,
        pick_files,
        cancel_job,
        retry_job,
        clear_jobs,
        start_meeting,
        set_meeting_title,
        mark_meeting,
        meeting_so_far,
        meeting_overviews,
        stop_meeting,
        cancel_meeting,
        resume_meeting,
        unfinished_meetings,
        rewrite_notes,
        models,
        install_models,
        cancel_install,
        remove_model,
        microphones,
        microphone_status,
        start_microphone_test,
        stop_microphone_test,
        permissions,
        open_permission,
        restart_as_administrator,
        ollama_models,
        network_report,
        update_status,
        look_for_update,
        show_update,
        reveal_update,
        answer_update,
        release_notes,
        show_news,
        close_news,
        open_release,
        window_action,
    ]
}

#[derive(Serialize)]
struct Snapshot {
    version: &'static str,
    config: Config,
    hardware: Hardware,
    speech: SpeechStatus,
    language: LanguageStatus,
    jobs: Vec<Job>,
    meeting: MeetingStatus,
    models: Vec<ModelView>,
    permissions: Vec<Permission>,
    problems: Vec<String>,
    out_of_reach: Option<String>,
    data_folder: String,
    /// What the user is called in meeting notes unless they say otherwise.
    account_name: Option<String>,
    recommendation: Recommendation,
    update: UpdateStatus,
}

#[derive(Serialize)]
struct ModelView {
    #[serde(flatten)]
    spec: &'static ModelSpec,
    /// With everything it needs.
    installed: bool,
    /// Bytes to download before it can be used.
    missing: u64,
    recommended: bool,
}

fn model_views(state: &AppState) -> Vec<ModelView> {
    let recommendation = state.hardware().recommend();
    catalog::MODELS
        .iter()
        .map(|spec| {
            let missing = setup::with_requirements(Item::Model(spec))
                .map_or(0, |items| setup::missing_bytes(&items, &state.paths));
            ModelView {
                installed: missing == 0 && spec.is_installed(&state.paths),
                missing,
                recommended: [recommendation.speech_model, recommendation.language_model].contains(&spec.id),
                spec,
            }
        })
        .collect()
}

#[tauri::command(async)]
fn snapshot(state: App) -> Snapshot {
    let hardware = state.hardware();
    Snapshot {
        version: env!("CARGO_PKG_VERSION"),
        config: state.config(),
        recommendation: hardware.recommend(),
        hardware,
        speech: state.dictation().speech().status(),
        language: state.language.status(),
        jobs: state.files.jobs(),
        meeting: state.meetings.status(),
        models: model_views(&state),
        permissions: state.desktop.permissions(),
        problems: state.problems(),
        out_of_reach: state.out_of_reach(),
        data_folder: state.paths.root().display().to_string(),
        account_name: notes::account_name(),
        update: updates::status(&state),
    }
}

#[tauri::command(async)]
fn save_config(state: App, config: Config) -> Answer<Config> {
    state.save_config(config)
}

#[tauri::command(async)]
fn set_mode(state: App, id: String) -> Answer<()> {
    state.set_mode(&id)
}

/// The original version of a built-in mode, for "Reset".
#[tauri::command]
fn default_mode(id: String) -> Option<Mode> {
    modes::built_in().into_iter().find(|mode| mode.id == id)
}

/// The normal spelling of a shortcut, or why it cannot be used.
#[tauri::command]
fn check_shortcut(text: String) -> Answer<String> {
    Shortcut::parse(&text)
        .map(|shortcut| shortcut.to_string())
        .map_err(sentence)
}

/// While the user chooses a new key, Bolo's own shortcuts must not react.
#[tauri::command(async)]
fn pause_shortcuts(state: App, paused: bool) {
    if paused {
        state.release_shortcuts();
    } else {
        state.bind_shortcuts();
    }
}

#[tauri::command]
fn toggle_dictation(state: App) {
    state.dictation().toggle();
}

#[tauri::command]
fn cancel_dictation(state: App) {
    state.dictation().cancel();
}

/// Show the chosen design of the overlay for a moment. Commands that are not
/// async run on the main thread, like everything that moves the overlay.
#[tauri::command]
fn demonstrate_overlay(state: App) {
    if !state.dictating.load(Ordering::SeqCst) {
        overlay::demonstrate(&state);
    }
}

/// The overlay's page can be told now what to show.
#[tauri::command]
fn overlay_loaded(state: App) {
    overlay::on_loaded(&state);
}

/// Run sample text through a mode that may not be saved yet.
#[tauri::command(async)]
fn try_mode(state: App, mode: Mode, text: String, context: Option<String>) -> Outcome {
    let config = state.config();
    let _hold = state.language.hold(true);
    let client = if mode.kind == ModeKind::Raw {
        Err(bolo_core::llm::LlmError::Loading)
    } else {
        state
            .language
            .prepare(prompt::preamble(&mode, &config.vocabulary, config.llm.strict));
        state.language.client(Duration::from_secs(60))
    };
    rewrite::finish(
        &text,
        context.as_deref(),
        &mode,
        &config.vocabulary,
        &config.llm,
        client.as_ref().map_err(Clone::clone),
    )
}

/// What the assistant would do about a command. Nothing is opened or written.
#[derive(Serialize)]
struct PlanView {
    summary: String,
    steps: Vec<Step>,
    /// If it was a question.
    answer: Option<String>,
    refusal: Option<String>,
    /// Bolo would show the plan and wait for the key.
    asks: bool,
    /// What it contains although nobody said it.
    doubts: Vec<String>,
}

#[tauri::command(async)]
fn plan_assistant(state: App, text: String) -> Answer<PlanView> {
    let config = state.config();
    // Behind this window is what the user would close with "close this".
    let front = state.desktop.windows().into_iter().find(|window| !window.is_bolo);
    let plan = decide(state.desktop.as_ref(), front.as_ref(), &text, || {
        let _hold = state.language.hold(true);
        state.language.prepare(assistant::preamble());
        let patience = Duration::from_secs(60);
        let client = state.language.client(patience).map_err(sentence)?;
        assistant::plan(&client, &text, patience)
    })?;
    Ok(PlanView {
        summary: assistant::describe(&plan),
        asks: assistant::asks_first(&plan, config.assistant.quick_drafts),
        steps: plan.steps,
        answer: plan.answer,
        refusal: plan.refusal,
        doubts: plan.doubts,
    })
}

#[tauri::command(async)]
fn list_history(
    state: App,
    search: String,
    kind: Option<EntryKind>,
    limit: u32,
    offset: u32,
) -> Answer<Vec<Entry>> {
    lock(&state.history)
        .list(&search, kind, limit.min(200), offset)
        .map_err(sentence)
}

#[derive(Serialize)]
struct OpenEntry {
    entry: Entry,
    segments: Vec<TimedText>,
    /// Moments the user marked, in milliseconds.
    marks: Vec<i64>,
    /// Whether the recording of a meeting is still there.
    recording: bool,
}

#[tauri::command(async)]
fn open_entry(state: App, id: i64) -> Answer<OpenEntry> {
    let history = lock(&state.history);
    let entry = history
        .get(id)
        .map_err(sentence)?
        .ok_or("That entry was deleted.")?;
    let segments = history.segments(id).map_err(sentence)?;
    let marks = history.marks(id).map_err(sentence)?;
    Ok(OpenEntry {
        recording: meeting::has_recording(&state.paths, &entry),
        entry,
        segments,
        marks,
    })
}

#[tauri::command(async)]
fn rename_entry(state: App, id: i64, title: String) -> Answer<()> {
    lock(&state.history).set_title(id, title.trim()).map_err(sentence)
}

#[tauri::command(async)]
fn rename_speaker(state: App, id: i64, from: String, to: String) -> Answer<()> {
    let to = to.trim();
    if to.is_empty() {
        return Err("A name is needed.".into());
    }
    if from == "Me" || to.eq_ignore_ascii_case("Me") {
        return Err("Me is reserved for your own microphone.".into());
    }
    lock(&state.history)
        .rename_speaker(id, &from, to)
        .map_err(sentence)
}

#[tauri::command(async)]
fn save_notes(state: App, id: i64, notes: String) -> Answer<()> {
    lock(&state.history).set_notes(id, &notes).map_err(sentence)
}

/// How loud each side of a meeting was over time. Nothing without a recording.
#[tauri::command(async)]
fn recording_loudness(state: App, id: i64) -> Answer<Option<Loudness>> {
    let entry = lock(&state.history).get(id).map_err(sentence)?;
    Ok(entry.and_then(|entry| meeting::loudness(&state.paths, &entry)))
}

/// A meeting takes its recording with it.
#[tauri::command(async)]
fn delete_entry(state: App, id: i64) -> Answer<()> {
    let history = lock(&state.history);
    let entry = history.get(id).map_err(sentence)?;
    history.delete(id).map_err(sentence)?;
    if let Some(entry) = entry {
        meeting::delete(&state.paths, &entry);
    }
    Ok(())
}

#[tauri::command(async)]
fn clear_history(state: App) -> Answer<()> {
    let history = lock(&state.history);
    let mut recordings = Vec::new();
    loop {
        let page = history
            .list("", Some(EntryKind::Meeting), 200, recordings.len() as u32)
            .map_err(sentence)?;
        if page.is_empty() {
            break;
        }
        recordings.extend(page);
    }
    history.clear().map_err(sentence)?;
    drop(history);
    for recording in recordings {
        meeting::delete(&state.paths, &recording);
    }
    Ok(())
}

#[tauri::command(async)]
fn statistics(state: App) -> Answer<Statistics> {
    lock(&state.history).statistics().map_err(sentence)
}

#[tauri::command(async)]
fn copy_text(state: App, text: String) -> Answer<()> {
    state.desktop.copy(&text).map_err(sentence)
}

/// Write a transcript to the exports folder and return the file's path.
#[tauri::command(async)]
fn export_entry(state: App, id: i64, format: String) -> Answer<String> {
    let format = Format::parse(&format).ok_or("Unknown format.")?;
    let (entry, segments) = {
        let history = lock(&state.history);
        let entry = history
            .get(id)
            .map_err(sentence)?
            .ok_or("That entry was deleted.")?;
        (entry, history.segments(id).map_err(sentence)?)
    };
    let folder = state.export_folder();
    std::fs::create_dir_all(&folder).map_err(sentence)?;
    let name: String = std::path::Path::new(&entry.title)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let name = if name.trim().is_empty() {
        "transcript"
    } else {
        name.trim()
    };
    let path = folder.join(format!("{name} {id}.{}", format.extension()));
    std::fs::write(&path, export::render(&entry, &segments, format)).map_err(sentence)?;
    Ok(path.display().to_string())
}

#[tauri::command(async)]
fn reveal(state: App, path: PathBuf) -> Answer<()> {
    if !path.exists() {
        return Err("The file is no longer there.".into());
    }
    state.desktop.reveal(&path);
    Ok(())
}

#[tauri::command(async)]
fn open_data_folder(state: App) {
    state.desktop.reveal(&state.paths.config());
}

#[tauri::command(async)]
fn pick_files(app: AppHandle, state: App) {
    let files = app
        .dialog()
        .file()
        .set_title("Choose audio or video files")
        .add_filter("Audio and video", MEDIA_EXTENSIONS)
        .add_filter("All files", &["*"])
        .blocking_pick_files()
        .unwrap_or_default();
    state
        .files
        .add(files.into_iter().filter_map(|file| file.into_path().ok()));
}

#[tauri::command]
fn cancel_job(state: App, id: u64) {
    state.files.cancel(id);
}

#[tauri::command]
fn retry_job(state: App, id: u64) {
    state.files.retry(id);
}

#[tauri::command]
fn clear_jobs(state: App) {
    state.files.clear_finished();
}

#[tauri::command(async)]
fn start_meeting(state: App, title: String) -> Answer<()> {
    meetings::start(&state, title)
}

#[tauri::command(async)]
fn set_meeting_title(state: App, title: String) -> Answer<()> {
    meetings::set_title(&state, &title)
}

/// Returns the moment that was marked, in milliseconds.
#[tauri::command(async)]
fn mark_meeting(state: App) -> Answer<i64> {
    meetings::mark(&state)
}

/// The loudest moment of both sides in every second of the meeting that is being
/// recorded.
#[tauri::command(async)]
fn meeting_so_far(state: App) -> Vec<(f32, f32)> {
    state.meetings.so_far()
}

/// Who speaks when in every meeting, by the id of its entry.
#[tauri::command(async)]
fn meeting_overviews(state: App) -> Answer<HashMap<i64, Overview>> {
    lock(&state.history).overviews().map_err(sentence)
}

#[tauri::command(async)]
fn stop_meeting(state: App) -> Answer<()> {
    meetings::stop(&state)
}

#[tauri::command]
fn cancel_meeting(state: App) {
    state.meetings.cancel();
}

#[tauri::command(async)]
fn resume_meeting(state: App, folder: PathBuf) -> Answer<()> {
    meetings::resume(&state, &folder)
}

#[tauri::command(async)]
fn unfinished_meetings(state: App) -> Vec<Recording> {
    meetings::unfinished(&state)
}

#[tauri::command(async)]
fn rewrite_notes(state: App, id: i64) -> Answer<()> {
    let segments = lock(&state.history).segments(id).map_err(sentence)?;
    meetings::write_notes(&state, id, &segments, |_| {})
}

#[tauri::command(async)]
fn models(state: App) -> Vec<ModelView> {
    model_views(&state)
}

/// Speech first, so that it can be used while the rest is still on its way.
#[tauri::command(async)]
fn install_models(state: App, ids: Vec<String>) -> Answer<()> {
    downloads::start(&state, ids)
}

#[tauri::command]
fn cancel_install(state: App) {
    state.cancel_install.store(true, Ordering::SeqCst);
}

#[tauri::command(async)]
fn remove_model(state: App, id: String) -> Answer<()> {
    let spec = catalog::find(&id).ok_or("There is no such model.")?;
    let path = spec.path(&state.paths);
    // A model that is loaded cannot be deleted.
    match spec.role {
        catalog::Role::Language => state.language.stop(),
        catalog::Role::Speech | catalog::Role::Voice => state.dictation().speech().unload(),
        catalog::Role::Speakers => {}
    }
    std::fs::remove_file(&path).map_err(|error| format!("{} could not be deleted: {error}", spec.name))?;
    let mut config = state.config();
    if config.speech.model == id {
        config.speech.model.clear();
    }
    if config.llm.model == id {
        config.llm.model.clear();
    }
    state.save_config(config).map(|_| ())
}

#[tauri::command(async)]
fn microphones() -> Answer<Vec<InputDevice>> {
    capture::microphones().map_err(sentence)
}

#[derive(Serialize)]
struct MicrophoneStatus {
    /// The input volume in the system, from 0.0 to 1.0.
    volume: f32,
    muted: bool,
}

/// How the microphone is set in the system, where the system tells.
#[tauri::command(async)]
fn microphone_status(state: App) -> Option<MicrophoneStatus> {
    let microphone = state.config().audio.microphone;
    let volume = state.desktop.input_volume(microphone.as_deref())?;
    Some(MicrophoneStatus {
        volume: volume.share,
        muted: volume.is_muted,
    })
}

/// Even a crashed webview cannot leave the meter listening indefinitely.
#[tauri::command(async)]
fn start_microphone_test(app: AppHandle, state: App, id: u64) -> Answer<()> {
    if !windows::is_main_visible(&app) {
        return Err("Open Bolo to test the microphone.".into());
    }
    let mut slot = lock(&state.microphone_test);
    if state.dictating.load(Ordering::SeqCst) || state.meetings.status().is_recording() {
        return Err("Finish recording first.".into());
    }
    if slot.is_some() {
        return Err("A microphone test is already running.".into());
    }
    *slot = Some(MicrophoneTest::start(
        id,
        &state.config().audio,
        move |loudness| {
            let _ = app.emit("microphone-test", loudness);
        },
    )?);
    drop(slot);
    let weak = Arc::downgrade(&state);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(15));
        if let Some(state) = weak.upgrade() {
            state.end_test(Some(id));
        }
    });
    Ok(())
}

#[tauri::command(async)]
fn stop_microphone_test(state: App, id: u64) {
    state.end_test(Some(id));
}

#[tauri::command(async)]
fn permissions(state: App) -> Vec<Permission> {
    state.desktop.permissions()
}

#[tauri::command(async)]
fn open_permission(state: App, id: String) {
    state.desktop.open_permission_settings(&id);
}

/// The new Bolo waits until this one is gone.
#[tauri::command(async)]
fn restart_as_administrator(app: AppHandle, state: App) -> Answer<()> {
    state.desktop.start_as_administrator().map_err(sentence)?;
    app.exit(0);
    Ok(())
}

#[tauri::command(async)]
fn ollama_models(state: App, url: String) -> Answer<Vec<String>> {
    LanguageService::list_models(&url, &state.config().network).map_err(sentence)
}

#[derive(Serialize)]
struct NetworkReport {
    /// Whether the system tells which program owns a connection.
    known: bool,
    /// The system itself stops anything that would leave this computer.
    enforced: bool,
    processes: usize,
    local: usize,
    /// Connections that leave this computer.
    outside: Vec<String>,
    /// What they are for. Empty as long as the network is closed.
    errands: Vec<Errand>,
}

/// Bolo's own connections right now, including its helper processes.
#[tauri::command(async)]
fn network_report(state: App) -> NetworkReport {
    let processes = hardware::process_tree();
    let connections = state.desktop.connections();
    let ours: Vec<_> = connections
        .iter()
        .flatten()
        .filter(|connection| processes.contains(&connection.process))
        .collect();
    let outside: Vec<String> = ours
        .iter()
        .filter(|connection| !connection.stays_on_this_computer())
        .map(|connection| {
            connection
                .remote
                .map_or_else(|| connection.local.to_string(), |remote| remote.to_string())
        })
        .collect();
    NetworkReport {
        known: connections.is_some(),
        enforced: state.network_closed.load(Ordering::SeqCst),
        processes: processes.len(),
        local: ours.len() - outside.len(),
        outside,
        errands: state.errands(),
    }
}

#[tauri::command(async)]
fn update_status(state: App) -> UpdateStatus {
    updates::status(&state)
}

#[tauri::command]
fn look_for_update(state: App) {
    updates::look_now(&state);
}

#[tauri::command(async)]
fn show_update(state: App) {
    windows::show_update(&state, true);
}

#[tauri::command(async)]
fn reveal_update(state: App) {
    windows::reveal_update(&state);
}

#[tauri::command(async)]
fn answer_update(state: App, answer: UpdateAnswer) -> Answer<()> {
    updates::answer(&state, answer)
}

/// What is new in every version, from the notes Bolo carries with it.
#[tauri::command]
fn release_notes() -> Vec<News> {
    news::all()
}

#[tauri::command(async)]
fn show_news(state: App) {
    windows::show_news(&state, true);
}

#[tauri::command(async)]
fn close_news(state: App) {
    windows::close_update(&state.app);
}

/// The page of the new version on GitHub, in the user's browser.
#[tauri::command(async)]
fn open_release(state: App) {
    if let Some(page) = updates::page(&state) {
        state.desktop.open_page(&page);
    }
}

#[tauri::command]
fn window_action(app: AppHandle, state: App, window: WebviewWindow, action: String) {
    let _ = match action.as_str() {
        "minimize" => window.minimize(),
        "maximize" if window.is_maximized().unwrap_or(false) => window.unmaximize(),
        "maximize" => window.maximize(),
        "hide" => {
            windows::hide_main(&state);
            Ok(())
        }
        "quit" => {
            app.exit(0);
            Ok(())
        }
        _ => Ok(()),
    };
}
