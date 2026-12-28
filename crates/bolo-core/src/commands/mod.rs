//! Commands that are understood without the language model: "open Chrome",
//! "chrome band karo", "search for the weather in Lahore", "type hello", "likho ke
//! main raste mein hoon", "what time is it".
//!
//! A small model gets these right most of the time. That is not enough: asked to
//! close Chrome, one opened it. Rules get them right every time, and at once. They
//! only say something if they understand the whole command; all others are for the
//! model, see [`crate::assistant`].

mod inquiries;

pub use inquiries::{inquiry, is_question, Inquiry};

use chrono::{DateTime, Local};

use crate::assistant::{best_match, has_documents, page_of, search_address, Folder, Plan, Step, MOST_STEPS};

/// What the app is called that is in front, before Bolo has looked it up.
pub const THIS: &str = "this";

const YOUTUBE: &str = "https://www.youtube.com/results?search_query={query}";
/// The name of an app is no longer than this.
const LONGEST_NAME: usize = 6;
const LONGEST_QUERY: usize = 16;

/// Said around a command, and no part of it.
const BEFORE: &[&str] = &[
    "please",
    "kindly",
    "so",
    "ok",
    "okay",
    "hey",
    "hi",
    "hello",
    "bolo",
    "now",
    "and",
    "then",
    "just",
    "can you",
    "can u",
    "could you",
    "would you",
    "will you",
    "i want you to",
    "i want to",
    "i need you to",
    "you have to",
    "go ahead and",
    "lets",
    "zara",
    "yaar",
    "bhai",
    "acha",
    "achha",
    "mujhe",
    "mere liye",
    "ab",
    "abhi",
    "to",
    "suno",
    "jaldi se",
    "um",
    "uh",
];
const AFTER: &[&str] = &[
    "please",
    "for me",
    "now",
    "right now",
    "quickly",
    "thanks",
    "thank you",
    "bolo",
    "yaar",
    "bhai",
    "zara",
    "na",
    "abhi",
    "jaldi",
    "jaldi se",
    "mere liye",
    "ok",
    "okay",
];

const OPEN: &[&str] = &[
    "open up",
    "open",
    "launch",
    "start",
    "run",
    "go to",
    "switch to",
    "show me",
    "show",
    "bring up",
];
const OPEN_URDU: &[&str] = &[
    "kholo",
    "khol do",
    "kholdo",
    "khol dena",
    "khol dein",
    "khol den",
    "khol de",
    "khol ke do",
    "khol kar do",
    "kholna",
    "khol",
    "open karo",
    "open kar do",
    "open kardo",
    "open kar dena",
    "open kar den",
    "start karo",
    "start kar do",
    "launch karo",
    "chalao",
    "chala do",
    "chalu karo",
    "chalu kar do",
];
const CLOSE: &[&str] = &[
    "close down",
    "shut down",
    "close",
    "quit",
    "exit",
    "stop",
    "end",
    "kill",
    "terminate",
];
const CLOSE_URDU: &[&str] = &[
    "band karo",
    "band kar do",
    "band kardo",
    "band kar dena",
    "band kar den",
    "band kar dein",
    "bund karo",
    "bund kar do",
    "bund kardo",
    "bandh karo",
    "bandh kar do",
    "close karo",
    "close kar do",
    "close kardo",
    "quit karo",
    "stop karo",
    "stop kar do",
    "khatam karo",
    "khatam kar do",
    "roko",
    "rok do",
];
const SEARCH: &[&str] = &[
    "search the web for",
    "search the internet for",
    "search on google for",
    "search google for",
    "search in google for",
    "search for",
    "search",
    "google for",
    "google",
    "look up",
];
const SEARCH_URDU: &[&str] = &[
    "search karo",
    "search kar do",
    "search kardo",
    "search karke do",
    "dhoondo",
    "dhundo",
    "dhoond do",
    "dhund do",
    "talash karo",
    "google karo",
    "google kar do",
];
/// Where to search, said last or first.
const ON_THE_WEB: &[&str] = &[
    "on google",
    "in google",
    "on the internet",
    "on the web",
    "online",
    "in the browser",
    "in chrome",
];
const ON_THE_WEB_URDU: &[&str] = &[
    "google par",
    "google pe",
    "google mein",
    "google me",
    "google main",
    "internet par",
    "internet pe",
];
const PLAY_URDU: &[&str] = &["lagao", "laga do", "chalao", "chala do"];

