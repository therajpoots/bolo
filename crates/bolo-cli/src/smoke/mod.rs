//! `bolo-cli smoke`: tests against the real microphone, models and desktop.
//!
//! These use the same code as the app. Nothing is kept: recordings stay in
//! memory or are deleted, and the history of the test is thrown away.

mod assistant;
mod live;
#[cfg(windows)]
mod typing;
#[cfg(windows)]
mod window;

use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Context, Result};
use bolo_audio::capture::{Capture, Source};
use bolo_audio::{decode, rms, samples_to_ms};
use bolo_core::config::{Config, LlmConfig, LlmProvider, NetworkConfig};
use bolo_core::hardware::Hardware;
use bolo_core::modes;
use bolo_core::{prompt, rewrite, Paths};
use bolo_engine::protocol::Event;
use bolo_platform::{Connection, Desktop};
use bolo_runtime::language::LanguageService;
use bolo_runtime::meeting::MeetingRecorder;
use bolo_runtime::speech::{run_options, SpeechService};
use bolo_runtime::Launcher;

/// "Pakistan ko azaadi kab mili?", CC BY 4.0, see tests/audio/README.md.
const SAMPLE: &[u8] = include_bytes!("../../../../tests/audio/roman-urdu.flac");
/// Words the transcript of the sample must contain, whatever their spelling.
const EXPECTED: [&[&str]; 2] = [&["pakistan"], &["azaadi", "aazaadi", "azadi", "aazadi"]];

const ALL: [&str; 8] = [
    "mic",
    "speech",
    "fallback",
    "insert",
    "dictation",
    "assistant",
    "meeting",
    "privacy",
];

enum Verdict {
    Passed(String),
    Skipped(String),
}

struct Bench {
    paths: Paths,
    launcher: Launcher,
    config: Config,
    hardware: Hardware,
    audio: PathBuf,
    /// The words to expect are only known for the bundled sample.
    bundled: bool,
}

pub fn run(paths: &Paths, tests: &[String], audio: Option<PathBuf>) -> Result<()> {
    let launcher = Launcher::this_program()?;
    let bundled = audio.is_none();
    let sample = std::env::temp_dir().join(format!("bolo-smoke-{}.flac", std::process::id()));
    if bundled {
        std::fs::write(&sample, SAMPLE)?;
    }
    let bench = Bench {
        hardware: crate::detect(paths, &launcher),
        config: Config::load(&paths.config()).config,
        paths: paths.clone(),
        launcher,
        audio: audio.unwrap_or_else(|| sample.clone()),
        bundled,
    };
    let chosen: Vec<&str> = if tests.is_empty() {
        ALL.to_vec()
    } else {
        tests.iter().map(String::as_str).collect()
    };
    let mut failures = 0;
    for name in chosen {
        let result = match name {
            "mic" => microphone(&bench),
            "speech" => speech(&bench),
            "fallback" => fallback(&bench),
            #[cfg(windows)]
            "insert" => typing::insert(),
            #[cfg(windows)]
            "dictation" => typing::dictation(&bench),
            #[cfg(not(windows))]
            "insert" | "dictation" => Ok(Verdict::Skipped("only automated on Windows so far".into())),
            "assistant" => assistant::assistant(&bench),
            "meeting" => meeting(&bench),
            "privacy" => privacy(&bench),
            other => Err(anyhow!("no such test; choose from {}", ALL.join(", "))).context(other.to_owned()),
        };
        match result {
            Ok(Verdict::Passed(detail)) => println!("PASS  {name:<10} {detail}"),
            Ok(Verdict::Skipped(reason)) => println!("SKIP  {name:<10} {reason}"),
            Err(error) => {
                failures += 1;
                println!("FAIL  {name:<10} {error:#}");
            }
        }
    }
    let _ = std::fs::remove_file(sample);
    ensure!(failures == 0, "{failures} test(s) failed");
    Ok(())
}

/// The default microphone opens quickly and delivers audio.
fn microphone(bench: &Bench) -> Result<Verdict> {
    let (sender, blocks) = mpsc::channel();
    let started = Instant::now();
    let capture = Capture::open(
        Source::Microphone(bench.config.audio.microphone.clone()),
        move |block| {
            let _ = sender.send((Instant::now(), block.samples.to_vec()));
        },
        |_| {},
    )?;
    let opened = started.elapsed();
    let played = Instant::now();
    capture.play()?;
    std::thread::sleep(Duration::from_millis(1_200));
    capture.pause();
    let name = capture.label().to_owned();
    drop(capture);

    let blocks: Vec<(Instant, Vec<f32>)> = blocks.try_iter().collect();
    let first = blocks.first().context("the microphone delivered no audio")?.0;
    let samples: Vec<f32> = blocks.into_iter().flat_map(|(_, samples)| samples).collect();
    let duration = samples_to_ms(samples.len());
    ensure!(duration > 700, "only {duration} ms of audio arrived in 1.2 s");
    ensure!(samples.iter().all(|sample| sample.is_finite()), "damaged samples");
    let silent = samples.iter().all(|sample| *sample == 0.0);
    ensure!(
        !silent,
        "the microphone is muted or blocked: every sample is zero"
    );
    let loudness = 20.0 * rms(&samples).max(1e-6).log10();
    Ok(Verdict::Passed(format!(
        "{name}: open {} ms, first audio after {} ms, {duration} ms captured at {loudness:.0} dB{}",
        opened.as_millis(),
        first.duration_since(played).as_millis(),
        if loudness < -75.0 {
            " (almost silent; if this stays so while you speak, check the mute key)"
        } else {
            ""
        }
    )))
}

