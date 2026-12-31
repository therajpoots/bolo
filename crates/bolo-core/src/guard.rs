//! Checks a rewrite against what was actually said.
//!
//! Small local models sometimes answer the dictation instead of editing it,
//! translate it, or add facts. A prompt alone does not stop that, so every
//! reply is compared with the transcript. When it fails, the transcript is used.
//!
//! Roman Urdu has no fixed spelling (`nahi`, `nahin`, `nhi`), so words are
//! compared by their consonants as well as letter by letter.

use std::fmt;

use crate::language::{self, Language};
use crate::modes::{Example, ModeKind};
use crate::{calendar, numbers, repair};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    Empty,
    TooLong,
    /// Words that were never said.
    AddedWords(Vec<String>),
    /// Words that went missing.
    DroppedWords(Vec<String>),
    InventedNumber(String),
    InventedDate(String),
    LostNumber(String),
    LostNegation,
    InventedAddress(String),
    ScriptChanged,
    /// Capitals in the middle of sentences, where nobody would write them.
    Capitals,
}

impl fmt::Display for Rejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sample = |words: &[String]| words.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
        match self {
            Self::Empty => write!(formatter, "the rewrite was empty"),
            Self::TooLong => write!(formatter, "the rewrite was much longer than the speech"),
            Self::AddedWords(words) => {
                write!(formatter, "the rewrite added words: {}", sample(words))
            }
            Self::DroppedWords(words) => {
                write!(formatter, "the rewrite dropped words: {}", sample(words))
            }
            Self::InventedNumber(number) => {
                write!(
                    formatter,
                    "the rewrite contains a number that was not said: {number}"
                )
            }
            Self::InventedDate(name) => {
                write!(formatter, "the rewrite contains a date that was not said: {name}")
            }
            Self::LostNumber(number) => {
                write!(formatter, "the rewrite left out the number {number}")
            }
            Self::LostNegation => write!(formatter, "the rewrite left out a \"not\""),
            Self::InventedAddress(address) => {
                write!(
                    formatter,
                    "the rewrite contains an address that was not said: {address}"
                )
            }
            Self::ScriptChanged => write!(formatter, "the rewrite switched to another script"),
            Self::Capitals => write!(
                formatter,
                "the rewrite gave words capitals in the middle of a sentence"
            ),
        }
    }
}

/// Clean up `written` and, when `strict`, verify it against `spoken`.
/// `context` is text the user supplied (a selection or the clipboard).
pub fn review(
    kind: ModeKind,
    spoken: &str,
    context: &str,
    written: &str,
    strict: bool,
) -> Result<String, Rejection> {
    let written = strip_wrapping(written);
    if written.is_empty() {
        return Err(Rejection::Empty);
    }
    if !strict {
        return Ok(written);
    }

    let source = format!("{spoken} {context}");
    let spoken_words = words(spoken);
    let written_words = words(&written);

    // Formatting an email legitimately adds some words; an essay does not.
    let limit = match kind {
        ModeKind::Rewrite => words(&source).len() * 5 / 2 + 40,
        _ => spoken_words.len() * 3 / 2 + 8,
    };
    if written_words.len() > limit {
        return Err(Rejection::TooLong);
    }
    if let Some(address) = invented_address(&source, &written) {
        return Err(Rejection::InventedAddress(address));
    }

    if kind == ModeKind::Fix {
        if has_non_latin(&written) && !has_non_latin(spoken) {
            return Err(Rejection::ScriptChanged);
        }
        let added = unsupported(&written_words, &spoken_words);
        if added.len() > 1 + written_words.len() / 6 {
            return Err(Rejection::AddedWords(added));
        }
        let kept: Vec<String> = spoken_words
            .iter()
            .filter(|word| !is_filler(word))
            .cloned()
            .collect();
        let dropped = unsupported(&kept, &written_words);
        if dropped.len() > 1 + kept.len() / 6 {
            return Err(Rejection::DroppedWords(dropped));
        }
        // This also puts numbers and dates back.
        return Ok(repair::keep_words(spoken, &written));
    }
    if let Some(number) = invented_number(&source, &written) {
        return Err(Rejection::InventedNumber(number));
    }
    if let Some(name) = calendar::not_said(&words(&source), &written_words).first() {
        return Err(Rejection::InventedDate((*name).to_owned()));
    }
    // With a context, the speech is an instruction and not part of the result.
    if context.trim().is_empty() {
        if let Some(number) = lost_number(spoken, &written) {
            return Err(Rejection::LostNumber(number));
        }
        if lost_negation(spoken, &written) {
            return Err(Rejection::LostNegation);
        }
    }
    Ok(written)
}

