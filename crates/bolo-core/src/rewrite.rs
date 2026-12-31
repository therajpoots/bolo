//! From what was heard to what gets inserted.
//!
//! Whatever goes wrong here, the transcript itself always comes out: a dead,
//! slow or misbehaving language model never costs the user their words.

use std::time::Duration;

use serde::Serialize;

use crate::config::LlmConfig;
use crate::guard;
use crate::llm::{Completion, Lane, LlmClient, LlmError};
use crate::modes::{ContextSource, Mode, ModeKind};
use crate::vocabulary::Vocabulary;
use crate::{calendar, language, numbers, prompt};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub text: String,
    /// The language model's version is in use.
    pub rewritten: bool,
    /// Why the transcript was used unchanged, for the overlay and the history.
    pub notice: Option<String>,
    pub rewrite_ms: i64,
    /// How fast the model wrote, or at most wrote if it was not done in time.
    pub tokens_per_second: Option<u32>,
}

/// Turn a transcript into the final text for `mode`. `model` is the language
/// model to use, or the reason there is none right now.
pub fn finish(
    heard: &str,
    context: Option<&str>,
    mode: &Mode,
    vocabulary: &Vocabulary,
    settings: &LlmConfig,
    model: Result<&LlmClient, LlmError>,
) -> Outcome {
    let transcript = vocabulary.apply(heard.trim());
    let as_heard = |notice: Option<String>, rewrite_ms: i64| Outcome {
        text: transcript.clone(),
        notice,
        rewrite_ms,
        ..Outcome::default()
    };
    if transcript.is_empty() || mode.kind == ModeKind::Raw {
        return as_heard(None, 0);
    }
    // "Haan" or "ok thanks" has nothing to fix; do not make the user wait.
    if mode.kind == ModeKind::Fix && transcript.split_whitespace().count() <= 2 {
        return Outcome {
            text: capitalized(&transcript),
            ..as_heard(None, 0)
        };
    }
    if mode.context == ContextSource::Selection && context.is_none_or(|text| text.trim().is_empty()) {
        return as_heard(
            Some("No text was selected, so what you said was inserted as it is.".into()),
            0,
        );
    }
    let model = match model {
        Ok(model) => model,
        Err(reason) => return as_heard(Some(not_rewritten(&reason.to_string())), 0),
    };
    // A model that only cleans up is asked its own way, and only to tidy.
    let cleanup = match model.cleanup_model() {
        Some((spec, style)) => match prompt::destination(mode) {
            Some(destination) => Some((style, destination)),
            None => {
                let reason = format!(
                    "{} only cleans up. {} needs a model such as Qwen3.5 2B, see Models",
                    spec.name, mode.name
                );
                return as_heard(Some(not_rewritten(&reason)), 0);
            }
        },
        None => None,
    };

    // Where words may change, small models get Urdu numbers and days wrong.
    let speech = match mode.kind {
        _ if cleanup.is_some() => transcript.clone(),
        // What stays in Roman Urdu keeps its "jumme ko", and so does an order
        // that is about another text.
        ModeKind::Rewrite if mode.keep_language || context.is_some() => numbers::to_digits(&transcript),
        ModeKind::Rewrite => calendar::to_english(&numbers::to_digits(&transcript)),
        _ => transcript.clone(),
    };
    // Tidying needs about as much room as the speech.
    let kind = if cleanup.is_some() {
        ModeKind::Fix
    } else {
        mode.kind
    };
    let limit = prompt::max_tokens(kind, &speech, context);
    let timeout = patience(settings.timeout_ms, &speech);
    let ask = |mode: &Mode, lane, timeout| {
        let messages = match cleanup {
            Some((style, destination)) => prompt::cleanup(style, destination, vocabulary, &speech),
            None => prompt::rewrite(mode, vocabulary, settings.strict, &speech, context),
        };
        model.complete(&messages, limit, lane, timeout)
    };
    // `asked` is the mode as the model was shown it, with or without examples.
    let judge = |asked: &Mode, reply: &Completion| -> Result<String, String> {
        if reply.truncated {
            return Err("the reply was cut short".into());
        }
        if cleanup.is_some() {
            if settings.strict && language::is_translated(&speech, &reply.text) {
                return Err("the rewrite was translated".into());
            }
            return guard::review_cleanup(&speech, &reply.text, settings.strict)
                .map_err(|reason| reason.to_string());
        }
        let context = context.unwrap_or_default();
        let copied =
            guard::copied_from_examples(&asked.examples, &format!("{speech} {context}"), &reply.text);
        if settings.strict && mode.kind == ModeKind::Rewrite && !copied.is_empty() {
            return Err(format!(
                "the rewrite contains words from an example: {}",
                copied.join(", ")
            ));
        }
        if settings.strict && mode.keep_language && language::is_translated(&speech, &reply.text) {
            return Err("the rewrite was translated".into());
        }
        guard::review(mode.kind, &speech, context, &reply.text, settings.strict)
            .map_err(|reason| reason.to_string())
    };

    let mut reply = match ask(mode, Lane::Dictation, timeout) {
        Ok(reply) => reply,
        Err(error) => {
            let mut outcome = as_heard(Some(not_rewritten(&error.to_string())), 0);
            if let LlmError::TimedOut(_) = error {
                let needed = speech.chars().count() / CHARACTERS_PER_TOKEN;
                outcome.rewrite_ms = timeout.as_millis() as i64;
                outcome.tokens_per_second = Some((needed as f32 / timeout.as_secs_f32()) as u32);
            }
            return outcome;
        }
    };
    let mut verdict = judge(mode, &reply);
    // Its own prompt has no examples to leave out.
    if verdict.is_err() && !mode.examples.is_empty() && cleanup.is_none() {
        // Without the examples the answer is a different one. The other lane
        // keeps the usual prompt cached for the next dictation.
        let without_examples = Mode {
            examples: Vec::new(),
            ..mode.clone()
        };
        let left = timeout.saturating_sub(reply.elapsed);
        if let Ok(second) = ask(&without_examples, Lane::Background, left) {
            reply.elapsed += second.elapsed;
            verdict = judge(&without_examples, &second).or(verdict);
        }
    }

    let rewrite_ms = reply.elapsed.as_millis() as i64;
    let tokens_per_second = reply.tokens_per_second;
    match verdict {
        Ok(text) => Outcome {
            // The model may undo a preferred spelling; put it back.
            text: vocabulary.apply(&text),
            rewritten: true,
            notice: None,
            rewrite_ms,
            tokens_per_second,
        },
        Err(reason) => Outcome {
            tokens_per_second,
            ..as_heard(Some(not_rewritten(&reason)), rewrite_ms)
        },
    }
}

