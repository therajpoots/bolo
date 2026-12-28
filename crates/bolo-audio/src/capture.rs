//! Live capture from a microphone or from the system's audio output.
//!
//! A [`Capture`] owns one device stream on its own thread. It is opened paused,
//! so the microphone is not live until [`Capture::play`] is called, and playing
//! an already opened stream starts within a few milliseconds. That is what keeps
//! the first word of a dictation from being cut off.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, FromSample, SampleFormat, SizedSample};
use serde::Serialize;

use crate::decode::downmix;
use crate::resample::Resampler;
use crate::{AudioError, Result, SAMPLE_RATE};

/// How long to wait for a device to open before giving up.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// So much sound Windows keeps for Bolo while the computer is too busy to let it
/// run. By default it is some 20 ms: a program that renders with all processors
/// then cuts pieces out of what is being said. More costs no time, because sound is
/// still passed on as soon as it is there.
const SPARE_SECONDS: u32 = 2;

/// A microphone id starting with this plays a recording in real time instead,
/// which is how the smoke tests exercise the whole app without a speaker.
const FILE_PREFIX: &str = "file:";

/// Whether a microphone id stands for a recording.
pub fn is_recording(id: &str) -> bool {
    id.starts_with(FILE_PREFIX)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A microphone by id, or the system default.
    Microphone(Option<String>),
    /// Whatever the computer is playing (WASAPI loopback, a CoreAudio tap, or a
    /// PulseAudio/PipeWire monitor source).
    SystemOutput,
}

#[derive(Debug, Clone, Serialize)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// A block of mono 16 kHz audio and the moment its first sample was heard.
pub struct Block<'a> {
    pub samples: &'a [f32],
    pub captured_at: Instant,
}

enum Command {
    Play(Sender<Result<()>>),
    Pause,
}

pub struct Capture {
    // `None` only while dropping; closing the channel ends the thread.
    commands: Option<Sender<Command>>,
    thread: Option<JoinHandle<()>>,
    label: String,
}