/// What follows is written as it was said.
const TYPE: &[&str] = &["type karo", "type kar do", "type"];
/// The same, but only before "ke": "agenda likho" asks for one.
const WRITE_THAT: &[&str] = &[
    "likho",
    "likh do",
    "likhdo",
    "likh dena",
    "likh den",
    "likh dein",
    "likh lo",
    "likhna",
    "note karo",
    "note kar lo",
    "note kar do",
    "type karo",
    "type kar do",
];
const THAT: &[&str] = &["ke", "ki", "k", "kay", "keh"];
/// "Ali ko message likho ke …": only these words, and nothing that a letter needs.
const MESSAGE: &[&str] = &["message", "msg", "paigham", "text", "jawab", "reply"];
const OPENED: &[&str] = &["khol kar", "khol ke", "khol k", "kholkar", "kholke"];
const INSIDE: &[&str] = &["mein", "main", "mai", "may", "me", "par", "pe"];

/// Around the name of an app.
const ARTICLES: &[&str] = &["the", "my", "a", "an"];
const KINDS: &[&str] = &[
    "app",
    "application",
    "program",
    "software",
    "window",
    "ko",
    "bhi",
    "also",
    "too",
];
/// "Close this", "is ko band karo": the app in front.
const POINTING: &[&str] = &[
    "this", "that", "it", "is", "isko", "isay", "ise", "ye", "yeh", "this one", "current",
];
/// The computer itself is not an app.
const COMPUTER: &[&str] = &["computer", "laptop", "pc", "system", "windows", "machine"];
const EVERYTHING: &[&str] = &[
    "everything",
    "all",
    "all apps",
    "all windows",
    "sab",
    "sab kuch",
    "sab apps",
];
/// Without one of these in it, a command is not about closing anything.
const CLOSING: &[&str] = &[
    "close",
    "closed",
    "quit",
    "exit",
    "stop",
    "end",
    "kill",
    "terminate",
    "shut",
    "band",
    "bund",
    "bandh",
    "khatam",
    "roko",
    "rok",
];
/// Between two commands, as in "close Word and open Chrome".
const AND: &[&str] = &["and", "aur", "then", "phir", "plus"];
/// If one of these follows, the command has another part.
const JOINING: &[&str] = &["and", "aur", "then", "phir", "plus", "or", "ya", "uske", "after"];

/// Without another word these are no command. Speech models hear "you" and "Thank
/// you." where nobody spoke.
const FILLERS: &[&str] = &[
    "you", "thank", "thanks", "very", "much", "watching", "bye", "goodbye", "hmm", "hm", "mm", "mhm", "huh",
    "oh", "ah", "eh", "yeah", "yes", "no", "nope", "the", "for", "in", "it", "is", "this", "that", "well",
    "what", "but",
];

const YES: &[&str] = &[
    "yes",
    "yes please",
    "yes do it",
    "yeah",
    "yep",
    "yup",
    "sure",
    "right",
    "correct",
    "confirm",
    "do it",
    "go ahead",
    "ok",
    "okay",
    "han",
    "haan",
    "haan ji",
    "ji",
    "jee",
    "ji haan",
    "jee haan",
    "bilkul",
    "theek hai",
    "thik hai",
    "kar do",
    "kardo",
    "haan kar do",
];
const NO: &[&str] = &[
    "no",
    "no thanks",
    "nope",
    "cancel",
    "stop",
    "dont",
    "dont do it",
    "never mind",
    "nevermind",
    "leave it",
    "nahi",
    "nahin",
    "nai",
    "mat karo",
    "nahi karo",
    "rehne do",
    "rehne dein",
    "ruko",
    "chhoro",
    "choro",
];

const HELP: &[&str] = &[
    "help",
    "help me",
    "what can you do",
    "what can you do for me",
    "what do you do",
    "what can i say",
    "what are your commands",
    "tum kya kar sakte ho",
    "tum kya kya kar sakte ho",
    "aap kya kar sakte hain",
    "aap kya kya kar sakte hain",
    "kya kar sakte ho",
    "madad",
    "madad karo",
];
const ABILITIES: &str =
    "Bolo opens and closes apps, opens folders and web pages, searches the web, writes, and \
                         tells the time. Say \u{201c}open Chrome\u{201d} or \u{201c}write a letter to my \
                         landlord\u{201d}.";

