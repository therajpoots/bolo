//! The speech worker process.
//!
//! One thread receives audio and runs voice detection on it, the other runs the
//! speech model. Audio therefore never waits for the model, and the model can
//! work ahead while the user is still speaking.

use std::collections::HashSet;
use std::io::{self, BufReader, BufWriter, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

use crate::engine::{
    Backend, Device, Engine, EngineError, Model, RunOptions, Segment, Session, Transcript, Vad,
};
use crate::gguf;
use crate::protocol::{read_frame, write_frame, DeviceChoice, Event, FailureKind, LoadRequest, Request};
use crate::segmenter::{LoudnessDetector, Piece, Segmenter, Settings, Work};
use crate::tiny::Tiny;
use crate::SAMPLE_RATE;

/// Entry point of `bolo --worker` and `bolo-cli worker`. Returns when stdin
/// closes, so a worker never outlives the program that started it.
pub fn main() -> io::Result<()> {
    let shared = Arc::new(Shared::default());
    let compute = {
        let shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("bolo-compute".into())
            .spawn(move || compute_loop(&shared))?
    };
    let result = receive_loop(&shared);
    shared.lock().quit = true;
    shared.cancel.store(true, Ordering::Relaxed);
    shared.wake.notify_all();
    let _ = compute.join();
    result
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    /// Stops the model run in progress.
    cancel: AtomicBool,
}

#[derive(Default)]
struct State {
    quit: bool,
    paused: bool,
    /// Work for the compute thread, besides the stream.
    load: Option<LoadRequest>,
    speakers: Option<SpeakersJob>,
    /// Voice detection, created by the compute thread, used by the receiver.
    voice: Voice,
    window_seconds: u32,
    stream: Option<Stream>,
    /// A draft is being computed for audio up to this sample.
    drafting_until: Option<usize>,
    /// The model ends a sentence that goes on with "...". At the end of a
    /// recording, the speaker has finished it.
    closes_last: bool,
}

struct SpeakersJob {
    id: u64,
    engine: std::path::PathBuf,
    model: std::path::PathBuf,
    audio: std::path::PathBuf,
    threads: usize,
}

#[derive(Default)]
enum Voice {
    #[default]
    Missing,
    Model(Vad),
    Loudness(LoudnessDetector),
}

struct Stream {
    id: u64,
    live: bool,
    drafts: bool,
    options: RunOptions,
    /// When another person takes over, in milliseconds.
    turns: Vec<i64>,
    /// Audio from `offset` on; what is final has been dropped.
    audio: Vec<f32>,
    offset: usize,
    received: usize,
    /// `None` until the model (and so the window) is known.
    segmenter: Option<Segmenter>,
    /// Audio received before voice detection was ready.
    undetected: Vec<f32>,
    segments: Vec<Segment>,
    draft: Option<(Range<usize>, Vec<Segment>)>,
    finishing: Option<Instant>,
    compute_ms: u64,
}

impl Stream {
    fn text(&self, extra: &[Segment]) -> String {
        self.segments
            .iter()
            .chain(extra)
            .map(|segment| segment.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn slice(&self, range: &Range<usize>) -> Vec<f32> {
        let start = range.start.saturating_sub(self.offset).min(self.audio.len());
        let end = range
            .end
            .saturating_sub(self.offset)
            .clamp(start, self.audio.len());
        self.audio[start..end].to_vec()
    }

    /// Audio not yet transcribed, leaving out silence that was dropped.
    fn backlog(&self) -> Event {
        let done = self
            .segmenter
            .as_ref()
            .map_or(self.offset, |segmenter| segmenter.keep_from().max(self.offset));
        Event::Backlog {
            id: self.id,
            waiting_ms: to_ms(self.received.saturating_sub(done)),
        }
    }

    fn discard_before(&mut self, sample: usize) {
        let count = sample.saturating_sub(self.offset).min(self.audio.len());
        self.audio.drain(..count);
        self.offset += count;
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn send(event: &Event) {
    static OUTPUT: Mutex<()> = Mutex::new(());
    let _guard = OUTPUT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut output = BufWriter::new(io::stdout().lock());
    // A closed pipe means the app is gone; the receiver will notice and stop.
    let _ = write_frame(&mut output, event, &[]).and_then(|()| output.flush());
}

fn fail(id: Option<u64>, error: &EngineError) {
    send(&Event::Failed {
        id,
        kind: match error {
            EngineError::LibraryMissing(_) => FailureKind::EngineMissing,
            EngineError::ModelMissing(_) => FailureKind::ModelMissing,
            EngineError::OutOfMemory(_) => FailureKind::OutOfMemory,
            EngineError::Device(_) => FailureKind::Device,
            _ => FailureKind::Other,
        },
        message: error.to_string(),
    });
}

fn receive_loop(shared: &Shared) -> io::Result<()> {
    let mut input = BufReader::with_capacity(1 << 16, io::stdin().lock());
    while let Some((request, samples)) = read_frame::<Request>(&mut input)? {
        let mut state = shared.lock();
        match request {
            Request::Load(request) => state.load = Some(request),
            Request::Begin {
                id,
                live,
                drafts,
                options,
                turns,
            } => {
                shared.cancel.store(true, Ordering::Relaxed);
                state.stream = Some(Stream {
                    id,
                    live,
                    drafts,
                    options,
                    turns,
                    audio: Vec::new(),
                    offset: 0,
                    received: 0,
                    segmenter: None,
                    undetected: Vec::new(),
                    segments: Vec::new(),
                    draft: None,
                    finishing: None,
                    compute_ms: 0,
                });
                if let Voice::Model(vad) = &mut state.voice {
                    vad.reset();
                }
            }
            Request::Audio { id } => {
                let State {
                    stream,
                    voice,
                    window_seconds,
                    drafting_until,
                    ..
                } = &mut *state;
                if let Some(stream) = stream.as_mut().filter(|stream| stream.id == id) {
                    stream.received += samples.len();
                    stream.audio.extend_from_slice(&samples);
                    stream.undetected.extend_from_slice(&samples);
                    detect(stream, voice, *window_seconds);
                    if !stream.live {
                        send(&stream.backlog());
                    }
                    // The speaker went on: a draft of the shorter sentence is useless.
                    let outdated = drafting_until.is_some_and(|until| {
                        // Unless that sentence is final by now.
                        stream
                            .segmenter
                            .as_ref()
                            .is_some_and(|segmenter| !segmenter.has_ready() && segmenter.speech_end() > until)
                    });
                    if outdated {
                        shared.cancel.store(true, Ordering::Relaxed);
                    }
                }
            }
            Request::Finish { id } => {
                if let Some(stream) = state.stream.as_mut().filter(|stream| stream.id == id) {
                    stream.finishing = Some(Instant::now());
                }
            }
            Request::Cancel { id } => {
                if state.stream.as_ref().is_some_and(|stream| stream.id == id) {
                    state.stream = None;
                    shared.cancel.store(true, Ordering::Relaxed);
                    send(&Event::Cancelled { id });
                }
            }
            Request::Pause { paused } => state.paused = paused,
            Request::Speakers {
                id,
                engine,
                model,
                audio,
                threads,
            } => {
                state.speakers = Some(SpeakersJob {
                    id,
                    engine,
                    model,
                    audio,
                    threads,
                });
            }
        }
        drop(state);
        shared.wake.notify_all();
    }
    Ok(())
}

/// Run voice detection over audio that has not been looked at yet.
fn detect(stream: &mut Stream, voice: &mut Voice, window_seconds: u32) {
    if matches!(voice, Voice::Missing) {
        return;
    }
    let live = stream.live;
    let drafts = stream.drafts;
    let segmenter = stream.segmenter.get_or_insert_with(|| {
        Segmenter::new(if live {
            Settings::live(window_seconds, drafts)
        } else {
            Settings::batch(window_seconds)
        })
        .with_turns(&stream.turns)
    });
    let samples = std::mem::take(&mut stream.undetected);
    let probabilities = match voice {
        Voice::Model(vad) => match vad.feed(&samples) {
            Ok(probabilities) => probabilities,
            // Never lose speech to a detector problem: treat it as speech.
            Err(_) => vec![1.0; samples.len() / crate::segmenter::FRAME],
        },
        Voice::Loudness(detector) => detector.feed(&samples),
        Voice::Missing => return,
    };
    for probability in probabilities {
        segmenter.push(probability);
    }
    segmenter.trim_silence();
    let keep_from = segmenter.keep_from();
    stream.discard_before(keep_from);
}

enum Task {
    Load(LoadRequest),
    Speakers(SpeakersJob),
    Transcribe {
        id: u64,
        audio: Vec<f32>,
        start: usize,
        /// Where the text must at least reach; only checked for files.
        reach: Option<usize>,
        options: RunOptions,
        purpose: Purpose,
    },
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    Commit { next: usize },
    Draft { range: Range<usize> },
    Last,
}

/// What turns speech into words.
enum Loaded {
    Engine { session: Session, _model: Arc<Model> },
    Tiny(Box<Tiny>),
}

impl Loaded {
    /// Whether hints and the temperature make a difference.
    fn is_whisper(&self) -> bool {
        match self {
            Self::Engine { session, .. } => session.model().is_whisper(),
            Self::Tiny(_) => false,
        }
    }

    fn run(
        &mut self,
        audio: &[f32],
        options: &RunOptions,
        cancel: &AtomicBool,
    ) -> Result<Transcript, EngineError> {
        match self {
            Self::Engine { session, .. } => session.run_with(audio, options, cancel),
            Self::Tiny(tiny) => tiny.run(audio, options, cancel),
        }
    }
}

fn compute_loop(shared: &Shared) {
    let mut loaded: Option<Loaded> = None;
    loop {
        match next_task(shared, loaded.is_some()) {
            Task::Quit => return,
            Task::Load(request) => {
                // Free the old model first; two rarely fit.
                loaded = None;
                match load(&request) {
                    Ok((new, voice, event, window_seconds)) => {
                        let closes_last = matches!(new, Loaded::Tiny(_));
                        loaded = Some(new);
                        let mut state = shared.lock();
                        state.voice = voice;
                        state.window_seconds = window_seconds;
                        state.closes_last = closes_last;
                        drop(state);
                        send(&event);
                    }
                    Err(error) => fail(None, &error),
                }
            }
            Task::Speakers(job) => match find_speakers(&job) {
                Ok(turns) => send(&Event::Speakers { id: job.id, turns }),
                Err(error) => fail(Some(job.id), &error),
            },
            Task::Transcribe {
                id,
                audio,
                start,
                reach,
                options,
                purpose,
            } => {
                let Some(loaded) = loaded.as_mut() else {
                    continue;
                };
                let started = Instant::now();
                let run = |audio: &[f32], start| transcribe(loaded, &shared.cancel, audio, start, &options);
                let result = transcribe_all(&audio, start, reach, run);
                let elapsed = started.elapsed().as_millis() as u64;
                store(shared, id, purpose, result, elapsed);
            }
        }
    }
}

/// Block until there is something to do.
fn next_task(shared: &Shared, ready: bool) -> Task {
    let mut state = shared.lock();
    loop {
        state.drafting_until = None;
        if state.quit {
            return Task::Quit;
        }
        if let Some(request) = state.load.take() {
            return Task::Load(request);
        }
        if let Some(job) = state.speakers.take() {
            return Task::Speakers(job);
        }
        if ready && !state.paused {
            if let Some(task) = next_piece(&mut state) {
                shared.cancel.store(false, Ordering::Relaxed);
                return task;
            }
        }
        state = shared
            .wake
            .wait(state)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}

fn next_piece(state: &mut State) -> Option<Task> {
    let State {
        stream: slot,
        voice,
        window_seconds,
        drafting_until,
        closes_last,
        ..
    } = state;
    let stream = slot.as_mut()?;
    // Audio may have arrived before the model was ready.
    detect(stream, voice, *window_seconds);
    let finishing = stream.finishing.is_some();

    while let Some(work) = stream.segmenter.as_mut()?.next_work() {
        match work {
            Work::Commit { piece, next } => {
                let is_drafted = stream
                    .draft
                    .as_ref()
                    .is_some_and(|(done, _)| *done == piece.audio);
                if let Some((_, segments)) = stream.draft.take().filter(|_| is_drafted) {
                    stream.segments.extend(segments);
                    stream.discard_before(next);
                    continue;
                }
                return Some(final_task(stream, &piece, Purpose::Commit { next }));
            }
            // At the end the remaining audio is transcribed anyway.
            Work::Draft { .. } if finishing => {}
            Work::Draft { audio } => {
                *drafting_until = stream.segmenter.as_ref().map(Segmenter::speech_end);
                return Some(Task::Transcribe {
                    id: stream.id,
                    audio: stream.slice(&audio),
                    start: audio.start,
                    reach: None,
                    options: stream.options.clone(),
                    purpose: Purpose::Draft { range: audio },
                });
            }
        }
    }
    if !finishing {
        return None;
    }

    // The end. A draft that already covers all speech is the answer.
    let segmenter = stream.segmenter.as_mut()?;
    let rest = segmenter.finish();
    let speech_end = segmenter.speech_end();
    match rest {
        Some(piece)
            if !stream
                .draft
                .as_ref()
                .is_some_and(|(done, _)| done.end >= speech_end) =>
        {
            Some(final_task(stream, &piece, Purpose::Last))
        }
        rest => {
            if let Some((_, segments)) = stream.draft.take().filter(|_| rest.is_some()) {
                stream.segments.extend(segments);
            }
            if let Some(stream) = slot.take() {
                complete(stream, *closes_last);
            }
            None
        }
    }
}

fn final_task(stream: &Stream, piece: &Piece, purpose: Purpose) -> Task {
    Task::Transcribe {
        id: stream.id,
        audio: stream.slice(&piece.audio),
        start: piece.audio.start,
        // Live pieces have no times to check, but end at every long pause.
        reach: (!stream.live).then_some(piece.last_stretch),
        options: stream.options.clone(),
        purpose,
    }
}

fn complete(mut stream: Stream, closes_last: bool) {
    if let Some(last) = stream.segments.last_mut().filter(|_| closes_last) {
        last.text = crate::tiny::close(&last.text);
    }
    let wait_ms = stream
        .finishing
        .map_or(0, |since| since.elapsed().as_millis() as u64);
    send(&Event::Done {
        id: stream.id,
        text: stream.text(&[]),
        audio_ms: to_ms(stream.received),
        wait_ms,
        compute_ms: stream.compute_ms,
        segments: stream.segments,
    });
}

/// File a finished piece, unless its stream was cancelled in the meantime.
fn store(
    shared: &Shared,
    id: u64,
    purpose: Purpose,
    result: Result<Vec<Segment>, EngineError>,
    elapsed: u64,
) {
    let mut state = shared.lock();
    let Some(stream) = state.stream.as_mut().filter(|stream| stream.id == id) else {
        return;
    };
    stream.compute_ms += elapsed;
    let segments = match (result, &purpose) {
        (Ok(segments), _) => segments,
        // An abandoned draft is redone with the rest of the sentence.
        (Err(EngineError::Cancelled), Purpose::Draft { .. }) => return,
        (Err(error), _) => {
            state.stream = None;
            drop(state);
            fail(Some(id), &error);
            return;
        }
    };
    match purpose {
        Purpose::Draft { range } => {
            let text = stream.text(&segments);
            stream.draft = Some((range, segments));
            send(&Event::Partial { id, text });
        }
        Purpose::Commit { next } => {
            stream.draft = None;
            stream.discard_before(next);
            if stream.live {
                stream.segments.extend(segments);
                let text = stream.text(&[]);
                send(&Event::Partial { id, text });
            } else {
                stream.segments.extend(segments.iter().cloned());
                send(&Event::Piece {
                    id,
                    segments,
                    processed_ms: to_ms(next),
                });
                send(&stream.backlog());
            }
        }
        Purpose::Last => {
            stream.segments.extend(segments);
            let closes_last = state.closes_last;
            if let Some(stream) = state.stream.take() {
                complete(stream, closes_last);
            }
        }
    }
}

fn to_ms(samples: usize) -> i64 {
    samples as i64 * 1_000 / i64::from(SAMPLE_RATE)
}

/// Transcribe a piece and, when the model stopped at a pause before the last
/// stretch of speech, also what it left out.
fn transcribe_all(
    audio: &[f32],
    start: usize,
    reach: Option<usize>,
    mut run: impl FnMut(&[f32], usize) -> Result<Vec<Segment>, EngineError>,
) -> Result<Vec<Segment>, EngineError> {
    /// The model's end times are not exact.
    const TOLERANCE_MS: i64 = 700;
    let mut segments = run(audio, start)?;
    let Some(reach) = reach else {
        return Ok(segments);
    };
    let covered = segments.last().map_or(0, |segment| segment.end_ms);
    if covered > to_ms(start) && covered + TOLERANCE_MS < to_ms(reach) {
        let done = (covered as usize * SAMPLE_RATE as usize / 1_000).saturating_sub(start);
        segments.extend(run(&audio[done.min(audio.len())..], start + done)?);
    }
    Ok(segments)
}

/// Run the model on one piece; times are relative to the whole stream.
fn transcribe(
    loaded: &mut Loaded,
    cancel: &AtomicBool,
    audio: &[f32],
    start: usize,
    options: &RunOptions,
) -> Result<Vec<Segment>, EngineError> {
    let is_whisper = loaded.is_whisper();
    let transcript = listen(options, is_whisper, |options| loaded.run(audio, options, cancel))?;
    let tidy = |text: &str| {
        let text = remove_loops(text);
        if options.latin_only {
            keep_latin(&text)
        } else {
            text
        }
    };
    let offset = to_ms(start);
    let end = offset + to_ms(audio.len());
    let mut segments: Vec<Segment> = transcript
        .segments
        .into_iter()
        .map(|segment| Segment {
            start_ms: (offset + segment.start_ms).min(end),
            end_ms: (offset + segment.end_ms).min(end),
            text: tidy(&segment.text),
        })
        .filter(|segment| !segment.text.is_empty())
        .collect();
    if segments.is_empty() && !transcript.text.is_empty() {
        segments.push(Segment {
            start_ms: offset,
            end_ms: end,
            text: tidy(&transcript.text),
        });
    }
    Ok(segments)
}

/// Unclear speech can make a model repeat one word without end, or write letters of
/// another language. Then it listens again: without the hints, which it may have
/// taken for speech, and at last a little less strictly. The best result counts.
fn listen(
    options: &RunOptions,
    is_whisper: bool,
    mut run: impl FnMut(&RunOptions) -> Result<Transcript, EngineError>,
) -> Result<Transcript, EngineError> {
    let mut attempts = vec![options.clone()];
    if is_whisper {
        let plain = RunOptions {
            prompt: None,
            ..options.clone()
        };
        if options.prompt.is_some() {
            attempts.push(plain.clone());
        }
        attempts.push(RunOptions {
            temperature: 0.2,
            ..plain
        });
    }
    let mut best: Option<(f32, Transcript)> = None;
    for attempt in &attempts {
        let transcript = run(attempt)?;
        let doubt = doubt(&transcript.text, options.latin_only);
        if best.as_ref().is_none_or(|(least, _)| doubt < *least) {
            best = Some((doubt, transcript));
        }
        if doubt == 0.0 {
            break;
        }
    }
    Ok(best.map(|(_, transcript)| transcript).unwrap_or_default())
}

/// How much of a transcript cannot be right. 0 is fine.
fn doubt(text: &str, latin_only: bool) -> f32 {
    /// In real dictations at least 60 of 100 groups of three words are different.
    /// Where the model is stuck, it is fewer than 20.
    const VARIETY: f32 = 0.4;
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    let groups: Vec<&[String]> = words.windows(3).collect();
    let mut doubt = 0.0;
    if groups.len() >= 10 {
        let different: HashSet<&[String]> = groups.iter().copied().collect();
        let variety = different.len() as f32 / groups.len() as f32;
        if variety < VARIETY {
            doubt += 1.0 - variety;
        }
    }
    if latin_only {
        let letters = text.chars().filter(|letter| letter.is_alphabetic()).count();
        let foreign = text.chars().filter(|letter| is_foreign(*letter)).count();
        doubt += foreign as f32 / letters.max(1) as f32;
    }
    doubt
}

/// A letter that is neither Latin nor from the alphabet of Urdu.
fn is_foreign(letter: char) -> bool {
    let is_latin = matches!(letter, '\0'..='\u{024f}' | '\u{1e00}'..='\u{1eff}');
    let is_urdu = matches!(
        letter,
        '\u{0600}'..='\u{06ff}' | '\u{0750}'..='\u{077f}' | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'
    );
    letter.is_alphabetic() && !is_latin && !is_urdu
}

/// A word with a letter that nobody can have spoken is no word.
fn keep_latin(text: &str) -> String {
    if !text.contains(is_foreign) {
        return text.to_owned();
    }
    text.split_whitespace()
        .filter(|word| !word.contains(is_foreign))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whisper sometimes gets stuck repeating a phrase on noisy audio. Keep two
/// copies at most: people do say "haan haan".
fn remove_loops(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut kept: Vec<&str> = Vec::with_capacity(words.len());
    let mut index = 0;
    while index < words.len() {
        let mut skipped = false;
        for length in 1..=8 {
            let phrase = words.get(index..index + length);
            let Some(phrase) = phrase else { break };
            let mut copies = 1;
            while words.get(index + copies * length..index + (copies + 1) * length) == Some(phrase) {
                copies += 1;
            }
            // One word may repeat for emphasis; a phrase rarely does.
            let limit = if length == 1 { 4 } else { 3 };
            if copies >= limit {
                let keep = if length == 1 { 2 } else { 1 };
                for _ in 0..keep {
                    kept.extend_from_slice(phrase);
                }
                index += copies * length;
                skipped = true;
                break;
            }
        }
        if !skipped {
            kept.push(words[index]);
            index += 1;
        }
    }
    kept.join(" ")
}

type LoadResult = Result<(Loaded, Voice, Event, u32), EngineError>;

fn load(request: &LoadRequest) -> LoadResult {
    if Tiny::is_model(&request.model) {
        return load_tiny(request);
    }
    let started = Instant::now();
    let engine = Engine::open(&request.engine)?;
    // Another worker may hold the file; then its window is used as it is.
    let window_seconds = gguf::set_window(&request.model, request.window_seconds)
        .or_else(|_| gguf::window_seconds(&request.model))
        .ok()
        .flatten()
        .unwrap_or(gguf::FULL_WINDOW_SECONDS);

    let devices = engine.devices();
    let gpu = choose_gpu(&devices, request);
    let waits_for_gpu = gpu.is_none() && is_gpu_full(&devices, request);
    let mut notice = None;
    if waits_for_gpu {
        notice = Some(
            "The graphics card is full right now, so speech runs on the processor and takes longer. \
             Bolo moves back when there is room."
                .to_owned(),
        );
    } else if request.device == DeviceChoice::Gpu && gpu.is_none() {
        notice = Some("No suitable GPU was found, so speech runs on the CPU.".to_owned());
    }
    let on_gpu = gpu.map(|index| prepare(&engine, request, Backend::Auto, Some(index)));
    let (model, session) = match on_gpu {
        Some(Ok(ready)) => ready,
        Some(Err(error)) if error.is_device_problem() => {
            notice = Some(format!(
                "The GPU could not be used ({error}), so speech runs on the CPU."
            ));
            prepare(&engine, request, Backend::Cpu, None)?
        }
        Some(Err(error)) => return Err(error),
        None => prepare(&engine, request, Backend::Cpu, None)?,
    };

    let voice = request
        .voice_model
        .as_deref()
        .and_then(|path| engine.load_model(path, Backend::Cpu, None).ok())
        .and_then(|model| model.vad().ok())
        .map_or_else(|| Voice::Loudness(LoudnessDetector::default()), Voice::Model);
    let event = Event::Loaded {
        architecture: model.architecture(),
        device: model.device_name(),
        window_seconds,
        load_ms: started.elapsed().as_millis() as u64,
        notice,
        waits_for_gpu,
    };
    Ok((
        Loaded::Engine {
            session,
            _model: model,
        },
        voice,
        event,
        window_seconds,
    ))
}

/// TinyASR runs in this process, on the processor. Where transcribe.cpp is
/// there, its voice detection still cuts a stream into pieces.
fn load_tiny(request: &LoadRequest) -> LoadResult {
    let started = Instant::now();
    let onnx = request
        .onnx_voice_model
        .as_deref()
        .ok_or_else(|| EngineError::ModelMissing(request.model.with_file_name("silero_vad.onnx.gz")))?;
    let tiny = Tiny::load(&request.model, onnx, request.threads)?;
    let voice = request
        .voice_model
        .as_deref()
        .and_then(|path| {
            let engine = Engine::open(&request.engine).ok()?;
            engine.load_model(path, Backend::Cpu, None).ok()
        })
        .and_then(|model| model.vad().ok())
        .map_or_else(|| Voice::Loudness(LoudnessDetector::default()), Voice::Model);
    // It takes any length; pieces stay short for a quick answer.
    let window_seconds = request.window_seconds.clamp(10, gguf::FULL_WINDOW_SECONDS);
    let event = Event::Loaded {
        architecture: format!("tinyasr ({})", tiny.languages().join(", ")),
        device: "CPU".into(),
        window_seconds,
        load_ms: started.elapsed().as_millis() as u64,
        notice: (request.device == DeviceChoice::Gpu)
            .then(|| "TinyASR models always run on the processor.".to_owned()),
        waits_for_gpu: false,
    };
    Ok((Loaded::Tiny(Box::new(tiny)), voice, event, window_seconds))
}

fn prepare(
    engine: &Engine,
    request: &LoadRequest,
    backend: Backend,
    device: Option<i32>,
) -> Result<(Arc<Model>, Session), EngineError> {
    let model = engine.load_model(&request.model, backend, device)?;
    let mut session = model.session(request.threads.max(1))?;
    // The first run compiles GPU programs, which can take many seconds. Do it
    // now instead of on the user's first sentence.
    session.run(&vec![0.0; SAMPLE_RATE as usize], &RunOptions::default())?;
    Ok((model, session))
}

/// The model and what it needs to work with, in bytes.
fn gpu_memory_needed(request: &LoadRequest) -> u64 {
    let size = std::fs::metadata(&request.model).map_or(0, |file| file.len());
    size + size / 4 + (200 << 20)
}

/// Whether the model would run on a GPU if other programs left some memory.
fn is_gpu_full(devices: &[Device], request: &LoadRequest) -> bool {
    let needed = gpu_memory_needed(request);
    request.device == DeviceChoice::Auto
        && devices.iter().any(|device| {
            device.is_gpu
                && !device.is_integrated
                && device.memory_total >= needed
                && device.memory_free < needed
        })
}

/// A discrete GPU with room for the model, as an engine device index.
pub fn choose_gpu(devices: &[Device], request: &LoadRequest) -> Option<i32> {
    if request.device == DeviceChoice::Cpu {
        return None;
    }
    let needed = gpu_memory_needed(request);
    let has_room = |device: &&Device| device.memory_free >= needed || request.device == DeviceChoice::Gpu;
    devices
        .iter()
        .filter(|device| device.is_gpu)
        // Apple GPUs report as integrated but are the fast choice there.
        .filter(|device| {
            !device.is_integrated || device.kind == "metal" || request.device == DeviceChoice::Gpu
        })
        .filter(has_room)
        .max_by_key(|device| (!device.is_integrated, device.memory_free))
        .map(|device| device.index)
}

fn find_speakers(job: &SpeakersJob) -> Result<Vec<crate::engine::SpeakerTurn>, EngineError> {
    let samples = read_wav(&job.audio)?;
    let engine = Engine::open(&job.engine)?;
    let model = engine.load_model(&job.model, Backend::Cpu, None)?;
    model.diarizer(job.threads.max(1))?.run(&samples)
}

/// Bolo's own recordings: 16-bit mono PCM at 16 kHz with a plain header.
fn read_wav(path: &Path) -> Result<Vec<f32>, EngineError> {
    let failed = |message: String| EngineError::Failed {
        action: format!("reading {}", path.display()),
        message,
    };
    let bytes = std::fs::read(path).map_err(|error| failed(error.to_string()))?;
    let data = bytes
        .windows(4)
        .take(4_096)
        .position(|window| window == b"data")
        .ok_or_else(|| failed("not a WAV recording".into()))?;
    Ok(bytes[(data + 8).min(bytes.len())..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32_768.0)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repetition_loops_are_collapsed() {
        assert_eq!(remove_loops("haan haan theek hai"), "haan haan theek hai");
        assert_eq!(remove_loops("ji ji ji ji ji ji ji"), "ji ji");
        assert_eq!(
            remove_loops("main ghar ja raha hoon main ghar ja raha hoon main ghar ja raha hoon bas"),
            "main ghar ja raha hoon bas"
        );
        assert_eq!(remove_loops("bohat bohat shukriya"), "bohat bohat shukriya");
        assert_eq!(remove_loops(""), "");
    }

    /// Runs [`listen`] with a model that gives these answers, and returns which one
    /// was taken and how often it was asked.
    fn heard(answers: &[&str], hint: Option<&str>, latin_only: bool) -> (String, Vec<(bool, f32)>) {
        let options = RunOptions {
            prompt: hint.map(str::to_owned),
            latin_only,
            ..RunOptions::default()
        };
        let mut asked = Vec::new();
        let transcript = listen(&options, true, |options| {
            let text = answers[asked.len().min(answers.len() - 1)].to_owned();
            asked.push((options.prompt.is_some(), options.temperature));
            Ok(Transcript {
                text,
                ..Transcript::default()
            })
        })
        .unwrap();
        (transcript.text, asked)
    }

    #[test]
    fn a_broken_transcript_is_heard_again() {
        let fine = "kal ki meeting das baje hai aur sab log time pe aa jayen please";
        assert_eq!(
            heard(&[fine], Some("Talha"), true),
            (fine.into(), vec![(true, 0.0)]),
            "nothing to doubt"
        );
        // From a real dictation.
        let mixed = "see where noании foreverłącz in moment and devote하겠습니다 to the thing";
        assert_eq!(
            heard(&[mixed, fine], Some("Talha"), true),
            (fine.into(), vec![(true, 0.0), (false, 0.0)]),
            "the hint is left out"
        );
        let stuck = "bhai haan to ".repeat(60);
        assert_eq!(
            heard(&[&stuck, &stuck, fine], Some("Talha"), true).1,
            [(true, 0.0), (false, 0.0), (false, 0.2)]
        );
        // Without a hint there is one attempt less.
        assert_eq!(heard(&[&stuck, fine], None, true).1, [(false, 0.0), (false, 0.2)]);
        // If nothing helps, the least bad one counts.
        assert_eq!(heard(&[&stuck, mixed, &stuck], Some("Talha"), true).0, mixed);
        // A model for all languages may write any letters.
        assert_eq!(heard(&["我們明天見"], None, false).1.len(), 1);
    }

    #[test]
    fn words_that_nobody_can_have_said_are_left_out() {
        assert_eq!(
            keep_latin("see where noании forever in moment 我們? devote하겠습니다 café"),
            "see where forever in moment café"
        );
        let fine = "Ali ka résumé 100% theek hai, naïve nahi!";
        assert_eq!(keep_latin(fine), fine);
        assert_eq!(keep_latin("کل ملتے ہیں"), "کل ملتے ہیں", "Urdu is no mistake");
        assert_eq!(doubt("really really really good", true), 0.0, "said on purpose");
        assert_eq!(doubt("", true), 0.0);
    }

    #[test]
    fn speech_after_a_pause_is_not_left_out() {
        let second = SAMPLE_RATE as usize;
        let audio = vec![0.0; 30 * second];
        let said = |start_ms, end_ms, text: &str| Segment {
            start_ms,
            end_ms,
            text: text.into(),
        };
        // The model stops at 25 s of the stream; more is said from 27 s on.
        let mut runs = Vec::new();
        let segments = transcribe_all(&audio, 15 * second, Some(42 * second), |audio, start| {
            runs.push((audio.len(), start));
            Ok(vec![if runs.len() == 1 {
                said(15_000, 40_000, "pehla hissa")
            } else {
                said(42_000, 44_500, "doosra hissa")
            }])
        })
        .unwrap();
        assert_eq!(runs, [(30 * second, 15 * second), (5 * second, 40 * second)]);
        assert_eq!(segments[1].text, "doosra hissa");

        let mut count = 0;
        transcribe_all(&audio, 0, Some(20 * second), |_, _| {
            count += 1;
            Ok(vec![said(0, 29_000, "sab kuch")])
        })
        .unwrap();
        assert_eq!(count, 1, "a complete transcript is not repeated");
    }

    fn device(index: i32, kind: &str, integrated: bool, free_mb: u64) -> Device {
        Device {
            index,
            name: format!("{kind}{index}"),
            description: String::new(),
            kind: kind.into(),
            is_gpu: kind != "cpu",
            is_integrated: integrated,
            memory_total: free_mb << 20,
            memory_free: free_mb << 20,
        }
    }

    #[test]
    fn a_discrete_gpu_with_room_is_preferred() {
        let model = std::env::temp_dir().join(format!("bolo-choose-{}", std::process::id()));
        std::fs::write(&model, vec![0u8; 1 << 20]).unwrap();
        let request = |device| LoadRequest {
            engine: "".into(),
            model: model.clone(),
            voice_model: None,
            onnx_voice_model: None,
            device,
            threads: 4,
            window_seconds: 15,
        };
        let laptop = [
            device(0, "vulkan", true, 16_000),
            device(1, "vulkan", false, 3_500),
            device(2, "cpu", false, 32_000),
        ];
        assert_eq!(choose_gpu(&laptop, &request(DeviceChoice::Auto)), Some(1));
        assert_eq!(choose_gpu(&laptop, &request(DeviceChoice::Cpu)), None);
        let tiny = [device(0, "vulkan", true, 16_000), device(1, "vulkan", false, 100)];
        assert_eq!(
            choose_gpu(&tiny, &request(DeviceChoice::Auto)),
            None,
            "no room, use the CPU"
        );
        assert!(
            !is_gpu_full(&tiny, &request(DeviceChoice::Auto)),
            "it will never have room"
        );
        let mut full = laptop.clone();
        full[1].memory_free = 100 << 20;
        assert_eq!(choose_gpu(&full, &request(DeviceChoice::Auto)), None);
        assert!(is_gpu_full(&full, &request(DeviceChoice::Auto)));
        assert!(!is_gpu_full(&full, &request(DeviceChoice::Cpu)));
        let mac = [device(0, "metal", true, 9_000)];
        assert_eq!(choose_gpu(&mac, &request(DeviceChoice::Auto)), Some(0));
        std::fs::remove_file(model).unwrap();
    }
}
