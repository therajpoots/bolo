//! Weekdays and months in Roman Urdu.
//!
//! Small language models do not know them well: "saumwar ko" became tomorrow and
//! "jumme tak" nothing at all. So Bolo puts in the English names itself wherever
//! a text is translated anyway.

/// English names with their certain Urdu words. Not May, which is also a verb.
const NAMES: &[(&str, &[&str])] = &[
    ("Monday", &["somwar", "somwaar", "saumwar", "somvar", "somvaar"]),
    ("Tuesday", &["mangal", "mangalwar"]),
    ("Wednesday", &["budh", "budhwar"]),
    ("Thursday", &["jumerat", "jumeraat", "jumairat", "jumayrat"]),
    (
        "Friday",
        &[
            "juma", "jumah", "jumay", "jume", "jumma", "jummah", "jummay", "jumme", "jummi",
        ],
    ),
    ("Saturday", &["sanichar", "shaniwar", "shanivar"]),
    ("Sunday", &["itwar", "itwaar", "itvar"]),
    ("January", &["janwari", "janvari"]),
    ("February", &["farwari", "farvari"]),
    ("March", &[]),
    ("April", &["aprail"]),
    ("June", &["joon"]),
    ("July", &["julai"]),
    ("August", &["agast"]),
    ("September", &["sitambar"]),
    ("October", &["aktobar", "aktoobar"]),
    ("November", &["nawambar", "navambar"]),
    ("December", &["disambar"]),
];
/// Words that are a day only now and then: "peer ko" is on Monday, a peer review
/// is not, and "hafte" is mostly a week.
const SOMETIMES: &[(&str, &[&str])] = &[
    ("Monday", &["peer", "pir"]),
    ("Saturday", &["hafta", "hafte", "haftay"]),
];

fn names(word: &str) -> impl Iterator<Item = &'static str> + '_ {
    NAMES
        .iter()
        .chain(SOMETIMES)
        .filter(move |(english, urdu)| english.eq_ignore_ascii_case(word) || urdu.contains(&word))
        .map(|(english, _)| *english)
}

/// Whether it is the English name of a weekday or a month.
pub fn is_name(word: &str) -> bool {
    NAMES
        .iter()
        .any(|(english, _)| english.eq_ignore_ascii_case(word))
}

/// Weekdays and months in `written` that were not said: "dus tareekh" is not
/// October 10. Both are lower-case words.
pub fn not_said(said: &[String], written: &[String]) -> Vec<&'static str> {
    let mut found: Vec<&str> = written
        .iter()
        .flat_map(|word| names(word))
        .filter(|name| !said.iter().any(|other| names(other).any(|meant| meant == *name)))
        .collect();
    found.dedup();
    found
}

/// The same text with English names for the days and months.
pub fn to_english(text: &str) -> String {
    replace(text, |words, index| {
        let before = index.checked_sub(1).map(|index| words[index].as_str());
        let after = words.get(index + 1).map(String::as_str);
        english_name(before, &words[index], after)
    })
}

/// "kal" is tomorrow or yesterday, and only the verb says which: "kal aaye ga" or
/// "kal aaya tha". The same with "parson". What is unclear stays as it is.
pub fn settle_kal(text: &str) -> String {
    replace(text, |words, index| {
        let (after, before) = (&words[index + 1..], &words[..index]);
        // "kal meeting hai" is still to come, but "kal se bukhar hai" is not.
        let is_due = || {
            let is_now = |word: &String| ["hai", "hain"].contains(&word.as_str());
            let is_since = after.first().is_some_and(|word| word == "se");
            (after.iter().any(is_now) && !is_since).then_some(true)
        };
        let is_ahead = after
            .iter()
            .find_map(|word| is_ahead(word))
            .or_else(|| before.iter().rev().find_map(|word| is_ahead(word)))
            .or_else(is_due);
        match (words[index].as_str(), is_ahead) {
            ("kal", Some(true)) => Some("tomorrow"),
            ("kal", Some(false)) => Some("yesterday"),
            ("parson" | "parso", Some(false)) => Some("the day before yesterday"),
            ("parson" | "parso", _) => Some("the day after tomorrow"),
            _ => None,
        }
    })
}

