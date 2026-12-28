//! Tests that put text into another window. They need the keyboard focus for a
//! few seconds and are only automated on Windows so far.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Context, Result};
use bolo_audio::{decode, samples_to_ms};
use bolo_core::config::{InsertMethod, PasteKeys};
use bolo_core::modes;
use bolo_platform::{Action, Desktop, HotkeyEvent, InsertOptions};
use bolo_runtime::dictation::{Stage, Update};

use super::live::Live;
use super::window::{OnlyTestWindow, TestWindow};
use super::{check_words, Bench, Verdict};

/// Text arrives in another window by pasting and by typing. The clipboard is put
/// back, or keeps the text if that is wanted.
pub fn insert() -> Result<Verdict> {
    let clipboard = bolo_platform::desktop().clipboard_text();
    let desktop = OnlyTestWindow(bolo_platform::desktop());
    let window = TestWindow::open()?;
    let mut details = Vec::new();
    for (name, method, text, keep_copy) in [
        (
            "paste",
            InsertMethod::Paste,
            "Kal 3 baje milte hain.\nپاکستان ✓ naïve",
            false,
        ),
        ("type", InsertMethod::Type, "Typed: salam, C++ & #42 ✓", false),
        (
            "paste and keep",
            InsertMethod::Paste,
            "Yeh clipboard par bhi hai. ",
            true,
        ),
        ("type and keep", InsertMethod::Type, "Aur yeh bhi. ", true),
    ] {
        if !window.focus() {
            return Ok(Verdict::Skipped(
                "another window kept the keyboard focus; run this test from a terminal you are using".into(),
            ));
        }
        window.clear();
        let started = Instant::now();
        desktop.insert(
            text,
            &InsertOptions {
                method,
                keys: PasteKeys::CtrlV,
                restore_clipboard: true,
                restore_delay: Duration::from_millis(900),
                keep_copy,
            },
        )?;
        let arrived = window.wait_for(text, Duration::from_secs(2));
        ensure!(
            arrived,
            "{name}: expected {text:?}, the window has {:?}",
            window.text()
        );
        details.push(format!("{name} {} ms", started.elapsed().as_millis()));
        std::thread::sleep(Duration::from_millis(1_300));
        let now = bolo_platform::desktop().clipboard_text();
        if keep_copy {
            ensure!(
                now.as_deref() == Some(text.trim_end()),
                "{name}: the clipboard has {now:?}"
            );
        } else {
            ensure!(now == clipboard, "{name}: the clipboard was not restored");
        }
    }
    // Leave no trace of the test.
    if let Some(clipboard) = clipboard {
        bolo_platform::desktop().copy(&clipboard)?;
    }
    Ok(Verdict::Passed(format!(
        "{}, clipboard restored or kept as wanted",
        details.join(", ")
    )))
}

/// The whole path: key, microphone, recognition, rewriting, insertion, history.
/// The recording stands in for the voice.
pub fn dictation(bench: &Bench) -> Result<Verdict> {
    let mut config = bench.config.clone();
    config.active_mode = modes::CLEAN.into();
    let length = samples_to_ms(decode::decode_file(&bench.audio)?.len());
    let desktop: Arc<dyn Desktop> = Arc::new(OnlyTestWindow(bolo_platform::desktop()));
    let live = Live::start(bench, config, desktop)?;
    let (dictation, updates) = (&live.dictation, &live.updates);

    // Only now, to borrow the keyboard for as short as possible.
    let window = TestWindow::open()?;
    if !window.focus() {
        return Ok(Verdict::Skipped(
            "the test window could not get the keyboard focus".into(),
        ));
    }
    // A tap is not a hold: nothing may start.
    dictation.hotkey(HotkeyEvent::Pressed(Action::Dictate));
    std::thread::sleep(Duration::from_millis(60));
    dictation.hotkey(HotkeyEvent::Released(Action::Dictate));
    std::thread::sleep(Duration::from_millis(400));
    let started = updates
        .try_iter()
        .any(|(_, update)| matches!(update, Update::Stage { .. }));
    ensure!(!started, "tapping the key started a dictation");

    dictation.hotkey(HotkeyEvent::Pressed(Action::Dictate));
    std::thread::sleep(Duration::from_millis(length as u64 + 500));
    let released = Instant::now();
    dictation.hotkey(HotkeyEvent::Released(Action::Dictate));
    let mut finished = None;
    let deadline = released + Duration::from_secs(60);
    while finished.is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        match updates
            .recv_timeout(left)
            .context("nothing was inserted within 60 s")?
        {
            (at, Update::Finished { entry }) => finished = Some((at, entry)),
            (
                _,
                Update::Stage {
                    stage: stage @ (Stage::Failed | Stage::Dismissed),
                    message,
                    ..
                },
            ) => bail!("{stage:?}: {message}"),
            _ => {}
        }
    }
    let (at, entry) = finished.context("no result")?;
    ensure!(
        window.wait_for(&entry.final_text, Duration::from_secs(2)),
        "the window has {:?} instead of {:?}",
        window.text(),
        entry.final_text
    );
    std::thread::sleep(Duration::from_millis(1_300));
    let history = Arc::clone(&live.history);
    live.stop();
    check_words(bench, &entry.raw_text)?;
    let stored = history
        .lock()
        .map_err(|_| anyhow!("history lock"))?
        .list("", None, 10, 0)?;
    ensure!(
        stored.len() == 1 && stored[0].final_text == entry.final_text,
        "not in the history"
    );
    Ok(Verdict::Passed(format!(
        "heard \"{}\", inserted \"{}\" {} ms after the key was released (speech {} ms, rewriting {} ms){}",
        entry.raw_text,
        entry.final_text,
        at.duration_since(released).as_millis(),
        entry.speech_ms,
        entry.rewrite_ms,
        if entry.notice.is_empty() {
            String::new()
        } else {
            format!(" ({})", entry.notice)
        }
    )))
}
