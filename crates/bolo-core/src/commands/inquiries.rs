//! Questions about the computer: "give me an update", "what is open", "is Blender
//! still running", "tell me when Blender is done", "kya chal raha hai".

use super::{after, before, plain, without_politeness, words, Words, ARTICLES, KINDS, LONGEST_NAME, THIS};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inquiry {
    /// How the computer is doing, and what is going on.
    Status,
    /// Which apps are open.
    Open,
    /// What this app does. [`THIS`] is the one in front.
    App(String),
    /// Say so when this app is done, or closed. [`THIS`] is the one that works most.
    Watch(String),
}

const STATUS: &[&str] = &[
    "status",
    "the status",
    "update",
    "an update",
    "any update",
    "any updates",
    "report",
    "give me an update",
    "give me a status update",
    "give me the status",
    "give me a report",
    "i want an update",
    "send me an update",
    "whats the update",
    "what is the update",
    "whats the status",
    "what is the status",
    "whats going on",
    "what is going on",
    "whats happening",
    "what is happening",
    "whats up",
    "how is it going",
    "hows it going",
    "how is my computer",
    "how is my laptop",
    "how is my pc",
    "how is the computer",
    "how is the laptop",
    "hows my computer",
    "hows my laptop",
    "how is my computer doing",
    "how is my laptop doing",
    "is everything ok",
    "is everything okay",
    "kya ho raha hai",
    "kya chal raha hai",
    "kya haal hai",
    "kya update hai",
    "kya status hai",
    "update do",
    "update dein",
    "update de do",
    "update batao",
    "status batao",
    "status do",
    "halat batao",
    "laptop ka kya haal hai",
    "computer ka kya haal hai",
    "laptop ka status",
    "computer ka status",
    "sab theek hai",
];
const OPEN: &[&str] = &[
    "what is open",
    "whats open",
    "what is running",
    "whats running",
    "what apps are open",
    "what apps are running",
    "which apps are open",
    "which apps are running",
    "what programs are open",
    "what programs are running",
    "which programs are open",
    "which programs are running",
    "open apps",
    "list apps",
    "list open apps",
    "list the open apps",
    "show open apps",
    "kya khula hai",
    "kya khula hua hai",
    "kya kya khula hai",
    "kya kya khula hua hai",
    "kya kya chal raha hai",
    "kaun si apps khuli hain",
    "kaunsi apps khuli hain",
    "konsi apps khuli hain",
    "kaunse program chal rahe hain",
    "konse program chal rahe hain",
];

/// Before and after the name of an app.
const ABOUT_APP: &[(&str, &[&str])] = &[
    (
        "is",
        &[
            "still open",
            "still running",
            "still working",
            "still rendering",
            "still busy",
            "open",
            "running",
            "working",
            "rendering",
            "busy",
            "done",
            "finished",
            "ready",
            "closed",
        ],
    ),
    ("what is", &["doing"]),
    ("whats", &["doing"]),
    ("how is", &["doing", "going", ""]),
    ("hows", &["doing", "going", ""]),
    ("status of", &[""]),
    ("the status of", &[""]),
    ("update on", &[""]),
    ("an update on", &[""]),
    ("give me an update on", &[""]),
    ("give me an update about", &[""]),
    ("i want an update on", &[""]),
    ("check on", &[""]),
];
/// Only after it, with or without "kya" at the beginning.
const ABOUT_APP_URDU: &[&str] = &[
    "khula hai",
    "khuli hai",
    "khula hua hai",
    "chal raha hai",
    "chal rahi hai",
    "abhi chal raha hai",
    "band hai",
    "band ho gaya",
    "band ho gaya hai",
    "khatam ho gaya",
    "khatam ho gaya hai",
    "ho gaya",
    "ho gaya hai",
    "ka kya haal hai",
    "ka kya hua",
    "ka kya status hai",
    "ka status kya hai",
    "ka status",
    "ka status batao",
    "ka update",
    "ka update do",
    "ka update batao",
];

const TELL_ME_WHEN: &[&str] = &[
    "tell me when",
    "tell me once",
    "tell me as soon as",
    "let me know when",
    "let me know once",
    "notify me when",
    "message me when",
    "inform me when",
    "ping me when",
    "remind me when",
];
const DONE: &[&str] = &[
    "is done",
    "is finished",
    "is complete",
    "is completed",
    "is ready",
    "is over",
    "is closed",
    "is done rendering",
    "is finished rendering",
    "has finished",
    "has finished rendering",
    "finishes",
    "finishes rendering",
    "stops",
    "stops rendering",
    "closes",
    "ends",
];
/// "Jab Blender khatam ho jaye to batana": these are said last.
const TELL_ME_URDU: &[&str] = &[
    "batana",
    "batao",
    "bata dena",
    "bata do",
    "bata dein",
    "inform karna",
    "message karna",
    "message kar dena",
];
const DONE_URDU: &[&str] = &[
    "khatam ho jaye",
    "khatam ho jae",
    "khatam ho",
    "khatam hojaye",
    "band ho jaye",
    "band ho",
    "mukammal ho jaye",
    "complete ho jaye",
    "finish ho jaye",
    "done ho jaye",
    "ho jaye",
    "ho jae",
    "hojaye",
];

/// Not the name of an app, but what one does.
const WORK: &[&str] = &[
    "it",
    "this",
    "that",
    "render",
    "rendering",
    "export",
    "exporting",
    "work",
    "job",
    "ye",
    "yeh",
    "wo",
    "kaam",
];