/// The days seen from today that a text speaks of. "kal" can be two of them.
fn days_from_today(text: &str) -> Vec<&'static str> {
    let text = text
        .to_lowercase()
        .replace("day after tomorrow", "parson-ahead")
        .replace("day before yesterday", "parson-ago");
    let words: Vec<&str> = text
        .split(|character: char| !character.is_alphanumeric() && character != '-')
        .collect();
    let days: [(&str, &[&str]); 5] = [
        ("today", &["today", "tonight", "aaj"]),
        ("tomorrow", &["tomorrow", "kal"]),
        ("yesterday", &["yesterday", "kal"]),
        ("the day after tomorrow", &["parson-ahead", "parson", "parso"]),
        ("the day before yesterday", &["parson-ago", "parson", "parso"]),
    ];
    days.into_iter()
        .filter(|(_, names)| words.iter().any(|word| names.contains(word)))
        .map(|(day, _)| day)
        .collect()
}

/// Such days in `written` that were not said. If there are any, also those that
/// were said and are not there: one may stand for the other.
pub fn mixed_up_days(said: &str, written: &str) -> (Vec<&'static str>, Vec<&'static str>) {
    let without = |some: &[&'static str], others: &[&'static str]| -> Vec<&'static str> {
        some.iter().filter(|day| !others.contains(day)).copied().collect()
    };
    let (said, written) = (days_from_today(said), days_from_today(written));
    let not_said = without(&written, &said);
    let missing = if not_said.is_empty() {
        Vec::new()
    } else {
        without(&said, &written)
    };
    (not_said, missing)
}

/// Whether this part of a verb speaks of what is to come, or of what is over.
fn is_ahead(word: &str) -> Option<bool> {
    const TO_COME: &[&str] = &[
        "ga", "gi", "ge", "gay", "gey", "aana", "bhejna", "chahiye", "dena", "jana", "karna", "lena", "milna",
    ];
    const TO_COME_ENDINGS: &[&str] = &[
        "ega", "egi", "enge", "engay", "engi", "unga", "ungi", "oonga", "oongi", "hoga", "hogi", "hoge",
        "honge", "hongay", "hongi",
    ];
    // Not "the", which is an English word as well.
    const OVER: &[&str] = &[
        "tha", "thi", "thay", "thin", "thein", "gaya", "gayi", "gaye", "kiya", "diya", "liya", "hua", "hui",
        "kaha", "likha", "dekha", "mila", "mili",
    ];
    // "bataya" and "banayi", but not "naya", which is new.
    let is_over =
        OVER.contains(&word) || (word.len() > 4 && (word.ends_with("aya") || word.ends_with("ayi")));
    if TO_COME.contains(&word) || TO_COME_ENDINGS.iter().any(|ending| word.ends_with(ending)) {
        Some(true)
    } else {
        is_over.then_some(false)
    }
}