const TIME: &[&str] = &[
    "time",
    "the time",
    "what time is it",
    "what is the time",
    "whats the time",
    "tell me the time",
    "tell me what time it is",
    "what time is it right now",
    "time kya hai",
    "time kya hua hai",
    "time kya ho raha hai",
    "kya time hai",
    "kya time hua hai",
    "kya time ho raha hai",
    "time batao",
    "time bata do",
    "kitne baje hain",
    "kitne baj rahe hain",
    "kitne baj gaye",
    "waqt kya hai",
    "waqt kya hua hai",
];
const DATE: &[&str] = &[
    "date",
    "the date",
    "todays date",
    "what is the date",
    "what is the date today",
    "what is todays date",
    "whats the date",
    "whats the date today",
    "whats todays date",
    "what date is it",
    "what day is it",
    "what day is it today",
    "what day is today",
    "which day is it",
    "aaj kya tareekh hai",
    "aaj ki tareekh kya hai",
    "aaj kya date hai",
    "aaj ki date kya hai",
    "aaj kaunsa din hai",
    "aaj kaun sa din hai",
    "aaj konsa din hai",
    "aaj kya din hai",
];

/// One word as it was said, and how it is compared.
struct Word<'a> {
    said: &'a str,
    plain: String,
}

type Words<'a, 'b> = &'b [Word<'a>];

fn words(text: &str) -> Vec<Word<'_>> {
    text.split_whitespace()
        .map(|said| Word {
            said,
            plain: said
                .to_lowercase()
                .replace(['\'', '\u{2019}'], "")
                .trim_matches(|letter: char| !letter.is_alphanumeric() && letter != '+')
                .to_owned(),
        })
        .collect()
}

/// Whether there is anything in it that can be a command. Noise is sometimes
/// heard as "½", "you" or a full stop.
pub fn is_command(text: &str) -> bool {
    let is_filler = |word: &str| {
        FILLERS.contains(&word)
            || [BEFORE, AFTER].iter().any(|phrases| {
                phrases
                    .iter()
                    .any(|phrase| phrase.split(' ').any(|part| part == word))
            })
    };
    let has_letters = |word: &str| word.chars().filter(|letter| letter.is_alphabetic()).count() >= 2;
    words(text)
        .iter()
        .any(|word| has_letters(&word.plain) && !is_filler(&word.plain))
}

/// Whether the user wants to know what can be said.
pub fn asks_for_help(spoken: &str) -> bool {
    let all = words(spoken);
    HELP.contains(&plain(without_politeness(&all)).as_str())
}