/// The question in `spoken`, if it is one about the computer.
pub fn inquiry(spoken: &str) -> Option<Inquiry> {
    let all = words(spoken);
    let said = without_politeness(&all);
    let question = plain(said);
    if STATUS.contains(&question.as_str()) {
        return Some(Inquiry::Status);
    }
    if OPEN.contains(&question.as_str()) {
        return Some(Inquiry::Open);
    }
    watch(&all)
        .map(Inquiry::Watch)
        .or_else(|| about_app(said).map(Inquiry::App))
}

fn watch(all: Words) -> Option<String> {
    // "Mujhe" and "to" at the beginning mean nothing, but "tell me" does.
    let mut said = all;
    while let Some(shorter) = after(
        said,
        &["please", "ok", "okay", "hey", "bolo", "and", "mujhe", "can you"],
    ) {
        said = shorter;
    }
    if let Some(rest) = after(said, TELL_ME_WHEN) {
        let rest = before(rest, &["please", "thanks"]).unwrap_or(rest);
        return name(before(rest, DONE)?);
    }
    let rest = before(said, TELL_ME_URDU)?;
    let rest = before(rest, &["mujhe", "to mujhe", "to", "tou"]).unwrap_or(rest);
    let rest = after(rest, &["jab", "jaise hi", "jab bhi"]).unwrap_or(rest);
    name(before(rest, DONE_URDU)?)
}

fn about_app(said: Words) -> Option<String> {
    for (start, ends) in ABOUT_APP {
        let Some(rest) = after(said, &[*start]) else {
            continue;
        };
        for end in *ends {
            let app = if end.is_empty() {
                Some(rest)
            } else {
                before(rest, &[*end])
            };
            if let Some(name) = app.and_then(name) {
                return Some(name);
            }
        }
    }
    let rest = before(said, ABOUT_APP_URDU)?;
    name(after(rest, &["kya", "abhi", "abhi bhi"]).unwrap_or(rest))
}

/// What is left as the name of an app.
fn name(mut words: Words) -> Option<String> {
    while let Some(shorter) = after(words, ARTICLES)
        .or_else(|| before(words, KINDS))
        .filter(|shorter| !shorter.is_empty())
    {
        words = shorter;
    }
    // "The Blender render" is about Blender.
    if words.len() > 1 {
        words = before(words, WORK).unwrap_or(words);
    }
    let name = plain(words);
    match words.len() {
        0 => None,
        1 if WORK.contains(&name.as_str()) => Some(THIS.to_owned()),
        1..=LONGEST_NAME => Some(name),
        _ => None,
    }
}

/// Whether it asks for something to know, not for something to do.
pub fn is_question(spoken: &str) -> bool {
    const BEGINNINGS: &[&str] = &[
        "who",
        "whos",
        "what",
        "whats",
        "when",
        "where",
        "why",
        "how",
        "which",
        "whose",
        "is",
        "are",
        "was",
        "were",
        "does",
        "did",
        "do you",
        "do i",
        "should",
        "kya",
        "kaun",
        "kon",
        "kab",
        "kahan",
        "kyun",
        "kyu",
        "kaise",
        "kitna",
        "kitne",
        "kitni",
        "kaunsa",
        "konsa",
        "tell me about",
        "tell me who",
        "tell me what",
        "explain",
    ];
    let all = words(spoken);
    let said = without_politeness(&all);
    spoken.trim_end().ends_with('?') || after(said, BEGINNINGS).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_of_the_computer_is_asked_in_many_ways() {
        for said in [
            "status",
            "Give me an update.",
            "I want an update",
            "please send me an update",
            "what's going on?",
            "How is my laptop doing?",
            "kya ho raha hai",
            "mujhe update do",
            "bolo, status batao",
        ] {
            assert_eq!(inquiry(said), Some(Inquiry::Status), "{said}");
        }
        for said in [
            "what's open?",
            "which apps are open",
            "open apps",
            "kya kya khula hai",
        ] {
            assert_eq!(inquiry(said), Some(Inquiry::Open), "{said}");
        }
    }

    #[test]
    fn one_app_can_be_asked_about() {
        for (said, app) in [
            ("Is Blender still running?", "blender"),
            ("is google chrome open", "google chrome"),
            ("what is blender doing", "blender"),
            ("how is blender", "blender"),
            ("Give me an update on Blender.", "blender"),
            ("kya blender chal raha hai?", "blender"),
            ("blender khatam ho gaya?", "blender"),
            ("blender ka kya haal hai", "blender"),
            ("is the blender render done", "blender"),
            ("is it done?", THIS),
            ("is the render finished", THIS),
        ] {
            assert_eq!(inquiry(said), Some(Inquiry::App(app.into())), "{said}");
        }
    }

    #[test]
    fn bolo_can_be_asked_to_watch() {
        for (said, app) in [
            ("tell me when blender is done", "blender"),
            ("Let me know when Blender finishes rendering.", "blender"),
            ("please notify me when the render is finished", THIS),
            ("jab blender khatam ho jaye to batana", "blender"),
            ("mujhe batana jab", ""),
            ("blender khatam ho to mujhe bata dena", "blender"),
            ("render ho jaye to batao", THIS),
        ] {
            let expected = (!app.is_empty()).then(|| Inquiry::Watch(app.into()));
            assert_eq!(inquiry(said), expected, "{said}");
        }
    }

    #[test]
    fn commands_are_no_questions_about_the_computer() {
        for said in [
            "open chrome",
            "close blender",
            "what time is it",
            "what is the capital of france",
            "how is the weather in lahore today and tomorrow and next week",
            "search for blender status",
            "",
            "yes",
        ] {
            assert_eq!(inquiry(said), None, "{said}");
        }
        for said in [
            "who is the prime minister",
            "kya aaj barish hogi",
            "tum theek ho?",
        ] {
            assert!(is_question(said), "{said}");
        }
        for said in ["close chrome", "search for flights to dubai", "chrome band karo"] {
            assert!(!is_question(said), "{said}");
        }
    }
}