/// Check the reply of a model that does nothing but clean up dictation. In
/// English it was trained to apply what the speaker corrected ("Friday, no,
/// Thursday") and to write numbers its own way, so more may change than in a
/// fix. Added words, an answer or much less text are still turned away. Other
/// languages are new to these models, see [`only_punctuated`].
pub fn review_cleanup(spoken: &str, written: &str, strict: bool) -> Result<String, Rejection> {
    if !strict {
        return review(ModeKind::Fix, spoken, "", written, false);
    }
    if language::of(spoken) != Some(Language::English) {
        return only_punctuated(spoken, written);
    }
    let written = strip_wrapping(written);
    if written.is_empty() {
        return Err(Rejection::Empty);
    }
    let spoken_words = words(spoken);
    let written_words = words(&written);
    if written_words.len() > spoken_words.len() * 3 / 2 + 8 {
        return Err(Rejection::TooLong);
    }
    if has_non_latin(&written) {
        return Err(Rejection::ScriptChanged);
    }
    if let Some(address) = invented_address(spoken, &written) {
        return Err(Rejection::InventedAddress(address));
    }
    let added = unsupported(&written_words, &spoken_words);
    if added.len() > 1 + written_words.len() / 6 {
        return Err(Rejection::AddedWords(added));
    }
    let kept: Vec<String> = spoken_words
        .iter()
        .filter(|word| !is_filler(word))
        .cloned()
        .collect();
    let dropped = unsupported(&kept, &written_words);
    // A correction leaves out what it corrects, but not much more.
    if dropped.len() > 1 + kept.len() * 2 / 5 {
        return Err(Rejection::DroppedWords(dropped));
    }
    Ok(written)
}

/// What a model may change in a language it does not know: punctuation, a
/// capital where a sentence begins or for a name, and fillers and repeats left
/// out. Some of them write "Kal Subah Das Baje" or join words, so everything
/// else is turned away.
fn only_punctuated(spoken: &str, written: &str) -> Result<String, Rejection> {
    let written = strip_wrapping(written);
    if written.is_empty() {
        return Err(Rejection::Empty);
    }
    let said = words(spoken);
    let mut tidied: Vec<String> = said.iter().filter(|word| !is_filler(word)).cloned().collect();
    tidied.dedup();
    let got = words(&written);
    if got != said && got != tidied {
        let added = unsupported(&got, &said);
        return Err(if added.is_empty() {
            Rejection::DroppedWords(unsupported(&said, &got))
        } else {
            Rejection::AddedWords(added)
        });
    }
    // A name or two may get a capital, every other word may not.
    let capitalized = |word: &str| word.chars().next().is_some_and(char::is_uppercase);
    let was_capitalized: Vec<String> = spoken
        .split_whitespace()
        .filter(|word| capitalized(word))
        .map(|word| words(word).concat())
        .collect();
    let mut inside = 0;
    let mut starts = true;
    for token in written.split_whitespace() {
        let word = words(token).concat();
        if !starts && capitalized(token) && word.len() > 1 && !was_capitalized.contains(&word) {
            inside += 1;
        }
        starts = token.ends_with(['.', '?', '!', ':']);
    }
    if inside > 1 + got.len() / 8 {
        return Err(Rejection::Capitals);
    }
    Ok(written)
}

/// Words nobody notices, which may well be the same in an example and an answer.
const COMMON: &[&str] = &[
    "the", "and", "for", "from", "with", "was", "were", "has", "have", "had", "not", "its", "that", "this",
    "she", "they", "you", "her", "his", "our", "their", "your", "will", "can", "should", "would", "could",
    "please", "before", "after", "until", "about", "hai", "hain", "mein", "main", "aur", "kar", "gaya",
    "gayi", "gaye", "raha", "rahi", "rahe", "tha", "thi", "par", "tak", "bhi", "kya", "nahi", "abhi", "hoon",
    "hun",
];