/// Whether it says yes or no, and nothing else.
pub fn answer(text: &str) -> Option<bool> {
    let all = words(text);
    let answer = plain(without_politeness(&all));
    if YES.contains(&answer.as_str()) {
        Some(true)
    } else if NO.contains(&answer.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// How many words `phrase` has, if `words` begin with it.
fn begins(words: Words, phrase: &str) -> Option<usize> {
    let mut count = 0;
    for part in phrase.split(' ') {
        if words.get(count)?.plain != part {
            return None;
        }
        count += 1;
    }
    Some(count)
}

fn ends(words: Words, phrase: &str) -> Option<usize> {
    let count = phrase.split(' ').count();
    let start = words.len().checked_sub(count)?;
    begins(&words[start..], phrase)
}

/// What is left after the longest of these phrases at the beginning.
fn after<'a, 'b>(words: Words<'a, 'b>, phrases: &[&str]) -> Option<Words<'a, 'b>> {
    let count = phrases.iter().filter_map(|phrase| begins(words, phrase)).max()?;
    Some(&words[count..])
}

fn before<'a, 'b>(words: Words<'a, 'b>, phrases: &[&str]) -> Option<Words<'a, 'b>> {
    let count = phrases.iter().filter_map(|phrase| ends(words, phrase)).max()?;
    Some(&words[..words.len() - count])
}

fn without_politeness<'a, 'b>(mut words: Words<'a, 'b>) -> Words<'a, 'b> {
    // "Open Bolo" means the app, not somebody who is spoken to.
    let is_only_a_verb = |words: Words| {
        [OPEN, OPEN_URDU, CLOSE, CLOSE_URDU]
            .iter()
            .any(|verbs| after(words, verbs).is_some_and(<[Word]>::is_empty))
    };
    loop {
        let shorter = after(words, BEFORE).or_else(|| before(words, AFTER));
        match shorter {
            Some(shorter) if !shorter.is_empty() && !is_only_a_verb(shorter) => words = shorter,
            _ => return words,
        }
    }
}

/// The name of an app without what is said around it: first all that can belong to
/// it, as in "Whats App", and then without "the" and "app".
fn names<'a, 'b>(mut words: Words<'a, 'b>) -> Vec<Words<'a, 'b>> {
    if let Some(shorter) = before(words, &["ko"]).filter(|shorter| !shorter.is_empty()) {
        words = shorter;
    }
    let mut names = vec![words];
    while let Some(shorter) = after(words, ARTICLES)
        .or_else(|| before(words, KINDS))
        .filter(|shorter| !shorter.is_empty())
    {
        words = shorter;
        names.push(words);
    }
    names
}

/// The app that is meant, by one of these names.
fn find(names: &[Words], apps: &[&str]) -> Option<usize> {
    names
        .iter()
        .find_map(|name| best_match(&plain(name), apps.iter().copied()))
}

fn plain(words: Words) -> String {
    words
        .iter()
        .map(|word| word.plain.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn said(words: Words) -> String {
    let text = words.iter().map(|word| word.said).collect::<Vec<_>>().join(" ");
    text.trim_end_matches(['.', '?', '!', ',']).to_owned()
}

fn has_more(words: Words) -> bool {
    words.iter().any(|word| JOINING.contains(&word.plain.as_str()))
}

fn one(step: Step) -> Option<Plan> {
    Some(Plan {
        steps: vec![step],
        ..Plan::default()
    })
}

/// What to do about `spoken`, if it is one of the usual commands. `apps` are the
/// names in the Start menu.
pub fn plan(spoken: &str, apps: &[&str]) -> Option<Plan> {
    let all = words(spoken);
    let command = without_politeness(&all);
    // First, because everything after it is meant literally.
    verbatim(&all, apps)
        .or_else(|| question(command, Local::now()))
        .or_else(|| single(command, apps))
        .or_else(|| several(command, apps))
}

/// "Type see you tomorrow", "Ali ko message likho ke main raste mein hoon" or
/// "Notepad kholo aur likho ke …": the words that follow are the text.
fn verbatim(all: Words, apps: &[&str]) -> Option<Plan> {
    let mut command = all;
    while let Some(shorter) = after(command, BEFORE).filter(|shorter| !shorter.is_empty()) {
        command = shorter;
    }
    let (place, text) = (0..command.len()).find_map(|start| {
        let rest = &command[start..];
        let text = after(rest, WRITE_THAT)
            .and_then(|rest| after(rest, THAT))
            .or_else(|| after(rest, TYPE))?;
        Some((&command[..start], text))
    })?;
    if text.is_empty() {
        return None;
    }
    let mut steps = Vec::new();
    if !place.is_empty() && !is_message(place, apps) {
        steps.push(Step::OpenApp {
            app: editor(place, apps)?,
        });
    }
    let text = text.iter().map(|word| word.said).collect::<Vec<_>>().join(" ");
    steps.push(Step::Write {
        text: sentence(&text),
    });
    Some(Plan {
        steps,
        is_verbatim: true,
        ..Plan::default()
    })
}

/// "Ali ko message": it goes to where the cursor is. In which app, nobody said.
fn is_message(place: Words, apps: &[&str]) -> bool {
    let is_app = |word: &Word| best_match(&word.plain, apps.iter().copied()).is_some();
    before(place, MESSAGE).is_some_and(|rest| rest.len() < LONGEST_NAME && !rest.iter().any(is_app))
}

/// The app in "Notepad kholo aur", "open Word and", "Notepad khol kar" and "Notepad
/// mein".
fn editor(place: Words, apps: &[&str]) -> Option<String> {
    if let Some(opening) = before(place, AND) {
        return match open(opening, apps)?.steps.pop()? {
            Step::OpenApp { app } => Some(app),
            _ => None,
        };
    }
    let is_opened = before(place, OPENED);
    let name = is_opened.or_else(|| before(place, INSIDE))?;
    let app = apps[find(&names(name), apps)?];
    (is_opened.is_some() || has_documents(app)).then(|| app.to_owned())
}

fn single(command: Words, apps: &[&str]) -> Option<Plan> {
    close(command, apps)
        .or_else(|| search(command, apps))
        .or_else(|| open(command, apps))
}

/// "Close the calculator and open Notepad", or "Chrome aur WhatsApp kholo": every
/// part is a command, or the name of an app to which the verb next to it belongs.
fn several(command: Words, apps: &[&str]) -> Option<Plan> {
    let parts: Vec<Words> = command
        .split_inclusive(|word| AND.contains(&word.plain.as_str()) || word.said.ends_with(','))
        .map(|part| match part.split_last() {
            Some((last, rest)) if AND.contains(&last.plain.as_str()) => rest,
            _ => part,
        })
        .map(without_politeness)
        .filter(|part| !part.is_empty())
        .collect();
    if !(2..=MOST_STEPS).contains(&parts.len()) {
        return None;
    }
    let complete: Vec<Option<Plan>> = parts.iter().map(|part| single(part, apps)).collect();
    let mut whole = Plan::default();
    for (index, part) in parts.iter().enumerate() {
        let plan = match &complete[index] {
            Some(plan) => plan.clone(),
            None => {
                let before = complete[..index].iter().rev().flatten().next();
                let verb = before.or_else(|| complete[index..].iter().flatten().next())?;
                same_for(part, verb, apps)?
            }
        };
        if plan.refusal.is_some() {
            return Some(plan);
        }
        whole.steps.extend(plan.steps);
    }
    Some(whole)
}

/// What `other` does, with the app that `name` is.
fn same_for(name: Words, other: &Plan, apps: &[&str]) -> Option<Plan> {
    let names = names(name);
    match other.steps.first()? {
        Step::OpenApp { .. } | Step::OpenWebsite { .. } => open_named(&names, apps),
        Step::CloseApp { .. } => one(Step::CloseApp {
            app: apps[find(&names, apps)?].to_owned(),
            window: None,
        }),
        _ => None,
    }
}

/// The time and the date need neither a language model nor a web page.
fn question(command: Words, now: DateTime<Local>) -> Option<Plan> {
    let question = plain(command);
    let answer = if TIME.contains(&question.as_str()) {
        now.format("It is %-I:%M %p.").to_string()
    } else if DATE.contains(&question.as_str()) {
        now.format("Today is %A, %-d %B %Y.").to_string()
    } else if HELP.contains(&question.as_str()) {
        ABILITIES.to_owned()
    } else {
        return None;
    };
    Some(Plan {
        answer: Some(answer),
        ..Plan::default()
    })
}

/// Whether the command is about closing something, in whatever words.
pub fn is_about_closing(spoken: &str) -> bool {
    let all = words(spoken);
    let command = without_politeness(&all);
    after(command, CLOSE).is_some() || before(command, CLOSE_URDU).is_some()
}

/// Whether closing something can be a part of it at all.
pub fn mentions_closing(spoken: &str) -> bool {
    words(spoken)
        .iter()
        .any(|word| CLOSING.contains(&word.plain.as_str()))
}

fn open(command: Words, apps: &[&str]) -> Option<Plan> {
    let wanted = after(command, OPEN).or_else(|| before(command, OPEN_URDU))?;
    if wanted.is_empty() || wanted.len() > LONGEST_NAME || has_more(wanted) {
        return None;
    }
    open_named(&names(wanted), apps)
}

fn open_named(names: &[Words], apps: &[&str]) -> Option<Plan> {
    let folder = names.iter().find_map(|name| folder_of(name));
    let is_folder = names[0].iter().any(|word| word.plain == "folder");
    if let (Some(folder), true) = (folder, is_folder) {
        return one(Step::OpenFolder { folder });
    }
    if let Some(index) = find(names, apps) {
        return one(Step::OpenApp {
            app: apps[index].to_owned(),
        });
    }
    let page = names
        .iter()
        .find_map(|name| page_of(&plain(name)).map(str::to_owned).or_else(|| site_of(name)));
    one(match page {
        Some(url) => Step::OpenWebsite { url },
        None => Step::OpenFolder { folder: folder? },
    })
}

/// "The downloads folder", "documents ka folder".
fn folder_of(name: Words) -> Option<Folder> {
    let name = before(name, &["folder"]).unwrap_or(name);
    let name = before(name, &["ka", "wala"]).unwrap_or(name);
    Folder::named(&plain(after(name, ARTICLES).unwrap_or(name)))
}

/// An address that was said in full, such as "wikipedia.org".
fn site_of(name: Words) -> Option<String> {
    let [word] = name else {
        return None;
    };
    let (rest, ending) = word.plain.rsplit_once('.')?;
    let is_label = |label: &str| {
        !label.is_empty()
            && label
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || letter == '-')
    };
    let is_ending =
        (2..=8).contains(&ending.len()) && ending.chars().all(|letter| letter.is_ascii_lowercase());
    (is_ending && rest.split('.').all(is_label)).then(|| format!("https://{}", word.plain))
}

fn close(command: Words, apps: &[&str]) -> Option<Plan> {
    let wanted = after(command, CLOSE).or_else(|| before(command, CLOSE_URDU))?;
    if wanted.is_empty() || wanted.len() > LONGEST_NAME || has_more(wanted) {
        return None;
    }
    let names = names(wanted);
    let name = plain(names.last()?);
    let refusal = if COMPUTER.contains(&name.as_str()) {
        Some("Bolo closes single apps, but does not switch the computer off.")
    } else if EVERYTHING.contains(&name.as_str()) {
        Some("Bolo closes one app at a time. Say which one.")
    } else {
        None
    };
    if let Some(refusal) = refusal {
        return Some(Plan {
            refusal: Some(refusal.into()),
            ..Plan::default()
        });
    }
    // "Close this" and "close this program" both mean the one in front.
    let is_here = POINTING.contains(&name.as_str()) || KINDS.contains(&name.as_str());
    let app = if is_here {
        THIS.to_owned()
    } else {
        find(&names, apps).map_or_else(|| title(&name), |index| apps[index].to_owned())
    };
    one(Step::CloseApp { app, window: None })
}

fn search(command: Words, apps: &[&str]) -> Option<Plan> {
    // "Google Chrome" and "Google Maps" are no searches for Chrome and maps.
    let is_name = |words: Words| {
        let name = plain(words);
        best_match(&name, apps.iter().copied()).is_some() || page_of(&name).is_some()
    };
    if is_name(command) {
        return None;
    }
    let video = after(
        command,
        &["search youtube for", "search on youtube for", "youtube search"],
    )
    .or_else(|| {
        before(command, &["on youtube", "in youtube"])
            .and_then(|rest| after(rest, &["search for", "search", "play"]))
    })
    .or_else(|| {
        after(
            command,
            &["youtube par", "youtube pe", "youtube mein", "youtube me"],
        )
        .and_then(|rest| before(rest, SEARCH_URDU).or_else(|| before(rest, PLAY_URDU)))
    });
    if let Some(query) = video {
        return one(Step::OpenWebsite {
            url: search_address(YOUTUBE, &query_of(query)?),
        });
    }
    // "Google pe search karo …" is not the verb "google".
    let on_the_web = after(command, ON_THE_WEB_URDU);
    let rest = on_the_web.unwrap_or(command);
    let query = before(rest, SEARCH_URDU)
        .or_else(|| after(rest, SEARCH_URDU))
        .map(|rest| after(rest, THAT).unwrap_or(rest))
        .or_else(|| {
            let rest = after(command, SEARCH).filter(|_| on_the_web.is_none())?;
            Some(before(rest, ON_THE_WEB).unwrap_or(rest))
        })?;
    one(Step::SearchWeb {
        query: query_of(query)?,
    })
}

/// Unless another command follows, such as "and open the first page".
fn query_of(words: Words) -> Option<String> {
    let verbs = [
        OPEN,
        CLOSE,
        OPEN_URDU,
        CLOSE_URDU,
        SEARCH_URDU,
        &["write", "type", "likho", "send"],
    ];
    let has_another = words.windows(2).enumerate().any(|(index, pair)| {
        JOINING.contains(&pair[0].plain.as_str())
            && verbs.iter().any(|phrases| {
                after(&words[index + 1..], phrases).is_some() || before(words, phrases).is_some()
            })
    });
    let query = said(words);
    (!query.is_empty() && words.len() <= LONGEST_QUERY && !has_another).then_some(query)
}

fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().collect::<String>() + letters.as_str()
    })
}

