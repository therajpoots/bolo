//! Meeting notes from a transcript, in steps small enough for a small model.
//!
//! Asked for everything at once, a light model gives tasks to the wrong person
//! and leaves half of them out. It does well with a few turns at a time, in
//! English and with names instead of "I". So each part of the transcript is
//! translated and gets notes of its own, and Bolo itself puts them together.

use std::fmt;
use std::time::Duration;

use crate::history::TimedText;
use crate::language::{self, Language};
use crate::llm::{Lane, LlmClient, LlmError};
use crate::modes::MEETING_NOTES_PROMPT;
use crate::prompt::Message;
use crate::{calendar, guard, numbers};

/// The user in a transcript.
pub const ME: &str = "Me";
/// Everybody else, as long as they are not told apart.
pub const THEM: &str = "Them";
/// The same two for the language model, which does not take pronouns for names.
const HOST: &str = "Host";
const OTHERS: &str = "Others";

/// Turns in one part, and characters.
const TURNS: usize = 8;
const PART: usize = 1_400;
/// Characters that fit into one request, about 3,000 tokens of Roman Urdu.
const LARGEST: usize = 6_500;
const STEP_TIMEOUT: Duration = Duration::from_secs(240);

const TRANSLATION_PROMPT: &str = "\
You translate a meeting transcript into simple English. The transcript mixes Urdu and English.
Translate every line by itself, in the same order. Start it with the same name and a colon.
Keep who does what: \"main kar doon ga\" is \"I will do it\", \"aap kar lein\" is \"you do it\". \
\"kal\" is tomorrow when the sentence is about the future.
Leave nothing out and add nothing. Write only the translated lines.";
const TRANSLATION_EXAMPLE: (&str, &str) = (
    "\
Speaker 1: salam kal wali file mil gayi
{me}: haan mil gayi main aaj raat tak dekh loon ga aur Ali ko bhi bhej doon ga
Speaker 2: invoice abhi nahi aaya client se poochna pare ga
Speaker 1: aap pooch lein meeting Monday ko 3 baje rakhte hain",
    "\
Speaker 1: Hello. I got yesterday's file.
{me}: Yes, I got it too. I will look at it by tonight, and I will send it to Ali as well.
Speaker 2: The invoice has not come yet. We need to ask the client.
Speaker 1: Please ask them. Let us have the meeting on Monday at 3.",
);

/// Goes with the prompt that comes with Bolo.
const NOTES_EXAMPLE: (&str, &str) = (
    "\
Speaker 1: The brochure is ready. Should it be blue or red?
{me}: Let us take blue.
Speaker 2: Who will call the printer?
{me}: {me} will call the printer tomorrow. Speaker 2, can you send the pictures?
Speaker 2: Yes, Speaker 2 will send them.
Speaker 1: How many copies do we need?
Speaker 2: We do not know yet. The sales team has not answered.",
    "\
## Summary
The brochure is ready and will be blue. The printer gets a call, and the pictures will be sent. \
How many copies are needed is still open.

## Decisions
- The brochure will be blue.

## Action items
- [ ] **{me}**: Call the printer (tomorrow)
- [ ] **Speaker 2**: Send the pictures

## Open questions
- How many copies are needed? The sales team has not answered yet.",
);
/// Words of the request and its example. If nobody said them, then what has one
/// of them is not about the meeting.
const FOREIGN_WORDS: [&str; 5] = ["brochure", "printer", "copies", "sales team", "transcript"];

const SUMMARY_PROMPT: &str = "\
You get short notes on the parts of one meeting, in order. Write a summary of the whole meeting in \
English: two to five sentences on what was discussed and concluded.
Use only what is in the notes. Never invent names, dates or numbers. Write only the summary.";

const FACTS_PROMPT: &str = "\
You extract facts from one part of a meeting transcript.
Write short English bullets: what was discussed, what was decided, and every task with who does it \
and by when, if that was said.
Use only what is in the transcript. Never guess names, dates or numbers. Write only the bullets.";

/// What the user is called in notes: the name they chose, or that of their
/// account.
pub fn own_name(chosen: &str) -> String {
    let chosen = chosen.trim();
    if chosen.is_empty() {
        account_name().unwrap_or_else(|| ME.to_owned())
    } else {
        chosen.to_owned()
    }
}