/// Content words the model took from an example instead of from the speech.
/// Small models do that when an example resembles what was said.
pub fn copied_from_examples(examples: &[Example], source: &str, written: &str) -> Vec<String> {
    let said = words(source);
    let is_content = |word: &String| word.len() > 2 && !is_number(word) && !COMMON.contains(&word.as_str());
    // Words an example passes on unchanged. Others are translations or phrasing,
    // which an answer may share.
    let passed_on: Vec<String> = examples
        .iter()
        .flat_map(|example| {
            let result = words(&example.written);
            words(&example.spoken)
                .into_iter()
                .filter(move |word| result.contains(word))
        })
        .filter(is_content)
        .collect();
    let copied: Vec<String> = words(written)
        .into_iter()
        .filter(|word| passed_on.contains(word))
        .collect();
    unsupported(&copied, &said)
}

/// How many of the words that matter in `what` also occur in `text`, and how many
/// there are. `vague` are words that do not matter.
pub(crate) fn shared_words(what: &str, text: &str, vague: &[&str]) -> (usize, usize) {
    let is_content =
        |word: &String| word.len() > 1 && !COMMON.contains(&word.as_str()) && !vague.contains(&word.as_str());
    let content: Vec<String> = words(what).into_iter().filter(is_content).collect();
    let missing = unsupported(&content, &words(text));
    (content.len() - missing.len(), content.len())
}

/// Remove what models wrap around an answer: reasoning blocks, echoed tags,
/// "Here is the corrected text:", quotes and code fences around the whole reply.
pub(crate) fn strip_wrapping(reply: &str) -> String {
    let mut text = reply.trim().to_owned();
    while let Some(start) = text.find("<think>") {
        match text[start..].find("</think>") {
            Some(length) => text.replace_range(start..start + length + "</think>".len(), ""),
            // Reasoning that never finished means there is no answer.
            None => text.truncate(start),
        }
    }
    for tag in [
        "<speech>",
        "</speech>",
        "<context>",
        "</context>",
        "<output>",
        "</output>",
    ] {
        text = text.replace(tag, "");
    }
    let mut text = text.trim();

    if let Some(inner) = text
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
        .filter(|inner| !inner.contains("```"))
    {
        // Drop the language tag on the opening fence.
        text = inner.split_once('\n').map_or(inner, |(_, body)| body).trim();
    }
    if let Some((first, rest)) = text.split_once('\n') {
        let opening = first.trim().to_lowercase();
        let is_preface = opening.ends_with(':')
            && [
                "here is",
                "here's",
                "here are",
                "sure",
                "certainly",
                "corrected",
                "rewritten",
                "output",
            ]
            .iter()
            .any(|phrase| opening.starts_with(phrase));
        if is_preface && !rest.trim().is_empty() {
            text = rest.trim();
        }
    }
    for (open, close) in [('"', '"'), ('\u{201c}', '\u{201d}')] {
        if let Some(inner) = text
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
            .filter(|inner| !inner.contains(open) && !inner.contains(close))
        {
            text = inner.trim();
        }
    }
    // "[Your Name]" style placeholders are never something the user said.
    text.lines()
        .filter(|line| !is_placeholder(line))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn is_placeholder(line: &str) -> bool {
    let line = line.trim();
    line.len() > 2
        && line.starts_with('[')
        && line.ends_with(']')
        && line[1..line.len() - 1]
            .chars()
            .all(|character| character.is_alphabetic() || character == ' ' || character == '\'')
}

/// Lower-case words. Apostrophes are dropped so "it's" equals "its".
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['\'', '\u{2019}'], "")
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn is_filler(word: &str) -> bool {
    matches!(
        word,
        "um" | "umm" | "uh" | "uhh" | "er" | "erm" | "hmm" | "hm" | "mm" | "ah" | "aah" | "eh" | "like"
    )
}

/// The members of `candidates` that nothing in `known` explains.
fn unsupported(candidates: &[String], known: &[String]) -> Vec<String> {
    let joined: Vec<String> = known.windows(2).map(|pair| pair.concat()).collect();
    let known_has_number = known.iter().any(|word| is_number(word));
    let mut missing: Vec<String> = candidates
        .iter()
        .enumerate()
        .filter(|(index, word)| {
            let explained = known.iter().chain(&joined).any(|other| same_word(word, other))
                // "git hub" written as "GitHub", or the other way round.
                || candidates
                    .get(index + 1)
                    .is_some_and(|next| known.contains(&format!("{word}{next}")))
                || (*index > 0 && known.contains(&format!("{}{word}", candidates[index - 1])))
                || (is_number(word) && known_has_number);
            !explained
        })
        .map(|(_, word)| word.clone())
        .collect();
    missing.dedup();
    missing
}

