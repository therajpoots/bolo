//! Takes from a rewrite only what cannot change the meaning.
//!
//! A small model that is asked to add punctuation also exchanges a word here and
//! drops one there: "dus tareekh" (the 10th) became "dusri tareekh" (the 2nd).
//! So its answer is treated as a proposal. It is lined up with what was said,
//! word by word. Punctuation, capitals, spelling, joined words, correct digits
//! and dropped fillers and repeats are accepted. Every other word is put back.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::numbers;

/// Spellings of the same short word. Longer words are compared by consonants.
const SPELLINGS: &[&[&str]] = &[
    &["hai", "he", "hay", "hy"],
    &["hain", "hein", "hen"],
    &["mein", "main", "me", "mai", "mey", "men"],
    &["woh", "wo", "vo", "voh"],
    &["yeh", "ye", "yah"],
    &["to", "tou", "toh"],
    &["ke", "k", "kay", "keh"],
    &["hoon", "hun", "hu", "hoo"],
    &["haan", "han", "haa"],
    &["nahi", "nahin", "nai", "nhi", "nahee"],
    &["bohat", "bahut", "bohot", "bahot"],
    &["thi", "thy", "thee"],
    &["kiya", "kia"],
    &["gaye", "gae"],
    &["liye", "liay", "lie"],
    &["ok", "okay"],
    &["your", "youre"],
];

/// "we will" and "we'll": the second word and what is left of it.
const CONTRACTED: &[(&str, &str)] = &[
    ("am", "m"),
    ("are", "re"),
    ("had", "d"),
    ("has", "s"),
    ("have", "ve"),
    ("is", "s"),
    ("not", "nt"),
    ("us", "s"),
    ("will", "ll"),
    ("would", "d"),
];

const FILLERS: &[&str] = &[
    "um", "umm", "uh", "uhh", "er", "erm", "hmm", "hm", "mm", "ah", "aah", "eh", "like",
];

/// Said twice on purpose: "kabhi" is ever, "kabhi kabhi" is sometimes.
const DOUBLED: &[&str] = &[
    "abhi", "aahista", "ahista", "alag", "baar", "bar", "bohat", "bye", "chalte", "dheere", "garam", "ghar",
    "jaise", "jaldi", "kabhi", "kahan", "kaise", "kaun", "kin", "kis", "kuch", "kya", "roz", "saath", "sath",
    "thora", "thore", "thori", "very",
];

/// Words that begin with a capital only at the start of a sentence.
const ORDINARY: &[&str] = &[
    "a",
    "about",
    "actually",
    "add",
    "after",
    "all",
    "also",
    "always",
    "an",
    "and",
    "any",
    "are",
    "as",
    "ask",
    "at",
    "because",
    "before",
    "both",
    "bring",
    "but",
    "by",
    "call",
    "can",
    "change",
    "check",
    "close",
    "come",
    "could",
    "create",
    "delete",
    "did",
    "do",
    "does",
    "dont",
    "each",
    "even",
    "every",
    "everything",
    "find",
    "first",
    "fix",
    "for",
    "from",
    "get",
    "give",
    "go",
    "had",
    "has",
    "have",
    "he",
    "help",
    "her",
    "here",
    "his",
    "how",
    "i",
    "if",
    "in",
    "instead",
    "into",
    "is",
    "it",
    "its",
    "just",
    "keep",
    "last",
    "let",
    "lets",
    "like",
    "look",
    "make",
    "maybe",
    "more",
    "most",
    "move",
    "my",
    "need",
    "never",
    "no",
    "not",
    "nothing",
    "now",
    "of",
    "on",
    "once",
    "one",
    "only",
    "open",
    "or",
    "other",
    "our",
    "over",
    "please",
    "put",
    "read",
    "really",
    "remove",
    "run",
    "see",
    "send",
    "she",
    "should",
    "show",
    "since",
    "so",
    "some",
    "something",
    "start",
    "still",
    "stop",
    "take",
    "tell",
    "than",
    "that",
    "thats",
    "the",
    "their",
    "them",
    "then",
    "there",
    "theres",
    "these",
    "they",
    "this",
    "those",
    "to",
    "too",
    "try",
    "turn",
    "two",
    "until",
    "up",
    "update",
    "us",
    "use",
    "very",
    "wait",
    "want",
    "was",
    "we",
    "well",
    "were",
    "what",
    "whatever",
    "when",
    "where",
    "whether",
    "which",
    "while",
    "who",
    "why",
    "with",
    "without",
    "work",
    "would",
    "write",
    "yes",
    "yet",
    "you",
    "your",
    "aaj",
    "aap",
    "ab",
    "abhi",
    "acha",
    "agar",
    "aik",
    "aisa",
    "aise",
    "apna",
    "apne",
    "apni",
    "aur",
    "baad",
    "baqi",
    "bas",
    "batao",
    "bhejo",
    "bhi",
    "bohat",
    "chalo",
    "dekho",
    "dono",
    "ek",
    "hai",
    "hain",
    "ham",
    "hamara",
    "hamare",
    "hamari",
    "har",
    "ho",
    "hum",
    "humne",
    "iska",
    "iske",
    "iski",
    "isko",
    "isne",
    "itna",
    "jab",
    "jahan",
    "jaise",
    "jaldi",
    "jis",
    "jo",
    "ka",
    "kab",
    "kahan",
    "kaise",
    "kal",
    "kar",
    "karo",
    "kaun",
    "ke",
    "khud",
    "ki",
    "kis",
    "kitna",
    "kitne",
    "ko",
    "koi",
    "kuch",
    "kya",
    "kyun",
    "kyunke",
    "lekin",
    "magar",
    "main",
    "maine",
    "mat",
    "mein",
    "mera",
    "mere",
    "meri",
    "mujhe",
    "na",
    "nahi",
    "ne",
    "par",
    "pehle",
    "phir",
    "sab",
    "saath",
    "se",
    "shayad",
    "sirf",
    "thora",
    "tum",
    "tumhara",
    "tumhare",
    "tumhari",
    "tumne",
    "un",
    "unka",
    "unki",
    "unko",
    "uska",
    "uske",
    "uski",
    "usko",
    "usne",
    "wahan",
    "waise",
    "warna",
    "wo",
    "woh",
    "ya",
    "yahan",
    "yaar",
    "ye",
    "yeh",
];