/// Roughly, for Roman Urdu.
const CHARACTERS_PER_TOKEN: usize = 2;

/// The time in the settings is meant for a few sentences. A page takes longer to
/// write, even on a fast computer.
fn patience(timeout_ms: u32, transcript: &str) -> Duration {
    const A_FEW_SENTENCES: usize = 600;
    const MS_PER_CHARACTER: u64 = 25;
    let more = transcript.chars().count().saturating_sub(A_FEW_SENTENCES) as u64;
    let timeout = u64::from(timeout_ms);
    Duration::from_millis((timeout + more * MS_PER_CHARACTER).min(timeout * 3))
}

fn not_rewritten(reason: &str) -> String {
    format!("Exact words used: {}.", reason.trim_end_matches('.'))
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Endpoint;
    use crate::modes;
    use crate::net::Reach;
    use crate::testing::{serve, serve_recording};
    use std::sync::{Arc, Mutex};

    const SPOKEN: &str = "kya tum ne kal wali file bhej di thi ya nahi";

    fn mode(id: &str) -> Mode {
        modes::built_in().into_iter().find(|mode| mode.id == id).unwrap()
    }

    /// A language model that always says the same thing.
    fn model_saying(reply: &str) -> LlmClient {
        let body = serde_json::json!({
            "choices": [{ "message": { "content": reply }, "finish_reason": "stop" }]
        });
        let url = serve("200 OK", body.to_string(), Duration::ZERO);
        LlmClient::new(Endpoint::LlamaCpp { url, api_key: None }, Reach::Loopback)
    }

    fn run(id: &str, spoken: &str, reply: &str) -> Outcome {
        let model = model_saying(reply);
        finish(
            spoken,
            None,
            &mode(id),
            &Vocabulary::default(),
            &LlmConfig::default(),
            Ok(&model),
        )
    }

    #[test]
    fn a_good_rewrite_is_used() {
        let outcome = run(
            modes::CLEAN,
            SPOKEN,
            "Kya tum ne kal wali file bhej di thi ya nahi?",
        );
        assert_eq!(outcome.text, "Kya tum ne kal wali file bhej di thi ya nahi?");
        assert!(outcome.rewritten && outcome.notice.is_none());
    }

    #[test]
    fn a_translation_is_only_used_where_it_is_wanted() {
        let spoken = "mujhe ye design pasand nahi aaya";
        let written = "I did not like this design.";
        assert_eq!(run(modes::ENGLISH, spoken, written).text, written);
        let email = run(modes::EMAIL, spoken, written);
        assert_eq!(email.text, spoken);
        assert!(email.notice.unwrap().contains("translated"));
    }

    #[test]
    fn a_second_answer_cannot_have_copied_what_it_was_not_shown() {
        let mut mode = mode(modes::ENGLISH);
        mode.examples = vec![crate::modes::Example::new(
            "find the blue ladder",
            "Find the blue ladder.",
        )];
        let model = model_saying("Find the report.");
        let outcome = finish(
            "report dhoondo zara",
            None,
            &mode,
            &Vocabulary::default(),
            &LlmConfig::default(),
            Ok(&model),
        );
        assert_eq!(outcome.text, "Find the report.", "{:?}", outcome.notice);
    }

    #[test]
    fn a_wrong_number_is_not_used() {
        let spoken = "launch dus tareekh ko hoga";
        let wrong = run(modes::ENGLISH, spoken, "The launch is on the 2nd.");
        assert_eq!(wrong.text, spoken);
        assert!(wrong.notice.unwrap().contains("number"));
        let right = run(modes::ENGLISH, spoken, "The launch is on the 10th.");
        assert_eq!(right.text, "The launch is on the 10th.");
    }

    #[test]
    fn a_wrong_day_is_not_used() {
        let spoken = "meeting jumme ko das baje hai";
        let wrong = run(modes::ENGLISH, spoken, "The meeting is on Thursday at 10.");
        assert_eq!(wrong.text, spoken);
        assert!(wrong.notice.unwrap().contains("Thursday"));
        let right = run(modes::ENGLISH, spoken, "The meeting is on Friday at 10.");
        assert!(right.rewritten, "{:?}", right.notice);
    }

    #[test]
    fn long_texts_get_more_time() {
        assert_eq!(patience(12_000, "salam"), Duration::from_secs(12));
        assert_eq!(patience(12_000, &"a".repeat(800)), Duration::from_secs(17));
        assert_eq!(patience(12_000, &"a".repeat(9_000)), Duration::from_secs(36));
    }

    #[test]
    fn the_speed_is_known_even_if_the_model_was_too_slow() {
        let body = serde_json::json!({
            "choices": [{ "message": { "content": "Too late." }, "finish_reason": "stop" }]
        });
        let url = serve("200 OK", body.to_string(), Duration::from_secs(3));
        let model = LlmClient::new(Endpoint::LlamaCpp { url, api_key: None }, Reach::Loopback);
        let settings = LlmConfig {
            timeout_ms: 1_000,
            ..LlmConfig::default()
        };
        let mode = mode(modes::CLEAN);
        let outcome = finish(SPOKEN, None, &mode, &Vocabulary::default(), &settings, Ok(&model));
        assert_eq!(outcome.text, SPOKEN);
        assert_eq!(outcome.rewrite_ms, 1_000);
        assert_eq!(outcome.tokens_per_second, Some(22), "44 characters in a second");
    }

    #[test]
    fn an_answer_is_not_used() {
        let outcome = run(
            modes::CLEAN,
            SPOKEN,
            "Haan, main ne file kal raat ko email kar di thi aap ko.",
        );
        assert_eq!(outcome.text, SPOKEN);
        assert!(outcome.notice.unwrap().starts_with("Exact words used"));
    }

    #[test]
    fn an_unreachable_model_falls_back_to_the_transcript() {
        let outcome = finish(
            SPOKEN,
            None,
            &mode(modes::EMAIL),
            &Vocabulary::default(),
            &LlmConfig::default(),
            Err(LlmError::Unreachable("http://127.0.0.1:11434".into())),
        );
        assert_eq!(outcome.text, SPOKEN);
        assert!(!outcome.rewritten);
        assert!(outcome.notice.unwrap().contains("no language model is running"));
    }

    #[test]
    fn raw_mode_never_calls_the_model_but_applies_your_rules() {
        let mut vocabulary = Vocabulary::default();
        vocabulary.replacements.push(crate::vocabulary::Replacement {
            from: "cargo dot toml".into(),
            to: "Cargo.toml".into(),
            match_case: false,
        });
        let outcome = finish(
            "open cargo dot toml",
            None,
            &mode(modes::RAW),
            &vocabulary,
            &LlmConfig::default(),
            Err(LlmError::Loading),
        );
        assert_eq!(outcome.text, "open Cargo.toml");
        assert!(outcome.notice.is_none(), "not a fallback");
    }

    #[test]
    fn very_short_speech_skips_the_model() {
        let outcome = finish(
            "haan theek",
            None,
            &mode(modes::CLEAN),
            &Vocabulary::default(),
            &LlmConfig::default(),
            Err(LlmError::Loading),
        );
        assert_eq!(outcome.text, "Haan theek");
        assert!(outcome.notice.is_none());
    }

    #[test]
    fn editing_without_a_selection_explains_itself() {
        let outcome = run(modes::EDIT, "make it shorter", "irrelevant");
        assert_eq!(outcome.text, "make it shorter");
        assert!(outcome.notice.unwrap().contains("No text was selected"));
    }

    /// A model that only cleans up and always says the same thing, and what
    /// it was sent.
    fn cleanup_model_saying(id: &str, reply: &str) -> (LlmClient, Arc<Mutex<Vec<String>>>) {
        let body = serde_json::json!({
            "choices": [{ "message": { "content": reply }, "finish_reason": "stop" }]
        });
        let (url, requests) = serve_recording("200 OK", body.to_string());
        let spec = crate::catalog::find(id).unwrap();
        let model = LlmClient::new(Endpoint::LlamaCpp { url, api_key: None }, Reach::Loopback).running(spec);
        (model, requests)
    }

    #[test]
    fn a_cleanup_model_is_asked_its_own_way() {
        let (model, requests) = cleanup_model_saying("s1-mini", "I need to send the report by Thursday.");
        let spoken = "so um i need to send the the report by friday no wait make that thursday";
        let settings = LlmConfig::default();
        let outcome = finish(
            spoken,
            None,
            &mode(modes::EMAIL),
            &Vocabulary::default(),
            &settings,
            Ok(&model),
        );
        assert_eq!(
            outcome.text, "I need to send the report by Thursday.",
            "{:?}",
            outcome.notice
        );
        assert!(outcome.rewritten);
        let request = requests.lock().unwrap()[0].clone();
        assert!(request.contains("[Context: email]"), "{request}");
        assert!(!request.contains("<speech>"), "{request}");
    }

    #[test]
    fn a_cleanup_model_is_not_asked_to_translate() {
        let (model, requests) = cleanup_model_saying("quill-0.8b", "Anything.");
        let settings = LlmConfig::default();
        let outcome = finish(
            SPOKEN,
            None,
            &mode(modes::ENGLISH),
            &Vocabulary::default(),
            &settings,
            Ok(&model),
        );
        assert_eq!(outcome.text, SPOKEN);
        assert!(outcome.notice.unwrap().contains("only cleans up"));
        assert!(requests.lock().unwrap().is_empty(), "nothing was asked");
    }
}
