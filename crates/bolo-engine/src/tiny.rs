//! Telegram's TinyASR: Zipformer models of about 32 MB for a few related
//! languages each, run on the processor by the tinyasr library that is built
//! into Bolo. Unlike transcribe.cpp, nothing has to be downloaded for it but the
//! model.
//!
//! A model is a `.tzf.gz` file. The library also needs Silero's voice detection
//! as ONNX, to find the pauses in a piece of speech. Both are unpacked in memory,
//! so the files stay as they were downloaded and their checksums still match.

use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::GzDecoder;

use crate::engine::{EngineError, RunOptions, Segment, Transcript};

/// A TinyASR model in memory.
pub struct Tiny {
    models: tinyasr::Models,
    /// The codes of the languages the model knows, such as `en` or `ur`.
    languages: Vec<String>,
}

impl Tiny {
    /// Whether `path` is a TinyASR model, packed or not.
    pub fn is_model(path: &Path) -> bool {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        name.ends_with(".tzf.gz") || name.ends_with(".tzf")
    }

    /// `voice` is `silero_vad.onnx`, packed or not.
    pub fn load(model: &Path, voice: &Path, threads: usize) -> Result<Self, EngineError> {
        let recognizer = read(model)?;
        let detector = read(voice)?;
        let mut models = tinyasr::Models::load(tinyasr::Files {
            asr: &recognizer,
            vad: &detector,
        })
        .map_err(|message| failed(model, message))?;
        models.set_threads(threads.max(1));
        let languages = models.langs().into_iter().map(str::to_owned).collect();
        Ok(Self { models, languages })
    }

    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    /// Transcribe a piece of speech, stopping between its sentences once `cancel`
    /// becomes true. TinyASR always adds punctuation and capital letters. Where
    /// the audio ends inside a sentence, its guess whether the speaker had
    /// finished gives a full stop or "..." ([`close`]).
    pub fn run(
        &self,
        samples: &[f32],
        options: &RunOptions,
        cancel: &AtomicBool,
    ) -> Result<Transcript, EngineError> {
        let mut transcription = self.transcription(options.language.as_deref())?;
        // Names and words of the user's vocabulary.
        let phrases: Vec<&str> = options
            .prompt
            .as_deref()
            .unwrap_or_default()
            .split(", ")
            .map(str::trim)
            .filter(|phrase| !phrase.is_empty())
            .collect();
        if !phrases.is_empty() {
            transcription.set_context_phrases(&phrases, 0.0);
        }
        transcription.push(samples);
        transcription.finish();
        let language = transcription.lang().to_owned();
        let mut segments = Vec::new();
        for words in transcription.by_ref() {
            if cancel.load(Ordering::Relaxed) {
                return Err(EngineError::Cancelled);
            }
            segments.extend(segment(&words));
        }
        Ok(Transcript {
            text: segments
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            language,
            segments,
            encode_ms: 0.0,
            decode_ms: 0.0,
        })
    }

    /// TinyASR writes in exactly one language: the one asked for, or else the
    /// first of the model.
    fn transcription(&self, language: Option<&str>) -> Result<tinyasr::Transcription<'_>, EngineError> {
        let first = self.languages.first().map_or("", String::as_str);
        language
            .and_then(|language| {
                tinyasr::Transcription::new(&self.models, language, tinyasr::DEFAULT_BEAM).ok()
            })
            .map_or_else(
                || tinyasr::Transcription::new(&self.models, first, tinyasr::DEFAULT_BEAM),
                Ok,
            )
            .map_err(|message| EngineError::Failed {
                action: "transcribing".into(),
                message,
            })
    }
}

/// The words of one sentence as a segment, with times in milliseconds.
fn segment(words: &[tinyasr::Word]) -> Option<Segment> {
    let (first, last) = (words.first()?, words.last()?);
    let mut text = String::new();
    for word in words {
        // Some scripts are written without spaces between their words.
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(word.text.trim());
    }
    let text = text.trim().to_owned();
    (!text.is_empty()).then(|| Segment {
        start_ms: (first.start * 1_000.0).round() as i64,
        end_ms: (last.end * 1_000.0).round() as i64,
        text,
    })
}

