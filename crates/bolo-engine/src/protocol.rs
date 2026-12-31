//! Messages between Bolo and a speech worker, over the worker's stdin/stdout.
//!
//! A frame is two little-endian lengths, a JSON header and optional audio
//! (`f32` samples). Pipes were chosen over a socket so no port is ever opened.

use std::io::{self, Read, Write};
use std::path::PathBuf;

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::engine::{RunOptions, Segment, SpeakerTurn};

/// Larger frames mean the stream is out of step.
const MAX_HEADER: u32 = 16 << 20;
const MAX_PAYLOAD: u32 = 256 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceChoice {
    /// A discrete GPU with room for the model, otherwise the CPU.
    #[default]
    Auto,
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadRequest {
    pub engine: PathBuf,
    pub model: PathBuf,
    /// Silero voice detection. Without it a loudness detector is used.
    pub voice_model: Option<PathBuf>,
    /// Silero voice detection as ONNX, which a TinyASR model needs as well.
    #[serde(default)]
    pub onnx_voice_model: Option<PathBuf>,
    pub device: DeviceChoice,
    pub threads: usize,
    pub window_seconds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Load(LoadRequest),
    /// Start a stream of audio. `live` streams are transcribed during pauses.
    Begin {
        id: u64,
        live: bool,
        drafts: bool,
        options: RunOptions,
        /// Times in milliseconds at which another person takes over. Nobody's
        /// words end up in the same segment as someone else's.
        #[serde(default)]
        turns: Vec<i64>,
    },
    /// Carries samples as its payload.
    Audio {
        id: u64,
    },
    Finish {
        id: u64,
    },
    Cancel {
        id: u64,
    },
    /// Hold back new work, so live dictation gets the whole computer.
    Pause {
        paused: bool,
    },
    /// Find out who speaks when in a 16 kHz mono WAV file.
    Speakers {
        id: u64,
        engine: PathBuf,
        model: PathBuf,
        audio: PathBuf,
        threads: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    EngineMissing,
    ModelMissing,
    OutOfMemory,
    Device,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Loaded {
        architecture: String,
        device: String,
        window_seconds: u32,
        load_ms: u64,
        /// Why the CPU is used although there is a GPU.
        notice: Option<String>,
        /// The GPU was full. It is worth looking again later.
        waits_for_gpu: bool,
    },
    /// Text so far, for the live preview.
    Partial {
        id: u64,
        text: String,
    },
    /// A finished piece. Files and meetings are built from these.
    Piece {
        id: u64,
        segments: Vec<Segment>,
        processed_ms: i64,
    },
    /// Audio of a file that is waiting to be transcribed. The sender pauses
    /// while this is large.
    Backlog {
        id: u64,
        waiting_ms: i64,
    },
    Done {
        id: u64,
        text: String,
        segments: Vec<Segment>,
        audio_ms: i64,
        /// Time from `Finish` to this event: what the user waited for.
        wait_ms: u64,
        compute_ms: u64,
    },
    Cancelled {
        id: u64,
    },
    Speakers {
        id: u64,
        turns: Vec<SpeakerTurn>,
    },
    Failed {
        id: Option<u64>,
        kind: FailureKind,
        message: String,
    },
    /// Sent by the client side when the process ends.
    Exited {
        code: Option<i32>,
    },
}

pub fn write_frame<T: Serialize>(output: &mut impl Write, message: &T, samples: &[f32]) -> io::Result<()> {
    let header = serde_json::to_vec(message)?;
    output.write_all(&(header.len() as u32).to_le_bytes())?;
    output.write_all(&((samples.len() * 4) as u32).to_le_bytes())?;
    output.write_all(&header)?;
    if !samples.is_empty() {
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        output.write_all(&bytes)?;
    }
    output.flush()
}

/// Read one frame, or `None` at the end of the stream.
pub fn read_frame<T: DeserializeOwned>(input: &mut impl Read) -> io::Result<Option<(T, Vec<f32>)>> {
    let mut lengths = [0u8; 8];
    match input.read_exact(&mut lengths) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let header_length = u32::from_le_bytes([lengths[0], lengths[1], lengths[2], lengths[3]]);
    let payload_length = u32::from_le_bytes([lengths[4], lengths[5], lengths[6], lengths[7]]);
    if header_length > MAX_HEADER || payload_length > MAX_PAYLOAD || payload_length % 4 != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged message"));
    }
    let mut header = vec![0u8; header_length as usize];
    input.read_exact(&mut header)?;
    let mut payload = vec![0u8; payload_length as usize];
    input.read_exact(&mut payload)?;
    let samples = payload
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .collect();
    Ok(Some((serde_json::from_slice(&header)?, samples)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_a_round_trip_back_to_back() {
        let mut stream = Vec::new();
        write_frame(
            &mut stream,
            &Request::Audio { id: 7 },
            &[0.5, -1.0, f32::MIN_POSITIVE],
        )
        .unwrap();
        write_frame(&mut stream, &Request::Finish { id: 7 }, &[]).unwrap();
        let mut input = stream.as_slice();
        let (first, samples) = read_frame::<Request>(&mut input).unwrap().unwrap();
        assert!(matches!(first, Request::Audio { id: 7 }));
        assert_eq!(samples, vec![0.5, -1.0, f32::MIN_POSITIVE]);
        let (second, samples) = read_frame::<Request>(&mut input).unwrap().unwrap();
        assert!(matches!(second, Request::Finish { id: 7 }) && samples.is_empty());
        assert!(read_frame::<Request>(&mut input).unwrap().is_none());
    }

    #[test]
    fn garbage_is_an_error_not_a_huge_allocation() {
        let garbage = [0xffu8; 64];
        assert!(read_frame::<Request>(&mut garbage.as_slice()).is_err());
    }
}