/// Words that lead on to what follows. Where a sentence was cut in two, they begin
/// the second one: "right now. And can you", never "right now and. Can you".
const JOINING: &[&str] = &[
    "also", "and", "because", "but", "if", "like", "or", "since", "so", "that", "then", "when", "where",
    "which", "while", "agar", "aur", "jab", "jahan", "jaise", "jo", "ke", "kyunke", "lekin", "magar", "phir",
    "taake", "warna", "ya",
];

/// Words that may turn into a sign.
const SIGNS: &[(char, &[&str])] = &[
    ('%', &["percent", "feesad", "fisad", "pct"]),
    ('$', &["dollar", "dollars"]),
    ('\u{20ac}', &["euro", "euros"]),
    ('\u{a3}', &["pound", "pounds"]),
    ('\u{20b9}', &["rupee", "rupees", "rupay", "rupaye"]),
    ('&', &["and", "aur"]),
    ('+', &["plus"]),
    ('@', &["at", "at the rate", "at the rate of"]),
    ('.', &["dot", "point", "full stop", "period"]),
    (',', &["comma"]),
    ('?', &["question mark"]),
    ('!', &["exclamation mark"]),
    (':', &["colon"]),
    (';', &["semicolon"]),
    ('/', &["slash"]),
    ('_', &["underscore"]),
    ('-', &["dash", "hyphen", "minus"]),
    ('#', &["hash", "hashtag"]),
    ('\n', &["new line", "newline", "nayi line", "next line"]),
];

/// The longest group of words that is compared as one.
const GROUP: usize = 6;

/// The written text with the words that were spoken.
pub fn keep_words(spoken: &str, written: &str) -> String {
    let mut names = Names::default();
    let (spoken, written) = (Text::new(spoken, &mut names), Text::new(written, &mut names));
    if written.words.is_empty() {
        return written.raw.to_owned();
    }
    rebuild(&spoken, &written, &line_up(&spoken, &written))
}

/// One step along both texts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// These spoken words are these written words.
    Accept { spoken: usize, written: usize },
    /// A different word was written. Take the spoken one.
    Replace,
    /// Spoken words that may be left out.
    LeaveOut { spoken: usize },
    /// A spoken word is missing. Put it back.
    Restore,
    /// Nobody said this word.
    Remove,
}

impl Step {
    fn size(self) -> (usize, usize) {
        match self {
            Self::Accept { spoken, written } => (spoken, written),
            Self::Replace => (1, 1),
            Self::LeaveOut { spoken } => (spoken, 0),
            Self::Restore => (1, 0),
            Self::Remove => (0, 1),
        }
    }
}