/// A sentence that the speaker has finished ends with a full stop, in the
/// script it is written in, instead of the "..." of one that goes on. At the end
/// of a dictation it has finished.
pub fn close(sentence: &str) -> String {
    let Some(open) = sentence.strip_suffix("...") else {
        return sentence.to_owned();
    };
    let script = open.chars().rev().find(|letter| letter.is_alphanumeric());
    let full_stop = match script {
        Some('\u{0600}'..='\u{06ff}' | '\u{0750}'..='\u{077f}') => '۔',
        Some('\u{0900}'..='\u{097f}') => '।',
        _ => '.',
    };
    format!("{}{full_stop}", open.trim_end_matches(['.', ' ']))
}

/// A file as it is used: unpacked if it was packed with gzip.
fn read(path: &Path) -> Result<Vec<u8>, EngineError> {
    let bytes = std::fs::read(path).map_err(|_| EngineError::ModelMissing(path.to_path_buf()))?;
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Ok(bytes);
    }
    let mut unpacked = Vec::with_capacity(bytes.len() * 2);
    GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut unpacked)
        .map_err(|error| failed(path, &error.to_string()))?;
    Ok(unpacked)
}

fn failed(path: &Path, message: &str) -> EngineError {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    EngineError::Failed {
        action: format!("loading {name}"),
        message: format!("{message}. Delete the model in Models and download it again."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: f32, end: f32) -> tinyasr::Word {
        tinyasr::Word {
            text: text.into(),
            start,
            end,
            join: false,
        }
    }

    #[test]
    fn a_sentence_becomes_a_segment_with_its_times() {
        let words = [
            word("Kal", 0.42, 0.6),
            word("meeting", 0.6, 1.1),
            word("hai.", 1.1, 1.38),
        ];
        let segment = segment(&words).unwrap();
        assert_eq!(segment.text, "Kal meeting hai.");
        assert_eq!((segment.start_ms, segment.end_ms), (420, 1_380));
        assert!(super::segment(&[]).is_none());
    }

    #[test]
    fn a_finished_sentence_gets_a_full_stop_in_its_own_script() {
        assert_eq!(close("Thank you..."), "Thank you.");
        assert_eq!(close("شکریہ..."), "شکریہ۔");
        assert_eq!(close("धन्यवाद..."), "धन्यवाद।");
        assert_eq!(close("Kya aap aa rahe hain?"), "Kya aap aa rahe hain?");
        assert_eq!(close("Theek hai."), "Theek hai.");
    }

    #[test]
    fn models_are_known_by_their_name() {
        assert!(Tiny::is_model(Path::new(r"C:\models\en-ru-uk.tzf.gz")));
        assert!(Tiny::is_model(Path::new("hi-mr-ur.TZF")));
        assert!(!Tiny::is_model(Path::new("whisper-roman-urdu-Q5_K_M.gguf")));
        assert!(!Tiny::is_model(Path::new("silero_vad.onnx.gz")));
    }

    #[test]
    fn a_damaged_file_says_what_to_do() {
        let file = std::env::temp_dir().join(format!("bolo-tiny-{}.tzf.gz", std::process::id()));
        std::fs::write(&file, [0x1f, 0x8b, 0, 1, 2, 3]).unwrap();
        let error = Tiny::load(&file, &file, 1).err().unwrap().to_string();
        std::fs::remove_file(&file).unwrap();
        assert!(error.contains("download it again"), "{error}");
        let missing = Tiny::load(Path::new("no-such.tzf.gz"), Path::new("none.onnx"), 1);
        assert!(matches!(missing, Err(EngineError::ModelMissing(_))));
    }
}