/// The name of the account on this computer, if it is that of a person.
pub fn account_name() -> Option<String> {
    let account = std::env::var("USERNAME").or_else(|_| std::env::var("USER"));
    person(&account.ok()?)
}

fn person(account: &str) -> Option<String> {
    const NOBODY: &[&str] = &[
        "acer",
        "admin",
        "administrator",
        "asus",
        "default",
        "dell",
        "desktop",
        "guest",
        "home",
        "laptop",
        "lenovo",
        "local",
        "office",
        "owner",
        "root",
        "runneradmin",
        "test",
        "user",
        "users",
        "windows",
        "work",
    ];
    let account = account.trim();
    let is_name = account.chars().count() > 2
        && account
            .chars()
            .all(|character| character.is_alphabetic() || matches!(character, ' ' | '.' | '-' | '\''))
        && !NOBODY.contains(&account.to_lowercase().as_str());
    is_name.then(|| {
        let mut name = String::with_capacity(account.len());
        for character in account.chars() {
            if name.is_empty() || name.ends_with(' ') {
                name.extend(character.to_uppercase());
            } else {
                name.push(character);
            }
        }
        name
    })
}

/// The notes after somebody has been given a name.
pub fn renamed(notes: &str, from: &str, to: &str) -> String {
    replace_words(notes, if from == THEM { OTHERS } else { from }, to)
}

/// Write notes for a meeting. `prompt` is the one from the settings, `me` the
/// name of the user. `progress` receives values from 0.0 to 1.0.
pub fn write(
    segments: &[TimedText],
    prompt: &str,
    me: &str,
    model: &LlmClient,
    mut progress: impl FnMut(f32),
) -> Result<String, LlmError> {
    model.general_needed()?;
    let name = if me == ME { HOST } else { me };
    let turns = turns(segments, name);
    let said = joined(&turns);
    let parts = parts(turns);
    // Translating takes about as long as writing notes.
    let steps = (parts.len() * 2 + usize::from(parts.len() > 1)) as f32;
    let mut done = 0.0;
    let mut step = || {
        done += 1.0;
        progress(done / steps);
    };

    let is_default = prompt.trim() == MEETING_NOTES_PROMPT;
    let prompt = prompt.replace(&format!("\"{ME}\""), &format!("\"{name}\""));
    let mut english = Vec::new();
    let mut notes = Notes::default();
    for part in parts {
        let part = in_english(part, name, model)?;
        step();
        if is_default {
            notes.add(of_part(&part, &prompt, name, model)?);
            step();
        }
        english.push(joined(&part));
    }
    let mut written = if is_default {
        if notes.summaries.len() > 1 {
            notes.summaries = vec![summary(std::mem::take(&mut notes.summaries), model)?];
        }
        notes.to_string()
    } else {
        with_own_prompt(english, &prompt, model)?
    };

    let doubtful = guard::doubtful(&said, &written);
    if !doubtful.is_empty() {
        written.push_str(&format!(
            "\n\n> Please check: {} {} not found in the transcript.",
            doubtful.join(", "),
            if doubtful.len() == 1 { "was" } else { "were" }
        ));
    }
    if me == ME {
        written = replace_words(&written, HOST, ME);
    }
    progress(1.0);
    Ok(written)
}

fn ask(
    model: &LlmClient,
    system: &str,
    example: Option<(&str, &str)>,
    request: &str,
    max_tokens: usize,
) -> Result<String, LlmError> {
    let mut messages = vec![Message::new("system", system)];
    if let Some((question, answer)) = example {
        messages.push(Message::new("user", question));
        messages.push(Message::new("assistant", answer));
    }
    messages.push(Message::new("user", request));
    let reply = model.complete(&messages, max_tokens as u32, Lane::Background, STEP_TIMEOUT)?;
    Ok(guard::strip_wrapping(&reply.text))
}

fn wrapped(label: &str, text: &str) -> String {
    format!("<{label}>\n{text}\n</{label}>")
}

/// What one person says before the next one does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Turn {
    speaker: String,
    text: String,
}

impl fmt::Display for Turn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.speaker, self.text)
    }
}

fn joined(turns: &[Turn]) -> String {
    turns.iter().map(Turn::to_string).collect::<Vec<_>>().join("\n")
}