/// Equal, a spelling variant, or a small correction.
fn same_word(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    if left.chars().any(|c| c.is_ascii_digit()) || right.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let (left_bones, right_bones) = (consonants(left), consonants(right));
    if left_bones.len() >= 2 && left_bones == right_bones {
        return true;
    }
    let longest = left.chars().count().max(right.chars().count());
    longest >= 3 && edit_distance(left, right) * 3 <= longest
}

/// Consonant skeleton with interchangeable Roman Urdu spellings merged:
/// `waqt`/`vakt`, `khayal`/`khyaal`, `bohat`/`bahut`.
fn consonants(word: &str) -> String {
    let word = word
        .replace("sh", "S")
        .replace("ch", "C")
        .replace("ph", "f")
        .replace("ck", "k")
        .replace('q', "k")
        .replace('v', "w")
        .replace('x', "ks");
    let mut bones = String::new();
    for character in word.chars() {
        let skip = matches!(character, 'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h');
        if !skip && !bones.ends_with(character) {
            bones.push(character);
        }
    }
    // A final nasal is written or not: `nahi`/`nahin`, `main`/`mai`.
    if bones.len() > 1 && bones.ends_with('n') {
        bones.pop();
    }
    bones
}

pub(crate) fn edit_distance(left: &str, right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut row: Vec<usize> = (0..=right.len()).collect();
    for (i, a) in left.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b) in right.iter().enumerate() {
            let substitute = diagonal + usize::from(a != *b);
            diagonal = row[j + 1];
            row[j + 1] = substitute.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[right.len()]
}

const ORDINALS: &[(&str, &[&str])] = &[
    ("1", &["first", "pehla", "pehle", "pehli"]),
    (
        "2",
        &["second", "doosra", "doosre", "doosri", "dusra", "dusre", "dusri"],
    ),
    ("3", &["third", "teesra", "teesre", "teesri"]),
    ("4", &["fourth", "chautha", "chauthe", "chauthi"]),
    ("5", &["fifth", "paanchwa", "paanchwi"]),
];
/// Half an hour may become 30 minutes, and a dozen 12.
const VAGUE_NUMBERS: &[&str] = &[
    "aadha", "aadhe", "aadhi", "adha", "couple", "darjan", "double", "dozen", "dugna", "half", "midnight",
    "noon", "quarter", "triple",
];

fn is_number(word: &str) -> bool {
    numbers::is_part(word)
        || VAGUE_NUMBERS.contains(&word)
        || ORDINALS.iter().any(|(_, names)| names.contains(&word))
}