fn check_words(bench: &Bench, text: &str) -> Result<()> {
    if bench.bundled {
        let heard = text.to_lowercase();
        for spellings in EXPECTED {
            ensure!(
                spellings.iter().any(|word| heard.contains(word)),
                "\"{text}\" does not contain \"{}\"",
                spellings[0]
            );
        }
    }
    ensure!(!text.trim().is_empty(), "nothing was recognised");
    Ok(())
}

/// Live recognition: audio arrives in real time and the text is ready soon
/// after it ends.
fn speech(bench: &Bench) -> Result<Verdict> {
    let samples = decode::decode_file(&bench.audio)?;
    let (sender, events) = mpsc::channel();
    let sender = Mutex::new(sender);
    let service = SpeechService::new(bench.launcher.clone(), bench.paths.clone(), move |event| {
        if let Ok(sender) = sender.lock() {
            let _ = sender.send(event);
        }
    });
    service.configure(&bench.config.speech, &bench.hardware);
    service.prepare().map_err(|message| anyhow!(message))?;
    let device = wait_for(&events, 180, |event| match event {
        Event::Loaded { device, load_ms, .. } => Some(Ok((device, load_ms))),
        Event::Failed { message, .. } => Some(Err(anyhow!(message))),
        _ => None,
    })??;

    let model = service.model().context("no model")?;
    let options = run_options(&bench.config.speech, &model, &bench.config.vocabulary, false);
    service
        .begin(1, true, options)
        .map_err(|message| anyhow!(message))?;
    let started = Instant::now();
    for (index, block) in samples.chunks(1_600).enumerate() {
        service.audio(1, block).map_err(|message| anyhow!(message))?;
        let due = started + Duration::from_millis(100) * (index as u32 + 1);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    service.finish(1).map_err(|message| anyhow!(message))?;
    let (text, wait_ms) = wait_for(&events, 120, |event| match event {
        Event::Done { text, wait_ms, .. } => Some(Ok((text, wait_ms))),
        Event::Failed { message, .. } => Some(Err(anyhow!(message))),
        _ => None,
    })??;
    check_words(bench, &text)?;
    Ok(Verdict::Passed(format!(
        "{} on {}: \"{text}\" {wait_ms} ms after the end of {:.1} s of speech (loaded in {:.1} s)",
        model.name,
        device.0,
        samples.len() as f64 / 16_000.0,
        device.1 as f64 / 1e3
    )))
}

fn wait_for<T>(
    events: &mpsc::Receiver<Event>,
    seconds: u64,
    mut wanted: impl FnMut(Event) -> Option<T>,
) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = events
            .recv_timeout(left)
            .map_err(|_| anyhow!("no answer within {seconds} s"))?;
        if matches!(event, Event::Exited { .. }) {
            bail!("the speech worker ended unexpectedly");
        }
        if let Some(value) = wanted(event) {
            return Ok(value);
        }
    }
}

/// With Ollama not running, the words come out unchanged and without a wait.
fn fallback(bench: &Bench) -> Result<Verdict> {
    let heard = "kal subah das baje client ke sath meeting hai laptop saath le aana";
    let port = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let settings = LlmConfig {
        provider: LlmProvider::Ollama,
        ollama_url: format!("http://127.0.0.1:{port}"),
        ollama_model: "qwen3.5:2b".into(),
        ..LlmConfig::default()
    };
    let desktop: Arc<dyn Desktop> = Arc::new(bolo_platform::desktop());
    let service = LanguageService::new(
        bench.launcher.clone(),
        bench.paths.clone(),
        desktop,
        bench.hardware.clone(),
        |_| {},
    );
    service.configure(&settings, &NetworkConfig::default(), true);
    let mode = modes::built_in()
        .into_iter()
        .find(|mode| mode.id == modes::CLEAN)
        .context("no clean mode")?;
    let vocabulary = bench.config.vocabulary.clone();
    // As when recording starts; the check runs while the user speaks.
    service.prepare(prompt::preamble(&mode, &vocabulary, true));
    std::thread::sleep(Duration::from_millis(3_500));

    let started = Instant::now();
    let client = service.client(Duration::from_secs(10));
    let outcome = rewrite::finish(
        heard,
        None,
        &mode,
        &vocabulary,
        &settings,
        client.as_ref().map_err(Clone::clone),
    );
    let waited = started.elapsed();
    ensure!(outcome.text == heard, "the words changed: {}", outcome.text);
    ensure!(!outcome.rewritten, "claims to be rewritten");
    let notice = outcome.notice.context("the user is not told why")?;
    ensure!(
        waited < Duration::from_millis(300),
        "took {} ms",
        waited.as_millis()
    );
    Ok(Verdict::Passed(format!(
        "exact words after {} ms. {notice}",
        waited.as_millis()
    )))
}