/// The transcript as turns with names. Small models get Urdu numbers and days
/// wrong, so Bolo works those out.
fn turns(segments: &[TimedText], me: &str) -> Vec<Turn> {
    const LONGEST: usize = 500;
    let mut turns: Vec<Turn> = Vec::new();
    for segment in segments {
        let text = calendar::to_english(&numbers::to_digits(segment.text.trim()));
        if text.is_empty() {
            continue;
        }
        let speaker = match segment.speaker.as_str() {
            ME => me,
            THEM => OTHERS,
            "" => "Speaker",
            name => name,
        };
        match turns.last_mut() {
            Some(turn) if turn.speaker == speaker && turn.text.len() + text.len() < LONGEST => {
                turn.text.push(' ');
                turn.text.push_str(&text);
            }
            _ => turns.push(Turn {
                speaker: speaker.to_owned(),
                text,
            }),
        }
    }
    turns
}

/// Groups of turns that the model can keep an overview of.
fn parts(turns: Vec<Turn>) -> Vec<Vec<Turn>> {
    let mut parts: Vec<Vec<Turn>> = Vec::new();
    let mut length = 0;
    for turn in turns {
        length += turn.text.len();
        match parts.last_mut() {
            Some(part) if part.len() < TURNS && length <= PART => part.push(turn),
            _ => {
                length = turn.text.len();
                parts.push(vec![turn]);
            }
        }
    }
    // The goodbyes are not worth a part of their own.
    if parts.len() > 1 && parts.last().is_some_and(|part| part.len() < 3) {
        let rest = parts.pop().unwrap_or_default();
        if let Some(last) = parts.last_mut() {
            last.extend(rest);
        }
    }
    parts
}

/// The same turns in English, with a name in place of "I will". Where the answer
/// does not fit, the original stays: notes can be written from that too, only
/// not as well.
fn in_english(mut turns: Vec<Turn>, me: &str, model: &LlmClient) -> Result<Vec<Turn>, LlmError> {
    let words: String = turns.iter().map(|turn| turn.text.clone() + "\n").collect();
    if language::of(&words) != Some(Language::English) {
        let transcript = joined(&turns);
        let (question, answer) = TRANSLATION_EXAMPLE;
        let reply = ask(
            model,
            TRANSLATION_PROMPT,
            Some((
                &wrapped("transcript", &question.replace("{me}", me)),
                &answer.replace("{me}", me),
            )),
            &wrapped("transcript", &transcript),
            transcript.chars().count() / 2 + 80,
        )?;
        match fitting(&turns, &reply) {
            Some(translated) => turns = translated,
            None if turns.len() > 1 => {
                let rest = turns.split_off(turns.len() / 2);
                let mut english = in_english(turns, me, model)?;
                english.extend(in_english(rest, me, model)?);
                return Ok(english);
            }
            None => {}
        }
    }
    for turn in &mut turns {
        turn.text = with_name(&turn.text, &turn.speaker);
    }
    Ok(turns)
}

/// A translation as turns, if they are the same ones.
fn fitting(turns: &[Turn], translation: &str) -> Option<Vec<Turn>> {
    let lines: Vec<(&str, &str)> = translation
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.split_once(':'))
        .collect::<Option<_>>()?;
    let is_same = lines.len() == turns.len()
        && turns
            .iter()
            .zip(&lines)
            .all(|(turn, (speaker, text))| speaker.trim() == turn.speaker && !text.trim().is_empty());
    is_same.then(|| {
        turns
            .iter()
            .zip(lines)
            .map(|(turn, (_, text))| {
                // Rather no translation than one with a number nobody said.
                let text = if guard::doubtful(&turn.text, text).is_empty() {
                    text.trim()
                } else {
                    &turn.text
                };
                Turn {
                    speaker: turn.speaker.clone(),
                    text: text.to_owned(),
                }
            })
            .collect()
    })
}

/// "I will call him" becomes "Talha will call him". A small model loses track of
/// who "I" is.
fn with_name(text: &str, speaker: &str) -> String {
    const PROMISES: [&str; 6] = [
        "I will",
        "I'll",
        "I\u{2019}ll",
        "I am going to",
        "I'm going to",
        "I\u{2019}m going to",
    ];
    let promise = format!("{speaker} will");
    PROMISES.iter().fold(text.to_owned(), |text, words| {
        replace_words(&text, words, &promise)
    })
}