/// Digit groups, with separators inside a number removed: `1,500` is `1500`.
fn digit_groups(text: &str) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    let mut groups = Vec::new();
    let mut current = String::new();
    for (index, character) in characters.iter().enumerate() {
        if character.is_ascii_digit() {
            current.push(*character);
            continue;
        }
        let joins_thousands = *character == ','
            && !current.is_empty()
            && characters.get(index + 1).is_some_and(char::is_ascii_digit);
        if !joins_thousands && !current.is_empty() {
            groups.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// A number in `written` that neither the speech nor the context contains.
/// Spoken number words count as well: "teen baje" allows a 3.
fn invented_number(source: &str, written: &str) -> Option<String> {
    invented_numbers(source, written).into_iter().next()
}

fn invented_numbers(source: &str, written: &str) -> Vec<String> {
    let said = words(source);
    if said.iter().any(|word| VAGUE_NUMBERS.contains(&word.as_str())) {
        return Vec::new();
    }
    let mut values = numbers::values(&said);
    for (value, names) in ORDINALS {
        if said.iter().any(|word| names.contains(&word.as_str())) {
            values.push((*value).to_owned());
        }
    }
    numbers_not_said(source, written)
        .into_iter()
        // "8 baje" may become 8:00.
        .filter(|number| !values.contains(number) && number != "00")
        .collect()
}

/// Every number, weekday and month in `written` that `source` does not have.
pub(crate) fn not_said(source: &str, written: &str) -> Vec<String> {
    let mut not_said = invented_numbers(source, written);
    let dates = calendar::not_said(&words(source), &words(written));
    not_said.extend(dates.into_iter().map(str::to_owned));
    not_said
}

/// `text` with a blank wherever it has `slip`, which is one of [`not_said`]. Only days,
/// months, years and times, and `None` for the rest: a long number can be the one
/// that was said, written in another way.
pub(crate) fn with_blank(text: &str, slip: &str) -> Option<String> {
    const BLANK: &str = "___";
    let is_number = !slip.is_empty() && slip.bytes().all(|byte| byte.is_ascii_digit());
    let is_year = slip.len() == 4 && (slip.starts_with("19") || slip.starts_with("20"));
    if !calendar::is_name(slip) && !(is_number && (slip.len() <= 2 || is_year)) {
        return None;
    }
    let mut changed = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(char::is_alphanumeric) {
        let (between, word) = rest.split_at(start);
        changed.push_str(between);
        let end = word
            .find(|character: char| !character.is_alphanumeric())
            .unwrap_or(word.len());
        let (word, after) = word.split_at(end);
        rest = after;
        // "5th", "5pm" and "10:30".
        let ending = word.strip_prefix(slip).filter(|_| is_number);
        let is_slip = word.eq_ignore_ascii_case(slip)
            || ending.is_some_and(|ending| ["st", "nd", "rd", "th", "am", "pm"].contains(&ending));
        if !is_slip {
            changed.push_str(word);
            continue;
        }
        changed.push_str(BLANK);
        let minutes = |text: &str| {
            let digits = text.strip_prefix(':')?.get(..2)?;
            digits.bytes().all(|byte| byte.is_ascii_digit()).then_some(3)
        };
        if let Some(length) = minutes(rest).filter(|_| is_number) {
            rest = &rest[length..];
        }
    }
    changed.push_str(rest);
    // "15th October" is one thing to fill in.
    let twice = format!("{BLANK} {BLANK}");
    while changed.contains(&twice) {
        changed = changed.replace(&twice, BLANK);
    }
    // "Tomorrow, the 10th" says enough without its second half.
    for day in ["today", "tomorrow", "yesterday"] {
        changed = changed
            .replace(&format!("{day}, the {BLANK}"), day)
            .replace(&format!("{day}, {BLANK}"), day);
    }
    Some(changed)
}

/// Digits that were said but are missing in `written`, where they may also stand
/// as words.
fn lost_number(spoken: &str, written: &str) -> Option<String> {
    lost_numbers(spoken, written).into_iter().next()
}

pub(crate) fn lost_numbers(spoken: &str, written: &str) -> Vec<String> {
    let words = words(written);
    if words.iter().any(|word| VAGUE_NUMBERS.contains(&word.as_str())) {
        return Vec::new();
    }
    let values = numbers::values(&words);
    numbers_not_said(written, spoken)
        .into_iter()
        .filter(|number| !values.contains(number))
        .collect()
}

/// Without its "not", a sentence says the opposite.
fn lost_negation(spoken: &str, written: &str) -> bool {
    const NEGATIONS: &[&str] = &[
        "nahi", "nahin", "nhi", "nai", "mat", "baghair", "bagair", "bina", "not", "no", "never", "none",
        "nobody", "nothing", "nor", "neither", "cannot", "without",
    ];
    // Other ways to say it.
    const OTHERWISE: &[&str] = &[
        "avoid",
        "disabled",
        "except",
        "fail",
        "failed",
        "fails",
        "impossible",
        "incorrect",
        "instead",
        "invalid",
        "lack",
        "lacks",
        "missing",
        "only",
        "rather",
        "refuse",
        "refused",
        "stop",
        "unable",
        "unavailable",
        "unclear",
        "unknown",
        "unless",
        "unnecessary",
        "unused",
    ];
    let negates = |word: &str| {
        NEGATIONS.contains(&word)
            || [
                "dont", "doesnt", "didnt", "cant", "couldnt", "wont", "wouldnt", "shouldnt", "isnt", "arent",
                "wasnt", "werent", "havent", "hasnt", "hadnt",
            ]
            .contains(&word)
    };
    let said = words(spoken);
    let is_negated = said.iter().enumerate().any(|(index, word)| {
        // "aa rahe ho ya nahi" only asks.
        negates(word) && !(index > 0 && matches!(said[index - 1].as_str(), "ya" | "or"))
    });
    is_negated
        && !words(written)
            .iter()
            .any(|word| negates(word) || OTHERWISE.contains(&word.as_str()))
}

/// What notes state although it does not occur in the transcript: numbers,
/// weekdays and months.
pub(crate) fn doubtful(transcript: &str, notes: &str) -> Vec<String> {
    let dates = calendar::not_said(&words(transcript), &words(notes));
    let mut doubtful = numbers_not_said(transcript, notes);
    doubtful.extend(dates.into_iter().map(str::to_owned));
    doubtful
}

/// Every number in `written` that does not occur in `source`.
pub(crate) fn numbers_not_said(source: &str, written: &str) -> Vec<String> {
    let written_numbers = digit_groups(written);
    if written_numbers.is_empty() {
        return Vec::new();
    }
    let said = digit_groups(source);
    let joined: Vec<String> = said.windows(2).map(|pair| pair.concat()).collect();
    let sums: Vec<String> = said
        .windows(2)
        .filter_map(|pair| {
            let total = pair[0].parse::<u64>().ok()?.checked_add(pair[1].parse().ok()?)?;
            Some(total.to_string())
        })
        .collect();
    // List numbering in the answer is formatting, not a fact.
    let list_markers: Vec<String> = written
        .lines()
        .filter_map(|line| line.trim_start().split_once(['.', ')']))
        .filter(|(marker, _)| {
            marker.len() <= 2 && !marker.is_empty() && marker.chars().all(|c| c.is_ascii_digit())
        })
        .map(|(marker, _)| marker.to_owned())
        .collect();
    let mut missing: Vec<String> = written_numbers
        .into_iter()
        .filter(|number| {
            ![&said, &joined, &sums, &list_markers]
                .iter()
                .any(|known| known.contains(number))
        })
        .collect();
    missing.dedup();
    missing
}

/// An email address or link in `written` that was not given.
fn invented_address(source: &str, written: &str) -> Option<String> {
    let source = source.to_lowercase();
    // "ali at gmail dot com" becoming ali@gmail.com is what the user wants.
    let spelled_out = [" dot ", " at the rate ", " at "]
        .iter()
        .any(|part| source.contains(part));
    written
        .split_whitespace()
        .map(|token| {
            token.trim_matches(|character: char| {
                !character.is_alphanumeric() && character != '/' && character != '@'
            })
        })
        .find(|token| {
            let lower = token.to_lowercase();
            let is_email = lower
                .split_once('@')
                .is_some_and(|(name, host)| !name.is_empty() && host.contains('.'));
            let is_link = lower.contains("://") || lower.starts_with("www.");
            (is_email || is_link) && !source.contains(&lower) && !spelled_out
        })
        .map(str::to_owned)
}

fn has_non_latin(text: &str) -> bool {
    text.chars()
        .any(|character| character.is_alphabetic() && u32::from(character) >= 0x0370)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOKEN: &str = "yaar mujhe kal ki meeting ka waqt batana client ne 3 baje bola tha lekin \
                          main sure nahin hoon";

    fn fix(spoken: &str, written: &str) -> Result<String, Rejection> {
        review(ModeKind::Fix, spoken, "", written, true)
    }

    #[test]
    fn made_up_days_become_blanks() {
        for (text, slip, expected) in [
            ("from the 5th to the 7th", "5", Some("from the ___ to the 7th")),
            ("at 10:30 AM, room 10", "10", Some("at ___ AM, room ___")),
            ("at 5pm or 15:05", "5", Some("at ___ or 15:05")),
            ("on Monday, not today", "Monday", Some("on ___, not today")),
            ("since 2024", "2024", Some("since ___")),
            ("call 03001234567", "03001234567", None),
            ("Rs. 1500", "1500", None),
        ] {
            assert_eq!(with_blank(text, slip).as_deref(), expected, "{text}");
        }
        let tomorrow = with_blank("I request leave for tomorrow, 10th.", "10");
        assert_eq!(tomorrow.as_deref(), Some("I request leave for tomorrow."));
        let october = with_blank("due 15th October", "15").unwrap();
        assert_eq!(with_blank(&october, "October").as_deref(), Some("due ___"));
    }

    #[test]
    fn punctuation_and_spelling_fixes_pass() {
        let written = "Yaar, mujhe kal ki meeting ka vakt batana. Client ne 3 baje bola tha, lekin \
                       main sure nahi hoon.";
        assert_eq!(fix(SPOKEN, written).unwrap(), written);
    }

    #[test]
    fn a_wrong_number_is_put_right() {
        assert_eq!(
            fix(
                "salam ali\nkal ki meeting das baje hai",
                "Salam Ali,\nKal ki meeting 5 baje hai."
            )
            .unwrap(),
            "Salam Ali,\nKal ki meeting das baje hai."
        );
    }

    #[test]
    fn copying_from_an_example_is_noticed() {
        let examples = [
            Example::new(
                "write to sara that the invoice is attached and she should check the tax part before friday",
                "Hi Sara,\n\nThe invoice is attached. Please check the tax part before Friday.",
            ),
            Example::new(
                "mujhe kal tak ye report chahiye",
                "I need this report by tomorrow.",
            ),
        ];
        let source = "sara ko likho ke invoice attached hai aur friday se pehle check kar le";
        let copied = "Hi Sara,\n\nThe invoice is attached. Please check the tax part before Friday.";
        assert_eq!(copied_from_examples(&examples, source, copied), ["tax", "part"]);
        let good = "Hi Sara,\n\nThe invoice is attached. Please check it before Friday.";
        assert!(copied_from_examples(&examples, source, good).is_empty());
        // "need" and "tomorrow" are translations, not content of the example.
        let translated = "I need the car tomorrow.";
        assert!(copied_from_examples(&examples, "mujhe kal gaari chahiye", translated).is_empty());
    }

    #[test]
    fn answering_the_question_is_rejected() {
        let spoken = "what is the capital of france";
        assert!(matches!(
            fix(
                spoken,
                "The capital of France is Paris, a city known for the Eiffel Tower."
            ),
            Err(Rejection::AddedWords(_) | Rejection::TooLong)
        ));
    }

    #[test]
    fn translating_is_rejected() {
        let written = "Friend, tell me the time of tomorrow's meeting. The client said 3 o'clock but \
                       I am not sure.";
        assert!(matches!(fix(SPOKEN, written), Err(Rejection::AddedWords(_))));
    }

    #[test]
    fn switching_script_is_rejected() {
        assert_eq!(
            fix("mera naam talha hai", "میرا نام طلحہ ہے"),
            Err(Rejection::ScriptChanged)
        );
    }

    #[test]
    fn summarising_is_rejected() {
        assert!(matches!(
            fix(SPOKEN, "Kal ki meeting 3 baje."),
            Err(Rejection::DroppedWords(_))
        ));
    }

    #[test]
    fn fillers_and_repeats_may_go() {
        assert!(fix(
            "um so so I think uh we should we should ship it today",
            "So I think we should ship it today."
        )
        .is_ok());
    }

    #[test]
    fn joined_and_split_words_match() {
        assert!(fix(
            "git hub pe pull request bana do",
            "GitHub pe pull request bana do."
        )
        .is_ok());
        assert!(fix("whatsapp par message karo", "Whats App par message karo.").is_ok());
    }

    #[test]
    fn numbers_must_have_been_said() {
        let check = |spoken: &str, written: &str| review(ModeKind::Rewrite, spoken, "", written, true);
        assert!(check("price is 1500 rupees", "The price is Rs 1,500.").is_ok());
        assert!(check("teen baje milte hain", "Let us meet at 3.").is_ok());
        assert_eq!(
            check("price bohat zyada hai", "The price of 5000 is too high."),
            Err(Rejection::InventedNumber("5000".into()))
        );
        assert!(check("first rust then cargo", "1. Rust\n2. Cargo").is_ok());
        assert!(
            check("rust phir cargo", "1. Rust\n2. Cargo").is_ok(),
            "list numbering"
        );
    }

    #[test]
    fn no_number_and_no_negation_may_get_lost() {
        let check = |spoken: &str, written: &str| review(ModeKind::Rewrite, spoken, "", written, true);
        assert_eq!(
            check("meeting 3:30 baje hai", "The meeting is at 3:00 PM."),
            Err(Rejection::LostNumber("30".into()))
        );
        assert_eq!(
            check("20 percent discount do", "Give a 5% discount."),
            Err(Rejection::InventedNumber("5".into()))
        );
        assert!(check("1000 units chahiye", "We need one thousand units.").is_ok());
        assert!(check("8 baje milte hain", "Let us meet at 8:00 AM.").is_ok());
        assert!(check("teen baje aur half hour", "At 3 for 30 minutes.").is_ok());
        assert_eq!(
            check(
                "budget is se zyada nahi hona chahiye",
                "Budget is se zyada hona chahiye."
            ),
            Err(Rejection::LostNegation)
        );
        assert!(check("abhi deploy mat karo", "Please don't deploy yet.").is_ok());
        assert!(check("4 baje nahi 5 baje", "At 5 instead of 4.").is_ok());
        assert!(check("aa rahe ho ya nahi", "Are you coming?").is_ok());
        assert_eq!(
            check("launch 10 tareekh ko hai", "The launch is on October 10."),
            Err(Rejection::InventedDate("October".into()))
        );
        assert!(check("budh ko 10 baje", "On Wednesday at 10.").is_ok());
        // An instruction for a selected text.
        let edit = review(
            ModeKind::Rewrite,
            "make it 2 lines not more",
            "a long text",
            "A short text",
            true,
        );
        assert!(edit.is_ok());
    }

    #[test]
    fn addresses_must_have_been_said() {
        let check = |spoken: &str, written: &str| review(ModeKind::Rewrite, spoken, "", written, true);
        assert!(matches!(
            check("ali ko email bhej do", "Send it to ali@example.com"),
            Err(Rejection::InventedAddress(_))
        ));
        assert!(check("ali at gmail dot com pe bhejo", "ali@gmail.com pe bhejo").is_ok());
    }

    #[test]
    fn wrapping_is_removed() {
        let clean = |reply: &str| review(ModeKind::Rewrite, "kal milte hain", "", reply, true).unwrap();
        assert_eq!(clean("<think>hmm</think>\nKal milte hain."), "Kal milte hain.");
        assert_eq!(
            clean("Here is the corrected text:\nKal milte hain."),
            "Kal milte hain."
        );
        assert_eq!(clean("\"Kal milte hain.\""), "Kal milte hain.");
        assert_eq!(clean("```text\nKal milte hain.\n```"), "Kal milte hain.");
        assert_eq!(clean("Kal milte hain.\n\n[Your Name]"), "Kal milte hain.");
        assert!(review(ModeKind::Fix, "x", "", "<think>never ends", true).is_err());
    }

    #[test]
    fn strict_off_only_cleans_up() {
        let reply = review(
            ModeKind::Fix,
            "salam",
            "",
            "A completely different text 42",
            false,
        );
        assert_eq!(reply.unwrap(), "A completely different text 42");
    }

    #[test]
    fn a_cleanup_model_may_apply_corrections_in_english() {
        let spoken = "so um i need to send the the report by friday no wait make that thursday";
        assert_eq!(
            review_cleanup(spoken, "I need to send the report by Thursday.", true).as_deref(),
            Ok("I need to send the report by Thursday.")
        );
        let invoice = "the invoice came to twenty three thousand four hundred and fifty dollars";
        assert!(review_cleanup(invoice, "The invoice came to $23,450.", true).is_ok());
        // An answer, or half of what was said, is still turned away.
        let question = "can you tell me what the capital of france is";
        assert!(matches!(
            review_cleanup(
                question,
                "The capital of France is Paris, a city on the Seine.",
                true
            ),
            Err(Rejection::AddedWords(_))
        ));
        assert!(matches!(
            review_cleanup(spoken, "Send the report.", true),
            Err(Rejection::DroppedWords(_))
        ));
    }

    #[test]
    fn a_cleanup_model_only_punctuates_roman_urdu() {
        let spoken = "um kal subah das baje ali ke sath meeting hai to to laptop saath le aana";
        // What Quill and FlowScribe write.
        for good in [
            "Kal subah das baje Ali ke sath meeting hai, to laptop saath le aana.",
            "Kal subah das baje ali ke sath meeting hai to laptop saath le aana.",
        ] {
            assert_eq!(review_cleanup(spoken, good, true).as_deref(), Ok(good));
        }
        // What S1-mini and Mumble Cleanup wrote on the first try.
        assert_eq!(
            review_cleanup(
                spoken,
                "Kal Subah Das Baje Ali ke sath meeting hai to laptop saath le aana.",
                true
            ),
            Err(Rejection::Capitals)
        );
        assert!(review_cleanup(
            spoken,
            "Kal subah: dasbaje Ali. Ke, Sath meeting hai to laptop saath. Leana.",
            true
        )
        .is_err());
        assert!(review_cleanup(spoken, "The meeting is tomorrow at 10 with Ali.", true).is_err());
        // Without the checks, whatever it wrote is used.
        assert!(review_cleanup(spoken, "Kal Subah Das Baje.", false).is_ok());
    }
}