/// The text with some words replaced and the punctuation around them kept.
/// `replacement` gets all the words, in lower case, and the index of one of them.
fn replace(text: &str, replacement: impl Fn(&[String], usize) -> Option<&'static str>) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let bare: Vec<String> = words
        .iter()
        .map(|word| {
            word.trim_matches(|character: char| !character.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for (index, word) in words.iter().enumerate() {
        let Some(english) = replacement(&bare, index) else {
            continue;
        };
        // Punctuation around the word stays.
        let at = word.as_ptr() as usize - text.as_ptr() as usize;
        let begins = at + word.find(char::is_alphanumeric).unwrap_or(0);
        let ends = at
            + word
                .trim_end_matches(|character: char| !character.is_alphanumeric())
                .len();
        result.push_str(&text[copied..begins]);
        result.push_str(english);
        copied = ends;
    }
    result.push_str(&text[copied..]);
    result
}

fn english_name(before: Option<&str>, word: &str, after: Option<&str>) -> Option<&'static str> {
    let find = |table: &[(&'static str, &[&str])]| {
        table
            .iter()
            .find(|(_, urdu)| urdu.contains(&word))
            .map(|(english, _)| *english)
    };
    let certain = find(NAMES);
    if certain.is_some() {
        return certain;
    }
    let name = find(SOMETIMES)?;
    let is_day = match name {
        "Monday" => matches!(
            after,
            Some("ko" | "tak" | "ka" | "ke" | "ki" | "se" | "subah" | "sham" | "shaam")
        ),
        // "agle hafte ko" is next week.
        _ => {
            after == Some("ko")
                && !matches!(
                    before,
                    Some(
                        "agle"
                            | "pichle"
                            | "is"
                            | "iss"
                            | "us"
                            | "uss"
                            | "har"
                            | "pure"
                            | "poore"
                            | "ek"
                            | "aik"
                    )
                )
        }
    };
    is_day.then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn days_and_months_get_their_english_names() {
        for (spoken, expected) in [
            (
                "agli meeting saumwar ko 10 baje hogi",
                "agli meeting Monday ko 10 baje hogi",
            ),
            (
                "battery ka kaam main Jumme, ya itwar tak khatam kar dungi.",
                "battery ka kaam main Friday, ya Sunday tak khatam kar dungi.",
            ),
            ("peer ko milte hain", "Monday ko milte hain"),
            ("hafte ko chutti hai", "Saturday ko chutti hai"),
            (
                "\u{201c}budh\u{201d} 5 sitambar",
                "\u{201c}Wednesday\u{201d} 5 September",
            ),
        ] {
            assert_eq!(to_english(spoken), expected);
        }
        for text in [
            "peer review abhi baqi hai",
            "agle hafte ko dekhte hain",
            "do hafte lagein ge",
            "report kal tak bhej dena",
            "",
        ] {
            assert_eq!(to_english(text), text);
        }
    }

    #[test]
    fn the_verb_says_which_day_kal_is() {
        for (spoken, expected) in [
            (
                "mera beta kal school nahi aaye ga",
                "mera beta tomorrow school nahi aaye ga",
            ),
            ("Kal, meeting hogi.", "tomorrow, meeting hogi."),
            (
                "kal wo nahi aaya tha lekin aaj aaye ga",
                "yesterday wo nahi aaya tha lekin aaj aaye ga",
            ),
            ("main parson jaunga", "main the day after tomorrow jaunga"),
            ("payment ho gayi thi kal", "payment ho gayi thi yesterday"),
            ("report kal tak bhej dena", "report tomorrow tak bhej dena"),
            ("kal meeting hai", "tomorrow meeting hai"),
            ("us ne kal bataya hai", "us ne yesterday bataya hai"),
            ("parson interview hai", "the day after tomorrow interview hai"),
        ] {
            assert_eq!(settle_kal(spoken), expected);
        }
        for text in [
            "kal ki meeting ka agenda",
            "mujhe kal se bukhar hai",
            "aagay dekho",
            "",
        ] {
            assert_eq!(settle_kal(text), text);
        }
    }

    #[test]
    fn tomorrow_is_not_the_day_after() {
        let mixed_up = |said: &str, written: &str| mixed_up_days(said, written);
        assert_eq!(
            mixed_up("the day after tomorrow interview hai", "Interview tomorrow."),
            (vec!["tomorrow"], vec!["the day after tomorrow"])
        );
        assert_eq!(
            mixed_up("mujhe aaj chutti chahiye", "I need leave tomorrow."),
            (vec!["tomorrow"], vec!["today"])
        );
        for (said, written) in [
            (
                "the day after tomorrow interview hai",
                "The interview is the day after tomorrow.",
            ),
            ("kal ki meeting ka agenda", "Agenda for tomorrow's meeting"),
            ("tomorrow ke liye list banao", "Shopping list"),
            ("aaj nahi aa sakta", "I cannot come today."),
        ] {
            assert_eq!(mixed_up(said, written), (vec![], vec![]), "{written}");
        }
    }

    #[test]
    fn days_nobody_said_are_found() {
        let said = words("demo jumme ko hai aur report peer tak");
        assert!(not_said(&said, &words("The demo is on friday , the report due on monday")).is_empty());
        assert_eq!(
            not_said(&said, &words("the demo is on tuesday tuesday in october")),
            ["Tuesday", "October"]
        );
    }
}