/// Replace whole words.
fn replace_words(text: &str, words: &str, with: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for (start, _) in text.match_indices(words) {
        let end = start + words.len();
        let is_part_of_a_word =
            text[..start].ends_with(char::is_alphanumeric) || text[end..].starts_with(char::is_alphanumeric);
        if !is_part_of_a_word {
            result.push_str(&text[copied..start]);
            result.push_str(with);
            copied = end;
        }
    }
    result.push_str(&text[copied..]);
    result
}

/// Notes in the sections of `MEETING_NOTES_PROMPT`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Notes {
    /// One for each part, until they are made into one.
    summaries: Vec<String>,
    decisions: Vec<String>,
    tasks: Vec<String>,
    questions: Vec<String>,
}

impl Notes {
    fn read(reply: &str) -> Self {
        let mut notes = Self::default();
        let mut summary = Vec::new();
        let mut section = &mut summary;
        for line in reply.lines().map(str::trim).filter(|line| !line.is_empty()) {
            if line.starts_with('#') {
                let title = line.to_lowercase();
                if title.contains("decision") {
                    section = &mut notes.decisions;
                } else if title.contains("action") {
                    section = &mut notes.tasks;
                } else if title.contains("question") {
                    section = &mut notes.questions;
                }
                continue;
            }
            let words = line
                .trim_matches(|character: char| !character.is_alphanumeric())
                .to_lowercase();
            if words != "none" && !words.starts_with("none recorded") {
                section.push(line.to_owned());
            }
        }
        if !summary.is_empty() {
            notes.summaries.push(summary.join(" "));
        }
        notes
    }

    /// Small models now and then repeat the example or explain what they do.
    fn without_foreign_words(mut self, turns: &[Turn]) -> Self {
        let transcript = joined(turns).to_lowercase();
        let was_said = |text: &str| {
            let text = text.to_lowercase();
            FOREIGN_WORDS
                .iter()
                .all(|word| !text.contains(word) || transcript.contains(word))
        };
        for summary in &mut self.summaries {
            let sentences: Vec<&str> = summary
                .split_inclusive(". ")
                .filter(|sentence| was_said(sentence))
                .collect();
            *summary = sentences.concat().trim().to_owned();
        }
        self.summaries.retain(|summary| !summary.is_empty());
        for list in [&mut self.decisions, &mut self.tasks, &mut self.questions] {
            list.retain(|line| was_said(line));
        }
        self
    }

    /// What somebody will do is a task and not a decision as well.
    fn without_repeated_tasks(mut self, turns: &[Turn]) -> Self {
        let tasks = &self.tasks;
        self.decisions.retain(|decision| {
            !turns.iter().any(|turn| {
                decision.contains(&format!("- {} will ", turn.speaker))
                    && tasks
                        .iter()
                        .any(|task| task.contains(&format!("**{}**", turn.speaker)))
            })
        });
        self
    }

    /// "Talha will call the lab" is a task, also if the model has overlooked it.
    fn with_promises(mut self, turns: &[Turn]) -> Self {
        /// After "will", these are no tasks.
        const NO_TASKS: &[&str] = &["be", "have", "let", "never", "not", "say", "see", "think", "wait"];
        const VAGUE: &[&str] = &[
            "all",
            "also",
            "an",
            "anything",
            "as",
            "ask",
            "at",
            "back",
            "bring",
            "by",
            "call",
            "check",
            "do",
            "everything",
            "find",
            "first",
            "get",
            "give",
            "go",
            "handle",
            "him",
            "if",
            "in",
            "into",
            "it",
            "just",
            "keep",
            "know",
            "let",
            "look",
            "make",
            "me",
            "my",
            "now",
            "of",
            "on",
            "one",
            "or",
            "out",
            "put",
            "send",
            "so",
            "some",
            "something",
            "soon",
            "take",
            "talk",
            "tell",
            "them",
            "then",
            "there",
            "to",
            "today",
            "tomorrow",
            "tonight",
            "too",
            "up",
            "us",
            "we",
            "well",
            "when",
        ];
        for turn in turns {
            let promise = format!("{} will ", turn.speaker);
            let owner = format!("**{}**", turn.speaker);
            for sentence in turn.text.split_inclusive(['.', '!', '?']) {
                if sentence.ends_with('?') {
                    continue;
                }
                for task in sentence.split(&promise).skip(1) {
                    let task = task.trim_end_matches(|character: char| !character.is_alphanumeric());
                    let task = task.trim_end_matches(" and").trim_end_matches(',').trim();
                    let is_task = task
                        .split_whitespace()
                        .next()
                        .is_some_and(|verb| !NO_TASKS.contains(&verb));
                    let is_vague = guard::shared_words(task, "", VAGUE).1 == 0;
                    let is_known = self.tasks.iter().any(|known| {
                        let (shared, all) = guard::shared_words(task, known, VAGUE);
                        known.contains(&owner) && shared * 3 >= all
                    });
                    if is_task && !is_vague && !is_known {
                        let mut letters = task.chars();
                        let first: String = letters.next().into_iter().flat_map(char::to_uppercase).collect();
                        self.tasks
                            .push(format!("- [ ] {owner}: {first}{}", letters.as_str()));
                    }
                }
            }
        }
        self
    }