/// Numbers for words, because every word of one text is compared with every word
/// of the other.
#[derive(Default)]
struct Names(HashMap<String, u32>);

impl Names {
    fn of(&mut self, name: String) -> u32 {
        let next = self.0.len() as u32;
        *self.0.entry(name).or_insert(next)
    }
}

struct Word {
    /// Lower case, without apostrophes.
    text: String,
    name: u32,
    /// The same for all spellings of a word.
    spelling: Option<u32>,
    is_number: bool,
    has_digit: bool,
}

impl Word {
    fn new(text: String, names: &mut Names) -> Self {
        Self {
            name: names.of(text.clone()),
            spelling: spelling(&text).map(|spelling| names.of(spelling)),
            is_number: numbers::is_part(&text),
            has_digit: text.contains(|character: char| character.is_ascii_digit()),
            text,
        }
    }

    fn is_digits(&self) -> bool {
        self.text.chars().all(|character| character.is_ascii_digit())
    }

    /// Whether both are only different spellings of one word.
    fn is_spelling_of(&self, other: &Self) -> bool {
        self.spelling.is_some() && self.spelling == other.spelling
    }
}

struct Text<'a> {
    raw: &'a str,
    ranges: Vec<Range<usize>>,
    words: Vec<Word>,
    /// `groups[n][i]` is the word made of `n + 2` words from `i` on.
    groups: Vec<Vec<Word>>,
    /// Short forms of the two words from here on.
    contracted: Vec<Vec<u32>>,
}

impl<'a> Text<'a> {
    fn new(raw: &'a str, names: &mut Names) -> Self {
        let ranges = word_ranges(raw);
        let plain: Vec<String> = ranges
            .iter()
            .map(|range| raw[range.clone()].to_lowercase().replace(['\'', '\u{2019}'], ""))
            .collect();
        let groups = (2..=GROUP)
            .map(|count| {
                plain
                    .windows(count)
                    .map(|group| Word::new(group.concat(), names))
                    .collect()
            })
            .collect();
        let contracted = plain
            .windows(2)
            .map(|pair| {
                CONTRACTED
                    .iter()
                    .filter(|(second, _)| *second == pair[1])
                    .map(|(_, short)| names.of(format!("{}{short}", pair[0])))
                    .collect()
            })
            .collect();
        Self {
            raw,
            ranges,
            words: plain.into_iter().map(|word| Word::new(word, names)).collect(),
            groups,
            contracted,
        }
    }

    /// Whether `count` words, at least two, from `first` on are one word of the
    /// other text.
    fn joins_to(&self, first: usize, count: usize, whole: &Word) -> bool {
        self.groups[count - 2].get(first).is_some_and(|joined| {
            joined.name == whole.name
                || (count == 2
                    && (joined.is_spelling_of(whole) || self.contracted[first].contains(&whole.name)))
        })
    }

    fn raw_word(&self, index: usize) -> &'a str {
        self.span(index, 1)
    }

    /// Several words together with what is between them.
    fn span(&self, first: usize, count: usize) -> &'a str {
        &self.raw[self.ranges[first].start..self.ranges[first + count - 1].end]
    }

    /// What stands before a word, or after the last one.
    fn gap(&self, index: usize) -> &'a str {
        let start = index.checked_sub(1).map_or(0, |before| self.ranges[before].end);
        let end = self.ranges.get(index).map_or(self.raw.len(), |range| range.start);
        &self.raw[start..end]
    }
}

/// Where the words are. Apostrophes inside them belong to them.
fn word_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = None;
    let mut characters = text.char_indices().chain([(text.len(), ' ')]).peekable();
    while let Some((index, character)) = characters.next() {
        let is_inside = character.is_alphanumeric()
            || (start.is_some()
                && matches!(character, '\'' | '\u{2019}')
                && characters.peek().is_some_and(|(_, next)| next.is_alphanumeric()));
        match start {
            None if is_inside => start = Some(index),
            Some(begin) if !is_inside => {
                ranges.push(begin..index);
                start = None;
            }
            _ => {}
        }
    }
    ranges
}

