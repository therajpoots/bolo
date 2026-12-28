//! Short answers to questions from the phone, by the language model on the computer.
//! It is small and has no internet, so it is told what is the case and to admit what
//! it does not know.

use std::time::Duration;

use crate::guard;
use crate::llm::{Lane, LlmClient};
use crate::prompt::Message;

const SYSTEM: &str = "\
You are Bolo, a helper that runs on the user's own Windows computer. The user writes to you from the phone. \
Answer in one to three short sentences, in the language of the question: English, or Roman Urdu for Roman Urdu. \
What is written between <facts> and </facts> is true right now, and it is all you know about the computer, the \
user, the time and the news. You have no internet and cannot look anything up. If the answer needs something \
newer or something you are not sure of, say that you do not know it. Never offer to do something, and never say \
that you did something.";
/// Enough for three sentences.
const MAX_TOKENS: u32 = 220;
const LONGEST: usize = 1_000;

pub fn answer(client: &LlmClient, question: &str, facts: &str, patience: Duration) -> Result<String, String> {
    let question = question.trim();
    if question.chars().count() > LONGEST {
        return Err("That question is too long for me.".into());
    }
    let conversation = [
        Message::new("system", SYSTEM),
        Message::new(
            "user",
            format!(
                "<facts>\n{}\n</facts>\n\n{question}",
                facts.replace("</facts>", "")
            ),
        ),
    ];
    let reply = client
        .complete(&conversation, MAX_TOKENS, Lane::Background, patience)
        .map_err(|problem| format!("I cannot answer that right now: {problem}."))?;
    let text = guard::strip_wrapping(&reply.text);
    let text = text.trim();
    // A sentence that was cut off says something else.
    let whole = if reply.truncated {
        text.rfind(['.', '!', '?']).map_or("", |end| &text[..=end])
    } else {
        text
    };
    if whole.is_empty() {
        return Err("I do not know that.".into());
    }
    Ok(whole.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Endpoint;
    use crate::net::Reach;

    #[test]
    fn a_sentence_that_was_cut_off_is_left_out() {
        let ask = |content: &str, reason: &str| {
            let reply = serde_json::json!({
                "choices": [{ "message": { "content": content }, "finish_reason": reason }]
            });
            let url = crate::testing::serve("200 OK", reply.to_string(), Duration::ZERO);
            let client = LlmClient::new(Endpoint::LlamaCpp { url, api_key: None }, Reach::Loopback);
            answer(
                &client,
                "what is the capital of France?",
                "It is Monday.",
                Duration::from_secs(5),
            )
        };
        assert_eq!(ask("Paris.", "stop"), Ok("Paris.".into()));
        assert_eq!(ask("Paris. It lies on the", "length"), Ok("Paris.".into()));
        assert!(ask("It lies on the", "length").is_err());
        assert!(ask("", "stop").is_err());
    }
}