    fn add(&mut self, other: Self) {
        self.summaries.extend(other.summaries);
        for (list, more) in [
            (&mut self.decisions, other.decisions),
            (&mut self.tasks, other.tasks),
            (&mut self.questions, other.questions),
        ] {
            for line in more {
                if !list.iter().any(|known| known.eq_ignore_ascii_case(&line)) {
                    list.push(line);
                }
            }
        }
    }
}

impl fmt::Display for Notes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sections = [
            ("Summary", &self.summaries),
            ("Decisions", &self.decisions),
            ("Action items", &self.tasks),
            ("Open questions", &self.questions),
        ];
        for (index, (title, lines)) in sections.into_iter().enumerate() {
            let gap = if index == 0 { "" } else { "\n\n" };
            let text = if lines.is_empty() {
                "None recorded".to_owned()
            } else {
                lines.join("\n")
            };
            write!(formatter, "{gap}## {title}\n{text}")?;
        }
        Ok(())
    }
}

fn of_part(turns: &[Turn], prompt: &str, me: &str, model: &LlmClient) -> Result<Notes, LlmError> {
    let (question, answer) = NOTES_EXAMPLE;
    let reply = ask(
        model,
        prompt,
        Some((
            &wrapped("transcript", &question.replace("{me}", me)),
            &answer.replace("{me}", me),
        )),
        &wrapped("transcript", &joined(turns)),
        700,
    )?;
    Ok(checked(&reply, turns))
}

/// The answer about these turns, made to fit them.
fn checked(reply: &str, turns: &[Turn]) -> Notes {
    Notes::read(reply)
        .without_foreign_words(turns)
        .with_promises(turns)
        .without_repeated_tasks(turns)
}

/// One summary from those of all parts.
fn summary(mut summaries: Vec<String>, model: &LlmClient) -> Result<String, LlmError> {
    loop {
        let groups = grouped(summaries);
        let is_last = groups.len() == 1;
        summaries = groups
            .iter()
            .map(|group| ask(model, SUMMARY_PROMPT, None, &wrapped("notes", group), 300))
            .collect::<Result<_, _>>()?;
        if is_last {
            return Ok(summaries.concat());
        }
    }
}

/// For a prompt of the user's own nothing is known about the form of the notes.
/// The model writes them in one go, from facts if the meeting was long.
fn with_own_prompt(parts: Vec<String>, prompt: &str, model: &LlmClient) -> Result<String, LlmError> {
    let groups = grouped(parts);
    let request = if let [transcript] = groups.as_slice() {
        wrapped("transcript", transcript)
    } else {
        let facts = groups
            .iter()
            .map(|group| ask(model, FACTS_PROMPT, None, &wrapped("transcript", group), 500))
            .collect::<Result<Vec<_>, _>>()?;
        wrapped("facts", &facts.join("\n"))
    };
    ask(model, prompt, None, &request, 900)
}