/// The cheapest way through both texts.
fn line_up(spoken: &Text, written: &Text) -> Vec<Step> {
    let (rows, columns) = (spoken.words.len(), written.words.len());
    let width = columns + 1;
    let mut cost = vec![0u32; (rows + 1) * width];
    let mut best = vec![Step::Remove; (rows + 1) * width];
    for i in (0..=rows).rev() {
        let omissions = omissions(&spoken.words[i..]);
        for j in (0..=columns).rev() {
            if (i, j) == (rows, columns) {
                continue;
            }
            let mut cheapest = u32::MAX;
            let mut offer = |step: Step, price: u32| {
                let (down, right) = step.size();
                let total = price + cost[(i + down) * width + j + right];
                if total < cheapest {
                    cheapest = total;
                    best[i * width + j] = step;
                }
            };
            if i < rows && j < columns {
                offer_words(spoken, written, i, j, &mut offer);
            }
            if i < rows {
                offer(Step::Restore, 2);
                for omission in &omissions {
                    if omission.is_allowed(written, j) {
                        offer(
                            Step::LeaveOut {
                                spoken: omission.count,
                            },
                            1,
                        );
                    }
                }
            }
            if j < columns {
                offer(Step::Remove, 2);
            }
            cost[i * width + j] = cheapest;
        }
    }
    let mut path = Vec::new();
    let (mut i, mut j) = (0, 0);
    while (i, j) != (rows, columns) {
        let step = best[i * width + j];
        let (down, right) = step.size();
        path.push(step);
        (i, j) = (i + down, j + right);
    }
    path
}

/// The ways in which the next words of both texts can belong together, each with
/// its price.
fn offer_words(spoken: &Text, written: &Text, i: usize, j: usize, offer: &mut impl FnMut(Step, u32)) {
    let accept = |spoken, written| Step::Accept { spoken, written };
    let (heard, word) = (&spoken.words[i], &written.words[j]);
    if heard.name == word.name {
        offer(accept(1, 1), 0);
    } else if heard.is_spelling_of(word) {
        offer(accept(1, 1), 1);
    } else {
        offer(Step::Replace, 3);
    }
    // "git hub" and "GitHub", in both directions.
    for count in 2..=GROUP {
        if spoken.joins_to(i, count, word) {
            offer(accept(count, 1), 1);
        }
        if written.joins_to(j, count, heard) {
            offer(accept(1, count), 1);
        }
    }
    if heard.is_number && word.has_digit {
        offer_numbers(spoken, written, i, j, offer);
    }
}

/// Words that may be missing in the written text.
struct Omission {
    count: usize,
    /// If this sign stands there instead.
    sign: Option<char>,
}

impl Omission {
    /// A currency can stand before its number: "$50".
    fn is_allowed(&self, written: &Text, j: usize) -> bool {
        self.sign
            .is_none_or(|sign| written.gap(j).contains(sign) || (j > 0 && written.gap(j - 1).contains(sign)))
    }
}

/// What may be left out of `words`, beginning with the first one.
fn omissions(words: &[Word]) -> Vec<Omission> {
    let mut found = Vec::new();
    if words
        .first()
        .is_some_and(|word| FILLERS.contains(&word.text.as_str()))
    {
        found.push(Omission { count: 1, sign: None });
    }
    for count in 1..=GROUP.min(words.len() / 2) {
        if is_stutter(words, count) {
            found.push(Omission { count, sign: None });
        }
    }
    for (sign, phrases) in SIGNS {
        for phrase in *phrases {
            let count = phrase.split(' ').count();
            let is_said =
                words.len() >= count && phrase.split(' ').zip(words).all(|(part, word)| part == word.text);
            if is_said {
                found.push(Omission {
                    count,
                    sign: Some(*sign),
                });
            }
        }
    }
    found
}

/// Whether the next `count` words are said once more right after.
fn is_stutter(words: &[Word], count: usize) -> bool {
    let is_meant = |word: &Word| word.is_number || (count == 1 && DOUBLED.contains(&word.text.as_str()));
    (0..count).all(|index| words[index].name == words[index + count].name)
        && !words[..count].iter().all(is_meant)
}

/// "teen hazar paanch sau" and "3,500", where the digits are two words.
fn offer_numbers(spoken: &Text, written: &Text, i: usize, j: usize, offer: &mut impl FnMut(Step, u32)) {
    let is_joined = |index: usize| index == 0 || matches!(written.gap(j + index), "," | "." | ":");
    let digits = written.words[j..]
        .iter()
        .enumerate()
        .take(4)
        .take_while(|(index, word)| word.is_digits() && is_joined(*index))
        .count();
    let number: Vec<&str> = spoken.words[i..]
        .iter()
        .take(2 * GROUP)
        .take_while(|word| word.is_number)
        .map(|word| word.text.as_str())
        .collect();
    for count in 1..=digits {
        for words in 1..=number.len() {
            if numbers::is_same(&number[..words], written.span(j, count)) {
                offer(
                    Step::Accept {
                        spoken: words,
                        written: count,
                    },
                    1,
                );
            }
        }
    }
}