fn title(name: &str) -> String {
    name.split(' ').map(sentence).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::describe;

    const APPS: &[&str] = &[
        "Google Chrome",
        "Notepad",
        "Calculator",
        "WhatsApp",
        "Blender 5.3",
        "Visual Studio Code",
        "File Explorer",
        "KiCad 10.0",
        "Bolo",
        "Settings",
        "Word",
        "PowerPoint",
        "Microsoft Edge",
        "Task Manager",
        "Windows PowerShell",
    ];

    fn check(cases: &[(&str, &str)]) {
        for (said, expected) in cases {
            let plan = plan(said, APPS);
            let found = plan.as_ref().map(|plan| match &plan.refusal {
                Some(refusal) => refusal.clone(),
                None => describe(plan),
            });
            assert_eq!(found.as_deref().unwrap_or("(ask the model)"), *expected, "{said}");
        }
    }

    #[test]
    fn apps_are_opened() {
        check(&[
            ("open google chrome for me", "Open Google Chrome."),
            ("So can you open Google Chrome for me?", "Open Google Chrome."),
            ("can you please open the calculator", "Open Calculator."),
            ("chrome kholo", "Open Google Chrome."),
            ("mujhe google chrome khol ke do", "Open Google Chrome."),
            ("zara calculator khol do", "Open Calculator."),
            ("open whats app", "Open WhatsApp."),
            ("Open what's app.", "Open WhatsApp."),
            ("open the whatsapp app", "Open WhatsApp."),
            ("whatsapp ko kholo", "Open WhatsApp."),
            ("open power point", "Open PowerPoint."),
            ("vs code open karo", "Open Visual Studio Code."),
            ("open blendar", "Open Blender 5.3."),
            ("open kicad", "Open KiCad 10.0."),
            ("open bolo", "Open Bolo."),
            ("bolo kholo", "Open Bolo."),
            ("bolo, chrome kholo", "Open Google Chrome."),
            ("start the task manager", "Open Task Manager."),
            ("google chrome kholo", "Open Google Chrome."),
            ("youtube chalao", "Open www.youtube.com."),
            ("go to gmail", "Open mail.google.com."),
            ("Go to wikipedia.org.", "Open wikipedia.org."),
            ("switch to blender", "Open Blender 5.3."),
            ("chrome bhi kholo", "Open Google Chrome."),
        ]);
    }

    #[test]
    fn folders_are_opened() {
        check(&[
            ("Open the downloads folder.", "Open the Downloads folder."),
            ("open my documents", "Open the Documents folder."),
            ("downloads ka folder kholo", "Open the Downloads folder."),
            ("show me the pictures folder", "Open the Pictures folder."),
            ("open the bolo folder", "(ask the model)"),
        ]);
    }

    #[test]
    fn closing_is_never_opening() {
        check(&[
            ("close chrome", "Close Google Chrome."),
            ("chrome band karo", "Close Google Chrome."),
            ("Chrome ko band kar do.", "Close Google Chrome."),
            ("please quit the blender app", "Close Blender 5.3."),
            ("stop blender", "Close Blender 5.3."),
            ("close spotify", "Close Spotify."),
            ("close this program", "Close this."),
            ("stop this program", "Close this."),
            ("is ko band karo", "Close this."),
            ("close it", "Close this."),
            (
                "shut down the computer",
                "Bolo closes single apps, but does not switch the computer off.",
            ),
            (
                "Quit everything.",
                "Bolo closes one app at a time. Say which one.",
            ),
        ]);
        assert!(is_about_closing("chrome band karo") && is_about_closing("please close all my tabs"));
        assert!(!is_about_closing("chrome kholo"));
        assert!(mentions_closing("open word and then close chrome"));
        assert!(!mentions_closing("minimize this window"));
    }

    #[test]
    fn searches_keep_the_words() {
        check(&[
            (
                "search for the weather in Lahore",
                "Search the web for \u{201c}the weather in Lahore\u{201d}.",
            ),
            (
                "google how to make biryani",
                "Search the web for \u{201c}how to make biryani\u{201d}.",
            ),
            (
                "lahore ka mausam search karo",
                "Search the web for \u{201c}lahore ka mausam\u{201d}.",
            ),
            (
                "google par biryani ki recipe dhoondo",
                "Search the web for \u{201c}biryani ki recipe\u{201d}.",
            ),
            (
                "search karo biryani ki recipe",
                "Search the web for \u{201c}biryani ki recipe\u{201d}.",
            ),
            (
                "Google pe search karo Lahore se Islamabad ka distance.",
                "Search the web for \u{201c}Lahore se Islamabad ka distance\u{201d}.",
            ),
            (
                "search salt and pepper on google",
                "Search the web for \u{201c}salt and pepper\u{201d}.",
            ),
            ("search youtube for lofi music", "Open www.youtube.com."),
            ("youtube par qawwali lagao", "Open www.youtube.com."),
        ]);
        let video = plan("search youtube for lofi music", APPS).unwrap();
        assert_eq!(
            video.steps,
            [Step::OpenWebsite {
                url: "https://www.youtube.com/results?search_query=lofi+music".into()
            }]
        );
    }

    #[test]
    fn what_is_typed_is_not_answered() {
        check(&[
            (
                "type hello how are you",
                "Write \u{201c}Hello how are you\u{201d}.",
            ),
            (
                "type open the door and close it",
                "Write \u{201c}Open the door and close it\u{201d}.",
            ),
            (
                "Type: Are you coming now?",
                "Write \u{201c}Are you coming now?\u{201d}.",
            ),
            ("please type thank you", "Write \u{201c}Thank you\u{201d}."),
            (
                "Likho ke main raste mein hoon.",
                "Write \u{201c}Main raste mein hoon.\u{201d}.",
            ),
            (
                "Ammi ko message likho ke main der se aaunga.",
                "Write \u{201c}Main der se aaunga.\u{201d}.",
            ),
            (
                "notepad kholo aur likho ke kal subah das baje meeting hai",
                "Open Notepad, then write \u{201c}Kal subah das baje meeting hai\u{201d}.",
            ),
            (
                "Notepad khol kar likho ke aaj shaam 6 baje doctor ke paas jana hai.",
                "Open Notepad, then write \u{201c}Aaj shaam 6 baje doctor ke paas jana hai.\u{201d}.",
            ),
            (
                "notepad mein likho ke doodh aur anday lane hain",
                "Open Notepad, then write \u{201c}Doodh aur anday lane hain\u{201d}.",
            ),
            (
                "Open Word and type hello world.",
                "Open Word, then write \u{201c}Hello world.\u{201d}.",
            ),
        ]);
        assert!(plan("type hello", APPS).unwrap().is_verbatim);
    }

    #[test]
    fn everything_else_is_for_the_model() {
        for said in [
            "open notepad and write a grocery list with milk eggs and bread",
            "notepad kholo aur kal ka agenda likho",
            "boss ko email likho ke kal chutti chahiye",
            "whatsapp par ali ko message likho ke main aa raha hoon",
            "what type of laptop should i buy",
            "search for flights to dubai and open the first page",
            "open powershell",
            "open the pod bay doors",
            "open chrome or edge",
            "close chrome and save my work",
            "play some music",
            "what time is it in london",
            "write an email to ali that i will be late",
            "chrome",
            "you",
            "i think we should leave now",
            "",
        ] {
            assert_eq!(plan(said, APPS), None, "{said}");
        }
    }

    #[test]
    fn several_commands_can_be_given_at_once() {
        check(&[
            (
                "calculator band karo aur notepad kholo",
                "Close Calculator, then open Notepad.",
            ),
            (
                "close chrome and then please open whatsapp",
                "Close Google Chrome, then open WhatsApp.",
            ),
            (
                "Open Chrome, WhatsApp and Blender.",
                "Open Google Chrome, then open WhatsApp, then open Blender 5.3.",
            ),
            (
                "chrome aur whatsapp kholo",
                "Open Google Chrome, then open WhatsApp.",
            ),
            (
                "word aur calculator band kar do",
                "Close Word, then close Calculator.",
            ),
            (
                "open edge and search for flights to dubai",
                "Open Microsoft Edge, then search the web for \u{201c}flights to dubai\u{201d}.",
            ),
            (
                "close chrome and shut down the computer",
                "Bolo closes single apps, but does not switch the computer off.",
            ),
        ]);
    }

    #[test]
    fn the_time_and_the_date_are_answered() {
        let now = "2026-12-28T15:07:00Z".parse::<DateTime<chrono::Utc>>().unwrap();
        let now = now.naive_utc().and_local_timezone(Local).unwrap();
        let ask = |said: &str| {
            let all = words(said);
            question(without_politeness(&all), now).and_then(|plan| plan.answer)
        };
        assert_eq!(ask("What time is it?").as_deref(), Some("It is 3:07 PM."));
        assert_eq!(ask("bolo, time kya hua hai").as_deref(), Some("It is 3:07 PM."));
        assert_eq!(
            ask("what's today's date please").as_deref(),
            Some("Today is Monday, 28 December 2026.")
        );
        assert_eq!(
            ask("aaj kaun sa din hai").as_deref(),
            Some("Today is Monday, 28 December 2026.")
        );
        assert_eq!(ask("what time is the meeting"), None);
        assert!(ask("What can you do?").unwrap().contains("opens and closes apps"));
    }

    #[test]
    fn noise_is_no_command() {
        for noise in [
            "\u{bd}",
            ".",
            "",
            "1/2",
            "a",
            "...",
            "you",
            "You.",
            "Thank you.",
            "thank you very much",
            "Thanks for watching!",
            "Hmm.",
            "Bye.",
            "okay so",
            "can you please",
        ] {
            assert!(!is_command(noise), "{noise}");
        }
        for command in ["open", "کھولو", "time", "chrome", "notepad please"] {
            assert!(is_command(command), "{command}");
        }
    }

    #[test]
    fn a_yes_or_no_can_be_said() {
        for yes in [
            "Yes.",
            "yes please",
            "haan",
            "Haan, kar do.",
            "okay",
            "do it",
            "Theek hai",
        ] {
            assert_eq!(answer(yes), Some(true), "{yes}");
        }
        for no in ["No.", "nahi", "cancel", "Don't do it.", "mat karo", "never mind"] {
            assert_eq!(answer(no), Some(false), "{no}");
        }
        for other in ["open chrome", "yes open chrome", "", "no problem at all"] {
            assert_eq!(answer(other), None, "{other}");
        }
    }
}