/// Texts joined as long as they fit into one request.
fn grouped(texts: Vec<String>) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for text in texts {
        match groups.last_mut() {
            Some(group) if group.len() + text.len() < LARGEST => {
                group.push('\n');
                group.push_str(&text);
            }
            _ => groups.push(text),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Endpoint;
    use crate::net::Reach;
    use crate::testing::serve;

    fn segment(speaker: &str, text: &str) -> TimedText {
        TimedText {
            speaker: speaker.into(),
            text: text.into(),
            ..TimedText::default()
        }
    }

    fn turn(speaker: &str, text: &str) -> Turn {
        Turn {
            speaker: speaker.into(),
            text: text.into(),
        }
    }

    /// A language model that always says the same thing.
    fn model_saying(reply: &str) -> LlmClient {
        let body = serde_json::json!({
            "choices": [{ "message": { "content": reply }, "finish_reason": "stop" }]
        });
        let url = serve("200 OK", body.to_string(), Duration::ZERO);
        LlmClient::new(Endpoint::LlamaCpp { url, api_key: None }, Reach::Loopback)
    }

    #[test]
    fn a_model_that_only_cleans_up_writes_no_notes() {
        let model = model_saying("## Summary").running(crate::catalog::find("quill-0.8b").unwrap());
        let segments = [segment(ME, "agli meeting saumwar ko das baje hogi")];
        let problem = write(&segments, MEETING_NOTES_PROMPT, ME, &model, |_| {}).unwrap_err();
        assert!(matches!(problem, LlmError::OnlyCleansUp(_)), "{problem}");
    }

    #[test]
    fn a_transcript_becomes_turns_with_names() {
        let turns = turns(
            &[
                segment(ME, "salam"),
                segment(ME, "agli meeting saumwar ko das baje hogi"),
                segment(THEM, " "),
                segment(THEM, "ji"),
                segment("Speaker 2", "theek hai"),
            ],
            "Talha",
        );
        assert_eq!(
            joined(&turns),
            "Talha: salam agli meeting Monday ko 10 baje hogi\nOthers: ji\nSpeaker 2: theek hai"
        );
    }

    #[test]
    fn long_meetings_are_split_without_losing_text() {
        let line = "kaam ho gaya hai ".repeat(15);
        let segments: Vec<_> = (0..61)
            .map(|index| segment(if index % 2 == 0 { ME } else { THEM }, &line))
            .collect();
        let parts = parts(turns(&segments, "Talha"));
        assert!(parts.len() > 7);
        assert!(parts.iter().all(|part| (3..=TURNS + 2).contains(&part.len())));
        let words: usize = parts
            .iter()
            .map(|part| joined(part).matches("kaam").count())
            .sum();
        assert_eq!(words, 61 * 15);
    }

    #[test]
    fn a_translation_must_have_the_same_turns() {
        let turns = [
            turn("Talha", "report 10 tareekh tak bhej doon ga"),
            turn("Others", "acha"),
        ];
        let english = fitting(
            &turns,
            "Talha: I will send the report by the 10th.\n\nOthers: All right.",
        )
        .unwrap();
        assert_eq!(english[0].text, "I will send the report by the 10th.");
        assert_eq!(english[1].text, "All right.");
        // The number is wrong, so this turn stays as it was.
        let wrong = fitting(&turns, "Talha: I will send it by the 11th.\nOthers: All right.").unwrap();
        assert_eq!(wrong[0], turns[0]);
        assert_eq!(wrong[1].text, "All right.");
        for other in [
            "Talha: I will send the report by the 10th.",
            "Others: I will send it by the 10th.\nTalha: All right.",
            "I cannot translate this",
            "",
        ] {
            assert_eq!(fitting(&turns, other), None, "{other}");
        }
    }

    #[test]
    fn promises_get_a_name() {
        assert_eq!(
            with_name("I'll ask them. I will call, and AI will help.", "Speaker 1"),
            "Speaker 1 will ask them. Speaker 1 will call, and AI will help."
        );
        assert_eq!(with_name("I willingly said so", "Me"), "I willingly said so");
    }

    #[test]
    fn notes_of_several_parts_are_put_together() {
        let mut notes = Notes::read(
            "## Summary\nThe logo is green.\n\n## Decisions\n- The logo is green.\n\n\
             ## Action items\n- [ ] **Talha**: Email the bank (today)\n\n## Open questions\n- None recorded",
        );
        notes.add(Notes::read(
            "## Summary\nThe launch was set.\n## Decisions\n- the logo is green.\n- Launch on the 10th.\n\
             ## Action items\nNone recorded (nobody promised anything)\n\
             ## Open questions\n- What does the server cost?",
        ));
        assert_eq!(notes.summaries, ["The logo is green.", "The launch was set."]);
        notes.summaries = vec!["Logo and launch.".into()];
        assert_eq!(
            notes.to_string(),
            "## Summary\nLogo and launch.\n\n## Decisions\n- The logo is green.\n- Launch on the 10th.\n\n\
             ## Action items\n- [ ] **Talha**: Email the bank (today)\n\n\
             ## Open questions\n- What does the server cost?"
        );
        assert_eq!(Notes::read("We talked.").summaries, ["We talked."]);
    }

    #[test]
    fn only_the_meeting_ends_up_in_the_notes() {
        let reply = "## Summary\nThe server is slow. The brochure will be blue. Ali looks at it.\n\
                     ## Decisions\n- Ali will look at the server.\n- The server stays.\n\
                     ## Action items\n- [ ] **Talha**: Call the printer (tomorrow)\n- [ ] **Ali**: Look at the server\n\
                     ## Open questions\n- How many copies are needed?\n- Why? (The transcript does not say.)";
        let notes = checked(reply, &[turn("Ali", "Ali will look at the server.")]);
        assert_eq!(notes.summaries, ["The server is slow. Ali looks at it."]);
        assert_eq!(
            notes.decisions,
            ["- The server stays."],
            "the other one is a task"
        );
        assert_eq!(notes.tasks, ["- [ ] **Ali**: Look at the server"]);
        assert!(notes.questions.is_empty());
        let kept = checked(
            reply,
            &[turn("Me", "the printer needs 200 copies of the brochure")],
        );
        assert_eq!(kept.tasks.len(), 2, "this meeting really was about that");
        // What was mixed up with the example does not hide the real task.
        let mixed = checked(
            "## Action items\n- [ ] **Talha**: Call the printer this afternoon",
            &[turn("Talha", "Then Talha will call them this afternoon.")],
        );
        assert_eq!(mixed.tasks, ["- [ ] **Talha**: Call them this afternoon"]);
    }

    #[test]
    fn a_promise_is_a_task_even_if_the_model_overlooked_it() {
        let notes = Notes {
            tasks: vec!["- [ ] **Others**: Book the hall (Wednesday)".into()],
            ..Notes::default()
        };
        let turns = [
            turn(
                "Talha",
                "All right. Talha will call the lab this afternoon, and Talha will send Ali the report.",
            ),
            turn(
                "Others",
                "Others will handle the hall booking. Others will see. Others will do it today.",
            ),
            turn("Others", "Others will get quotations from 2 companies by Sunday."),
            turn(
                "Ali",
                "Talha will pay the bill. Do you think Ali will come to the fair?",
            ),
        ];
        assert_eq!(
            notes.with_promises(&turns).tasks,
            [
                "- [ ] **Others**: Book the hall (Wednesday)",
                "- [ ] **Talha**: Call the lab this afternoon",
                "- [ ] **Talha**: Send Ali the report",
                "- [ ] **Others**: Get quotations from 2 companies by Sunday",
            ]
        );
    }

    #[test]
    fn notes_say_what_nobody_said() {
        let segments = [
            segment(ME, "I will email the bank about it, and we meet on Monday"),
            segment(THEM, "That is fine with us, thank you"),
        ];
        let reply = "## Summary\nThe host will email the bank.\n## Action items\n\
                     - [ ] **Host**: Email the bank (Tuesday)";
        let mut shares = Vec::new();
        let notes = write(
            &segments,
            MEETING_NOTES_PROMPT,
            ME,
            &model_saying(reply),
            |share| shares.push(share),
        )
        .unwrap();
        assert!(
            notes.contains("- [ ] **Me**: Email the bank (Tuesday)"),
            "{notes}"
        );
        assert!(notes.contains("> Please check: Tuesday was not found"), "{notes}");
        assert!(shares.is_sorted() && shares.last() == Some(&1.0), "{shares:?}");

        let own = write(
            &segments,
            "Write a poem for \"Me\".",
            "Talha",
            &model_saying("The bank gets a letter."),
            |_| {},
        );
        assert_eq!(own.unwrap(), "The bank gets a letter.");
    }

    #[test]
    fn an_account_may_have_the_name_of_a_person() {
        assert_eq!(person("talha khalid").as_deref(), Some("Talha Khalid"));
        assert_eq!(person("Ayesha").as_deref(), Some("Ayesha"));
        for nobody in ["User", "DELL", "admin", "pc-4711", "ab", ""] {
            assert_eq!(person(nobody), None, "{nobody}");
        }
        assert_eq!(own_name(" Bilal "), "Bilal");
    }
}