fn rebuild(spoken: &Text, written: &Text, path: &[Step]) -> String {
    let mut result = String::with_capacity(written.raw.len() + 16);
    // A word that also stands there in small letters is no name.
    let small: HashSet<&str> = (0..written.words.len())
        .map(|index| written.raw_word(index))
        .filter(|word| !is_capital(word))
        .collect();
    let (mut i, mut j) = (0, 0);
    // Stands in for the gap before the next written word.
    let mut gap: Option<&str> = None;
    // Whether the next written word has to begin a sentence, or no longer does.
    let mut case = Case::AsWritten;
    // Line breaks that were dictated and have not been written yet.
    let mut breaks = "";
    for step in path {
        let before = gap.unwrap_or_else(|| written.gap(j));
        if i > 0 && step.size().0 > 0 && spoken.gap(i).contains('\n') {
            breaks = spoken.gap(i).trim_matches(' ');
        }
        let before = if breaks.is_empty() || before.contains('\n') || matches!(step, Step::Remove) {
            before
        } else {
            result.push_str(before.trim_end());
            breaks
        };
        if step.size().0 > 0 && !matches!(step, Step::LeaveOut { .. }) {
            breaks = "";
        }
        match *step {
            Step::Accept { written: count, .. } => {
                result.push_str(before);
                case.push(&mut result, written.span(j, count), &small);
                (gap, case) = (None, Case::AsWritten);
            }
            Step::Replace => {
                result.push_str(before);
                if is_capital(written.raw_word(j)) {
                    case = Case::Capital;
                }
                case.push(&mut result, spoken.raw_word(i), &small);
                (gap, case) = (None, Case::AsWritten);
            }
            Step::LeaveOut { .. } => {}
            Step::Restore => {
                let is_break = before.contains('\n');
                let is_last = j == written.words.len();
                let leads_on = JOINING.contains(&spoken.words[i].text.as_str());
                if !is_break && !result.is_empty() && (is_last || (ends_sentence(before) && !leads_on)) {
                    // It belongs to what came before.
                    result.push(' ');
                    result.push_str(spoken.raw_word(i));
                } else {
                    let begins = !is_last
                        && (result.is_empty() || (ends_sentence(before) && leads_on))
                        && is_capital(written.raw_word(j));
                    result.push_str(before);
                    if begins {
                        Case::Capital.push(&mut result, spoken.raw_word(i), &small);
                        case = Case::NoLongerFirst;
                    } else {
                        result.push_str(spoken.raw_word(i));
                    }
                    gap = Some(" ");
                }
            }
            Step::Remove => {
                let begins = result.is_empty() || ends_sentence(before);
                if begins && is_capital(written.raw_word(j)) {
                    case = Case::Capital;
                }
                let is_last = j + 1 == written.words.len();
                gap = (!is_last && (result.is_empty() || weight(before) > weight(written.gap(j + 1))))
                    .then_some(before);
            }
        }
        let (down, right) = step.size();
        (i, j) = (i + down, j + right);
    }
    result.push_str(written.gap(written.words.len()));
    let end = spoken.gap(spoken.words.len());
    if end.contains('\n') && !result.ends_with('\n') {
        result.push_str(end.trim_matches(' '));
    }
    result
}

/// What to do with the first letter of a word.
#[derive(Clone, Copy)]
enum Case {
    AsWritten,
    Capital,
    /// Another word was put before it.
    NoLongerFirst,
}

impl Case {
    /// `small` are the words that are written without a capital elsewhere.
    fn push(self, result: &mut String, word: &str, small: &HashSet<&str>) {
        let mut characters = word.chars();
        let first = characters.next();
        match (self, first) {
            (Self::Capital, Some(first)) => {
                result.extend(first.to_uppercase());
                result.push_str(characters.as_str());
            }
            (Self::NoLongerFirst, Some(first)) if is_ordinary(word, small) => {
                result.extend(first.to_lowercase());
                result.push_str(characters.as_str());
            }
            _ => result.push_str(word),
        }
    }
}

/// Whether its capital only comes from the beginning of the sentence. "WiFi" and
/// "I'm" keep theirs, and so does every name.
fn is_ordinary(word: &str, small: &HashSet<&str>) -> bool {
    let lower = word.to_lowercase();
    let is_i = lower == "i" || lower.starts_with("i'") || lower.starts_with("i\u{2019}");
    let has_more_capitals = word.chars().skip(1).any(char::is_uppercase);
    let plain = lower.replace(['\'', '\u{2019}'], "");
    !is_i && !has_more_capitals && (ORDINARY.contains(&plain.as_str()) || small.contains(lower.as_str()))
}