impl Capture {
    /// Open `source` without starting it.
    pub fn open(
        source: Source,
        on_block: impl FnMut(Block<'_>) + Send + 'static,
        on_error: impl FnMut(AudioError) + Send + 'static,
    ) -> Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready, opened) = mpsc::channel();
        let recording = match &source {
            Source::Microphone(Some(id)) => id.strip_prefix(FILE_PREFIX).map(str::to_owned),
            _ => None,
        };
        let thread = std::thread::Builder::new()
            .name("bolo-capture".into())
            // cpal streams are not `Send` on every platform, so the stream is
            // created, used and dropped on this one thread.
            .spawn(move || match recording {
                Some(path) => replay(&path, on_block, &ready, &inbox),
                None => run(source, on_block, on_error, ready, inbox),
            })
            .map_err(|error| AudioError::Device(error.to_string()))?;
        let label = opened
            .recv_timeout(OPEN_TIMEOUT)
            .map_err(|_| AudioError::Device("the device did not respond".into()))??;
        Ok(Self {
            commands: Some(commands),
            thread: Some(thread),
            label,
        })
    }

    /// Name of the device, for display.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn play(&self) -> Result<()> {
        let gone = || AudioError::Device("the device was disconnected".into());
        let (reply, outcome) = mpsc::channel();
        self.commands
            .as_ref()
            .and_then(|commands| commands.send(Command::Play(reply)).ok())
            .ok_or_else(gone)?;
        outcome.recv_timeout(OPEN_TIMEOUT).map_err(|_| gone())?
    }

    pub fn pause(&self) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Pause);
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    source: Source,
    on_block: impl FnMut(Block<'_>) + Send + 'static,
    on_error: impl FnMut(AudioError) + Send + 'static,
    ready: Sender<Result<String>>,
    inbox: Receiver<Command>,
) {
    let stream = match open_stream(&source, on_block, on_error) {
        Ok((stream, label)) => {
            let _ = ready.send(Ok(label));
            stream
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    while let Ok(command) = inbox.recv() {
        match command {
            Command::Play(reply) => {
                let _ = reply.send(stream.play().map_err(map_error));
            }
            Command::Pause => {
                let _ = stream.pause();
            }
        }
    }
}

/// Stand-in for a microphone: a recording in real time, then silence.
fn replay(
    path: &str,
    mut on_block: impl FnMut(Block<'_>),
    ready: &Sender<Result<String>>,
    inbox: &Receiver<Command>,
) {
    const BLOCK: usize = SAMPLE_RATE as usize / 100;
    let samples = match crate::decode::decode_file(std::path::Path::new(path)) {
        Ok(samples) => samples,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let _ = ready.send(Ok(format!("Recording {path}")));
    let silence = [0.0f32; BLOCK];
    let mut playing: Option<(Instant, usize)> = None;
    loop {
        let command = match &playing {
            None => inbox.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            Some((started, blocks)) => {
                let due = *started + Duration::from_millis(10) * (*blocks as u32 + 1);
                inbox.recv_timeout(due.saturating_duration_since(Instant::now()))
            }
        };
        match command {
            Ok(Command::Play(reply)) => {
                playing = Some((Instant::now(), 0));
                let _ = reply.send(Ok(()));
            }
            Ok(Command::Pause) => playing = None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some((started, blocks)) = &mut playing {
                    let block = samples.chunks(BLOCK).nth(*blocks).unwrap_or(&silence);
                    on_block(Block {
                        samples: block,
                        captured_at: *started + Duration::from_millis(10) * *blocks as u32,
                    });
                    *blocks += 1;
                }
            }
        }
    }
}

fn open_stream(
    source: &Source,
    on_block: impl FnMut(Block<'_>) + Send + 'static,
    on_error: impl FnMut(AudioError) + Send + 'static,
) -> Result<(cpal::Stream, String)> {
    let host = cpal::default_host();
    let (device, config) = match source {
        Source::Microphone(id) => {
            let device = find_microphone(&host, id.as_deref())?;
            let config = device.default_input_config().map_err(map_error)?;
            (device, config)
        }
        Source::SystemOutput => find_system_output(&host)?,
    };
    let label = device_name(&device);
    let format = config.sample_format();
    let mut config = config.config();
    if cfg!(windows) {
        config.buffer_size = BufferSize::Fixed(config.sample_rate * SPARE_SECONDS);
    }
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, on_block, on_error),
        SampleFormat::I16 => build::<i16>(&device, config, on_block, on_error),
        SampleFormat::I32 => build::<i32>(&device, config, on_block, on_error),
        SampleFormat::U8 => build::<u8>(&device, config, on_block, on_error),
        SampleFormat::U16 => build::<u16>(&device, config, on_block, on_error),
        SampleFormat::F64 => build::<f64>(&device, config, on_block, on_error),
        other => return Err(AudioError::Unsupported(format!("sample format {other}"))),
    }?;
    // Some backends start streams on creation; capture must wait for `play`.
    let _ = stream.pause();
    Ok((stream, label))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut on_block: impl FnMut(Block<'_>) + Send + 'static,
    mut on_error: impl FnMut(AudioError) + Send + 'static,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    let rate = config.sample_rate;
    let mut resampler = Resampler::new(rate, SAMPLE_RATE);
    let mut floats: Vec<f32> = Vec::new();
    let mut mono: Vec<f32> = Vec::new();
    let mut converted: Vec<f32> = Vec::new();
    device
        .build_input_stream(
            config,
            move |data: &[T], about| {
                let frames = data.len() / channels;
                // After a delay, several blocks come at once. Each knows its own time.
                let heard = about.timestamp();
                let age = heard
                    .callback
                    .checked_duration_since(heard.capture)
                    .filter(|age| cfg!(windows) && !age.is_zero())
                    .unwrap_or_else(|| Duration::from_secs_f64(frames as f64 / f64::from(rate)));
                let captured_at = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
                floats.clear();
                floats.extend(data.iter().map(|sample| f32::from_sample_(*sample)));
                downmix(&floats, channels, &mut mono);
                converted.clear();
                resampler.process(&mono, &mut converted);
                if !converted.is_empty() {
                    on_block(Block {
                        samples: &converted,
                        captured_at,
                    });
                }
            },
            move |error: cpal::Error| match error.kind() {
                // Informational: the stream keeps running.
                ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
                _ => on_error(map_error(error)),
            },
            Some(OPEN_TIMEOUT),
        )
        .map_err(map_error)
}

fn map_error(error: cpal::Error) -> AudioError {
    match error.kind() {
        ErrorKind::PermissionDenied => AudioError::PermissionDenied,
        ErrorKind::DeviceBusy => AudioError::DeviceBusy,
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
            AudioError::Device("the device was disconnected".into())
        }
        _ => AudioError::Device(error.to_string()),
    }
}

fn device_name(device: &cpal::Device) -> String {
    device
        .description()
        .map(|description| description.name().to_owned())
        .unwrap_or_else(|_| "Unknown device".into())
}

fn find_microphone(host: &cpal::Host, id: Option<&str>) -> Result<cpal::Device> {
    if let Some(id) = id {
        // A saved microphone that is unplugged falls back to the default one.
        let found = host
            .input_devices()
            .map_err(map_error)?
            .find(|device| device.id().is_ok_and(|candidate| candidate.to_string() == id));
        if let Some(device) = found {
            return Ok(device);
        }
    }
    host.default_input_device().ok_or(AudioError::NoMicrophone)
}

#[cfg(not(target_os = "linux"))]
fn find_system_output(host: &cpal::Host) -> Result<(cpal::Device, cpal::SupportedStreamConfig)> {
    // Opening an output device as an input makes cpal use WASAPI loopback on
    // Windows and a CoreAudio tap on macOS 14.6 and later.
    let device = host.default_output_device().ok_or(AudioError::NoOutputDevice)?;
    let config = device.default_output_config().map_err(map_error)?;
    Ok((device, config))
}

#[cfg(target_os = "linux")]
fn find_system_output(host: &cpal::Host) -> Result<(cpal::Device, cpal::SupportedStreamConfig)> {
    // PulseAudio and PipeWire publish every output as a "monitor" input.
    let device = host
        .input_devices()
        .map_err(map_error)?
        .find(|device| device_name(device).to_lowercase().contains("monitor"))
        .ok_or(AudioError::NoOutputDevice)?;
    let config = device.default_input_config().map_err(map_error)?;
    Ok((device, config))
}

/// Microphones currently connected.
pub fn microphones() -> Result<Vec<InputDevice>> {
    let host = cpal::default_host();
    let default_id = host
        .default_input_device()
        .and_then(|device| device.id().ok())
        .map(|id| id.to_string());
    Ok(host
        .input_devices()
        .map_err(map_error)?
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            Some(InputDevice {
                is_default: Some(&id) == default_id.as_ref(),
                name: device_name(&device),
                id,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// Listens to what the computer plays, which here is silence. Nothing is
    /// recorded from a microphone.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs a sound card"]
    fn a_busy_computer_loses_no_sound() {
        let device = cpal::default_host()
            .default_output_device()
            .expect("a sound card");
        let format = device.default_output_config().expect("a format");
        let silence = device
            .build_output_stream_raw(
                format.config(),
                format.sample_format(),
                |data, _| data.bytes_mut().fill(0),
                |_| {},
                None,
            )
            .expect("a stream");
        silence.play().expect("it plays");

        let heard = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&heard);
        let mut blocks = 0u32;
        let capture = Capture::open(
            Source::SystemOutput,
            move |block| {
                counter.fetch_add(block.samples.len() as u64, Ordering::SeqCst);
                blocks += 1;
                // Now and then the computer has no time for Bolo.
                if blocks.is_multiple_of(40) {
                    std::thread::sleep(Duration::from_millis(300));
                }
            },
            |problem| panic!("{problem}"),
        )
        .expect("it can be heard");
        let begun = Instant::now();
        capture.play().expect("it listens");
        std::thread::sleep(Duration::from_secs(8));
        capture.pause();
        let expected = begun.elapsed().as_secs_f64() * f64::from(SAMPLE_RATE);
        let share = heard.load(Ordering::SeqCst) as f64 / expected;
        println!("{:.1} % of the sound arrived", share * 100.0);
        assert!(share > 0.95, "{share}");
    }
}