/// Both sides of a call are recorded and stay in step.
fn meeting(bench: &Bench) -> Result<Verdict> {
    let folder = Paths::at(std::env::temp_dir().join(format!("bolo-smoke-meeting-{}", std::process::id())));
    let recorder =
        MeetingRecorder::start(&folder, &bench.config, "Smoke test").map_err(|message| anyhow!(message))?;
    let notice = recorder.notice.clone();
    std::thread::sleep(Duration::from_millis(2_000));
    let recording = recorder.stop().map_err(|message| anyhow!(message))?;
    let length = |path: &Option<PathBuf>| -> Option<i64> {
        let samples = decode::decode_file(path.as_ref()?).ok()?;
        Some(samples_to_ms(samples.len()))
    };
    let (mine, theirs) = (length(&recording.microphone), length(&recording.system));
    let _ = std::fs::remove_dir_all(folder.root());
    if let Some(notice) = notice {
        return Ok(Verdict::Skipped(notice));
    }
    let mine = mine.context("no microphone track")?;
    ensure!((1_900..2_700).contains(&mine), "2 s became {mine} ms");
    if !bench.config.meetings.capture_system_audio {
        ensure!(
            theirs.is_none(),
            "system sound was recorded although it is switched off"
        );
        return Ok(Verdict::Passed(format!(
            "microphone {mine} ms, system sound is switched off in the settings"
        )));
    }
    let theirs = theirs.context("no system track")?;
    ensure!(
        (mine - theirs).abs() < 60,
        "tracks differ: {mine} ms and {theirs} ms"
    );
    Ok(Verdict::Passed(format!(
        "microphone {mine} ms, system audio {theirs} ms, no bot"
    )))
}

/// While both models work, no Bolo process is connected to another computer.
fn privacy(bench: &Bench) -> Result<Verdict> {
    let desktop: Arc<dyn Desktop> = Arc::new(bolo_platform::desktop());
    let language = LanguageService::new(
        bench.launcher.clone(),
        bench.paths.clone(),
        Arc::clone(&desktop),
        bench.hardware.clone(),
        |_| {},
    );
    language.configure(
        &bench.config.llm,
        &bench.config.network,
        bench.config.speech.go_first,
    );
    let mode = modes::built_in()
        .into_iter()
        .find(|mode| mode.id == modes::CLEAN)
        .context("no clean mode")?;
    language.prepare(prompt::preamble(&mode, &bench.config.vocabulary, true));
    let client = language.client(Duration::from_secs(120));
    let worked = client.is_ok();
    let (sender, events) = mpsc::channel();
    let sender = Mutex::new(sender);
    let speech = SpeechService::new(bench.launcher.clone(), bench.paths.clone(), move |event| {
        if let Ok(sender) = sender.lock() {
            let _ = sender.send(event);
        }
    });
    speech.configure(&bench.config.speech, &bench.hardware);
    speech.prepare().map_err(|message| anyhow!(message))?;
    wait_for(&events, 180, |event| {
        matches!(event, Event::Loaded { .. }).then_some(())
    })?;
    let _ = rewrite::finish(
        "ye sirf aik test hai aur kuch nahi",
        None,
        &mode,
        &bench.config.vocabulary,
        &bench.config.llm,
        client.as_ref().map_err(Clone::clone),
    );

    let processes = bolo_core::hardware::process_tree();
    let Some(connections) = desktop.connections() else {
        return Ok(Verdict::Skipped(
            "this system does not tell which program owns a connection".into(),
        ));
    };
    let ours: Vec<Connection> = connections
        .into_iter()
        .filter(|connection| processes.contains(&connection.process))
        .collect();
    language.stop();
    let outside: Vec<String> = ours
        .iter()
        .filter(|connection| !connection.stays_on_this_computer())
        .map(|connection| format!("{} -> {:?}", connection.local, connection.remote))
        .collect();
    ensure!(
        outside.is_empty(),
        "connections to other computers: {}",
        outside.join(", ")
    );
    // A check that cannot even see Bolo's own server would prove nothing.
    let listeners = ours
        .iter()
        .filter(|connection| connection.remote.is_none())
        .count();
    ensure!(
        listeners > 0 || !worked,
        "the language server's own socket was not found, so this check is not reliable"
    );
    // The second lock: a direct attempt must be stopped by the system itself.
    let enforced = desktop.close_network(true);
    if enforced {
        let address = SocketAddr::from(([1, 1, 1, 1], 443));
        ensure!(
            TcpStream::connect_timeout(&address, Duration::from_secs(3)).is_err(),
            "a connection to {address} was not stopped"
        );
    }
    Ok(Verdict::Passed(format!(
        "{} processes, {} sockets ({listeners} listening), all on this computer{}{}",
        processes.len(),
        ours.len(),
        if enforced {
            "; the system stopped a test connection to the internet"
        } else {
            ""
        },
        if worked {
            ""
        } else {
            " (language model not running)"
        }
    )))
}