fn is_capital(word: &str) -> bool {
    word.starts_with(char::is_uppercase)
}

fn ends_sentence(gap: &str) -> bool {
    gap.contains(['.', '?', '!', '\n', '\u{6d4}'])
}

/// Which of two gaps says more.
fn weight(gap: &str) -> u8 {
    match gap {
        gap if ends_sentence(gap) => 2,
        gap if !gap.trim().is_empty() => 1,
        _ => 0,
    }
}

/// How a word ends, because the ending carries gender and number:
/// `gaya`, `gayi`, `gaye`.
#[derive(Debug)]
enum Ending {
    A,
    I,
    E,
    U,
    Consonant,
}

/// The same text for all spellings of a word, and only for them. `None` for words
/// that are too short to tell.
fn spelling(word: &str) -> Option<String> {
    if let Some(group) = SPELLINGS.iter().position(|group| group.contains(&word)) {
        return Some(format!("~{group}"));
    }
    // "bees" is twenty, whatever looks like it.
    if let Some(number) = numbers::name(word) {
        return Some(format!("~{number}"));
    }
    let letters: Vec<char> = word.chars().collect();
    let is_odd = letters.iter().any(char::is_ascii_digit)
        || letters
            .windows(3)
            .any(|three| three[0] == three[1] && three[1] == three[2]);
    if is_odd {
        return None;
    }
    let (bones, ending, vowels) = (consonants(word), ending(word), vowels(word));
    match bones.chars().count() {
        // Short words often differ in nothing but a vowel, or its length: "kal"
        // and "kul", "kam" (little) and "kaam" (work).
        0 | 1 => None,
        2 if vowels.len() < 2 => None,
        2 => Some(format!("~{bones} {ending:?} {vowels}")),
        // So do names: "bilal" and "balal".
        3 => {
            let vowels = vowels.replace('e', "i").replace('o', "u");
            Some(format!("~{bones} {ending:?} {vowels}"))
        }
        _ => Some(format!("~{bones} {ending:?}")),
    }
}

fn is_vowel(character: char) -> bool {
    matches!(character, 'a' | 'e' | 'i' | 'o' | 'u')
}

/// Consonants with interchangeable spellings merged. An `h` after a consonant
/// only marks a breath (`bhai`), and `y` is a consonant where a vowel follows
/// (`gaya`), even if it is left out (`kia`).
fn consonants(word: &str) -> String {
    let word: Vec<char> = word
        .replace("sh", "S")
        .replace("ch", "C")
        .replace("ph", "f")
        .replace("ck", "k")
        .replace('q', "k")
        .replace('v', "w")
        .replace('x', "ks")
        .replace("ce", "se")
        .replace("ci", "si")
        .replace('c', "k")
        .chars()
        .collect();
    let mut bones = String::new();
    for (index, character) in word.iter().copied().enumerate() {
        let before = index.checked_sub(1).map(|before| word[before]);
        let after = word.get(index + 1).copied();
        if before == Some(character) {
            continue;
        }
        match character {
            'i' if matches!(after, Some('a' | 'e' | 'o')) => bones.push('y'),
            'h' if before.is_none_or(is_vowel) && after.is_some() => bones.push('h'),
            'y' if after.is_some_and(is_vowel) => bones.push('y'),
            'h' | 'y' => {}
            _ if is_vowel(character) => {}
            _ => bones.push(character),
        }
    }
    bones
}

/// The vowels without their length: `kaam` and `kam` are both "a".
fn vowels(word: &str) -> String {
    let mut found = String::new();
    let mut last = None;
    for character in word.chars() {
        if is_vowel(character) && last != Some(character) {
            found.push(character);
        }
        last = Some(character);
    }
    found
}

fn ending(word: &str) -> Ending {
    // A silent h: `yeh`, `pandrah`.
    let word = match word.strip_suffix('h') {
        Some(rest) if rest.ends_with(is_vowel) => rest,
        _ => word,
    };
    if ["ay", "ey", "ai", "ei"].iter().any(|end| word.ends_with(end)) {
        return Ending::E;
    }
    if word.ends_with("ee") {
        return Ending::I;
    }
    match word.chars().last() {
        Some('a') => Ending::A,
        Some('i' | 'y') => Ending::I,
        Some('e') => Ending::E,
        Some('o' | 'u') => Ending::U,
        _ => Ending::Consonant,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(cases: &[(&str, &str, &str)]) {
        for (spoken, written, expected) in cases {
            assert_eq!(keep_words(spoken, written), *expected, "heard: {spoken}");
        }
    }

    #[test]
    fn punctuation_capitals_and_spelling_are_accepted() {
        check(&[
            (
                "assalam o alaikum bilal bhai kal ki meeting 3 baje hai",
                "Assalam o alaikum Bilal bhai, kal ki meeting 3 baje hai.",
                "Assalam o alaikum Bilal bhai, kal ki meeting 3 baje hai.",
            ),
            (
                "hindostan ko aazaadi kab mili",
                "Hindustan ko azadi kab mili?",
                "Hindustan ko azadi kab mili?",
            ),
            ("wo nahin aaye ga", "Woh nahi aaye ga.", "Woh nahi aaye ga."),
            ("bahut acha", "Bohat acha.", "Bohat acha."),
            (
                "git hub pe push karo",
                "GitHub pe push karo.",
                "GitHub pe push karo.",
            ),
            ("whatsapp karo", "Whats App karo.", "Whats App karo."),
            (
                "i dont think its done",
                "I don't think it's done.",
                "I don't think it's done.",
            ),
            (
                "i am sure we will win",
                "I'm sure we'll win.",
                "I'm sure we'll win.",
            ),
        ]);
    }

    #[test]
    fn other_words_are_put_back() {
        check(&[
            // Seen on real speech, all from one small model.
            (
                "launch agle mahine ki dus tareekh ko hoga",
                "Launch agle mahine ki dusri tareekh ko hoga.",
                "Launch agle mahine ki dus tareekh ko hoga.",
            ),
            (
                "us ko do din aur chahiye",
                "Us ko do din chahiye.",
                "Us ko do din aur chahiye.",
            ),
            (
                "naye design par baat ki",
                "Naye design par baat kiya.",
                "Naye design par baat ki.",
            ),
            (
                "discount bees percent hai",
                "Discount bhes percent hai.",
                "Discount bees percent hai.",
            ),
            (
                "ghazali ki paidaish ka saal kya hai",
                "Ghazali ki pyaadh ka saal kya hai?",
                "Ghazali ki paidaish ka saal kya hai?",
            ),
            (
                "pakistan ko aazaadi kab mili",
                "Pakistan ki azadi kab mili?",
                "Pakistan ko azadi kab mili?",
            ),
            ("wo ghar gayi thi", "Woh ghar gaya tha.", "Woh ghar gayi thi."),
            ("tum ne kya kiya", "Tum ne kiya kya?", "Tum ne kya kiya?"),
            ("kal ka din", "Kul ka din.", "Kal ka din."),
            (
                "mujhe bohat kaam hai",
                "Mujhe bohat kam hai.",
                "Mujhe bohat kaam hai.",
            ),
            (
                "us ka naam balal hai",
                "Us ka naam Bilal hai.",
                "Us ka naam Balal hai.",
            ),
            ("cancer ka darjaah", "Cancer ka darjaaah.", "Cancer ka darjaah."),
        ]);
    }

    #[test]
    fn missing_and_added_words_find_their_place() {
        check(&[
            ("aur kal milte hain", "Kal milte hain.", "Aur kal milte hain."),
            ("to ali ko bata do", "Ali ko bata do.", "To Ali ko bata do."),
            (
                "kal milte hain inshallah",
                "Kal milte hain.",
                "Kal milte hain inshallah.",
            ),
            (
                "acha to kal aana parson nahi",
                "Acha, kal aana. Nahi.",
                "Acha, to kal aana parson. Nahi.",
            ),
            (
                "send file to ali",
                "Please send the file to Ali.",
                "Send file to Ali.",
            ),
            ("theek hai kal", "Theek hai, bhai. Kal.", "Theek hai. Kal."),
        ]);
    }

    /// All from real dictations of one user, where every third long one ended
    /// sentences with "and".
    #[test]
    fn joining_words_begin_the_next_sentence() {
        check(&[
            (
                "there are a lot of issues in it right now and can you perform proper testing",
                "There are a lot of issues in it right now. Can you perform proper testing?",
                "There are a lot of issues in it right now. And can you perform proper testing?",
            ),
            (
                "and make the clipboard feature optional",
                "Make the clipboard feature optional.",
                "And make the clipboard feature optional.",
            ),
            (
                "the paper in the form of word file and the word file will use endnote",
                "The paper in the form of Word file. The Word file will use EndNote.",
                "The paper in the form of Word file. And the Word file will use EndNote.",
            ),
            (
                "it will miss and hit and there are a lot of other issues",
                "It will miss and hit. There are a lot of other issues.",
                "It will miss and hit. And there are a lot of other issues.",
            ),
            (
                "wo is tarah se hai ke chaalis minute ka hoga",
                "Wo is tarah se hai. Chaalis minute ka hoga.",
                "Wo is tarah se hai. Ke Chaalis minute ka hoga.",
            ),
            // A name, "I" and WiFi keep their capitals.
            (
                "call me later and ali will come",
                "Call me later. Ali will come.",
                "Call me later. And Ali will come.",
            ),
            (
                "that is fine but i am late",
                "That is fine. I am late.",
                "That is fine. But I am late.",
            ),
            (
                "it is fast and wifi works",
                "It is fast. WiFi works.",
                "It is fast. And WiFi works.",
            ),
            // Cut off in the middle of a sentence.
            (
                "it works over wifi and",
                "It works over WiFi.",
                "It works over WiFi and.",
            ),
            // Other words still belong to what came before.
            (
                "i will do it tomorrow then we talk",
                "I will do it. Then we talk.",
                "I will do it tomorrow. Then we talk.",
            ),
        ]);
    }

    #[test]
    fn fillers_and_stutters_may_go_but_not_doubled_words() {
        check(&[
            (
                "um can you can you check if the the backup ran",
                "Can you check if the backup ran?",
                "Can you check if the backup ran?",
            ),
            (
                "kabhi kabhi aisa hota hai",
                "Kabhi aisa hota hai.",
                "Kabhi kabhi aisa hota hai.",
            ),
            ("code 3 3 7", "Code 37.", "Code 3 37."),
        ]);
    }

    #[test]
    fn digits_are_accepted_when_they_are_right() {
        check(&[
            (
                "teen hazar paanch sau rupay bhej do",
                "3,500 rupay bhej do.",
                "3,500 rupay bhej do.",
            ),
            (
                "meeting sarhe teen baje hai char baje nahi",
                "Meeting 3:30 baje hai, 4 baje nahi.",
                "Meeting 3:30 baje hai, 4 baje nahi.",
            ),
            (
                "room number three oh four",
                "Room number 34.",
                "Room number three oh four.",
            ),
            (
                "mera number zero three hundred one two three hai",
                "Mera number 030123 hai.",
                "Mera number zero three hundred one two three hai.",
            ),
        ]);
    }

    #[test]
    fn words_may_become_signs() {
        check(&[
            ("20 percent off hai", "20% off hai.", "20% off hai."),
            ("it costs 50 dollars", "It costs $50.", "It costs $50."),
            (
                "ali at gmail dot com par bhejo",
                "ali@gmail.com par bhejo.",
                "ali@gmail.com par bhejo.",
            ),
            ("version 2 point 3 mein", "Version 2.3 mein.", "Version 2.3 mein."),
            ("kya haal hai question mark", "Kya haal hai?", "Kya haal hai?"),
            ("20 percent off hai", "20 off hai.", "20 percent off hai."),
        ]);
    }

    #[test]
    fn layout_and_other_scripts_survive() {
        check(&[
            // "new line" has become a line break before the model sees it.
            (
                "salam ali\nkal milte hain",
                "Salam Ali, kal milte hain.",
                "Salam Ali,\nkal milte hain.",
            ),
            (
                "salam ali\nkal milte hain",
                "Salam Ali,\nKal milte hain.",
                "Salam Ali,\nKal milte hain.",
            ),
            ("pehla\n\ndoosra kaam\n", "Pehla kaam.", "Pehla\n\ndoosra kaam.\n"),
            (
                "pehla kaam test dusra kaam deploy",
                "- Pehla kaam: test\n- Dusra kaam: deploy",
                "- Pehla kaam: test\n- Dusra kaam: deploy",
            ),
            ("کل ملتے ہیں", "کل ملتے ہیں۔", "کل ملتے ہیں۔"),
            ("kal", "", ""),
            ("", "Kal.", "."),
        ]);
    }

    #[test]
    fn a_long_text_is_compared_quickly() {
        let spoken = "aaj ki meeting mein hum ne website ke naye design par baat ki ".repeat(110);
        let started = std::time::Instant::now();
        assert_eq!(keep_words(&spoken, &spoken), spoken);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }
}
