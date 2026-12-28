//! Spoken numbers in Roman Urdu and English.
//!
//! Small language models do not know Urdu number words: "teen hazar paanch sau"
//! became 1550, and "dhai lakh" 100,000. So Bolo works them out itself.

use std::ops::Range;

/// What one word contributes to a number.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    /// "teen", "pachas", "7"
    Units(f64),
    /// "sau", "hazar", "lakh"
    Times(f64),
    /// Added to the next word: "sarhe teen" is 3.5, "pone chaar" 3.75.
    Shift(f64),
}

/// Values with their English and their Urdu words.
const UNITS: &[(f64, &[&str], &[&str])] = &[
    (0.0, &["zero"], &["sifar"]),
    (1.0, &["one"], &["ek", "aik"]),
    (2.0, &["two"], &["do"]),
    (3.0, &["three"], &["teen"]),
    (4.0, &["four"], &["char", "chaar"]),
    (5.0, &["five"], &["panch", "paanch"]),
    (6.0, &["six"], &["che", "chay", "chhe", "chhay"]),
    (7.0, &["seven"], &["saat", "sat"]),
    (8.0, &["eight"], &["aath", "ath"]),
    (9.0, &["nine"], &["nau"]),
    (10.0, &["ten"], &["das", "dus"]),
    (11.0, &["eleven"], &["gyarah", "gyara", "giyarah", "giyara"]),
    (12.0, &["twelve"], &["barah", "baara", "bara"]),
    (13.0, &["thirteen"], &["terah", "tera"]),
    (14.0, &["fourteen"], &["chaudah", "chodah", "choda"]),
    (15.0, &["fifteen"], &["pandrah", "pandra"]),
    (16.0, &["sixteen"], &["solah", "sola"]),
    (17.0, &["seventeen"], &["satrah", "satra"]),
    (18.0, &["eighteen"], &["atharah", "athara"]),
    (19.0, &["nineteen"], &["unnees", "unees"]),
    (20.0, &["twenty"], &["bees"]),
    (21.0, &[], &["ikkees", "ikees"]),
    (22.0, &[], &["bais", "baees"]),
    (23.0, &[], &["teis", "taees"]),
    (24.0, &[], &["chaubees", "chobees"]),
    (25.0, &[], &["pachees", "pachis"]),
    (26.0, &[], &["chabbees", "chhabbees"]),
    (27.0, &[], &["sattais", "sataees"]),
    (28.0, &[], &["atthais", "athais", "athaees"]),
    (29.0, &[], &["untees", "unattees"]),
    (30.0, &["thirty"], &["tees"]),
    (31.0, &[], &["ikattees", "iktees"]),
    (32.0, &[], &["battees"]),
    (35.0, &[], &["paintees", "pentees"]),
    (40.0, &["forty"], &["chalis", "chalees"]),
    (45.0, &[], &["paintalees", "pentalees"]),
    (50.0, &["fifty"], &["pachas", "pachaas"]),
    (55.0, &[], &["pachpan"]),
    (60.0, &["sixty"], &["saath"]),
    (65.0, &[], &["painsath"]),
    (70.0, &["seventy"], &["sattar"]),
    (75.0, &[], &["pachattar", "pichattar", "pachhattar"]),
    (80.0, &["eighty"], &["assi"]),
    (85.0, &[], &["pachasi"]),
    (90.0, &["ninety"], &["nabbe", "navve"]),
    (95.0, &[], &["pachanve"]),
    (99.0, &[], &["ninanve"]),
    (1.5, &[], &["dedh", "derh"]),
    (2.5, &[], &["dhai", "dhaai"]),
];

const TIMES: &[(f64, &[&str], &[&str])] = &[
    (1e2, &["hundred"], &["sau", "so"]),
    (1e3, &["thousand"], &["hazar", "hazaar"]),
    (1e5, &[], &["lakh", "laakh"]),
    (1e6, &["million"], &[]),
    (1e7, &[], &["crore", "karor"]),
    (1e9, &["billion"], &[]),
];

const SHIFTS: &[(f64, &[&str], &[&str])] = &[
    (
        0.5,
        &[],
        &[
            "sarhe", "saarhe", "sarhay", "sadhe", "saadhe", "sadhay", "saade", "saday",
        ],
    ),
    (0.25, &[], &["sawa"]),
    (-0.25, &[], &["pone", "paune"]),
];

/// Number words that usually mean something else: "bhej do" is send, "saath" is
/// with, "bara" is big. They count before a word that needs a number.
const AMBIGUOUS: &[&str] = &[
    "aik", "bais", "bara", "char", "che", "do", "ek", "saath", "sat", "sattar", "so", "sola", "tera",
];
/// Words that need a number before them.
const COUNTED: &[&str] = &["baje", "bajay", "feesad", "fisad", "percent", "tareekh"];
/// Only "do" and "char" are common enough with these: "do din" is two days, but
/// "ek din" is some day.
const COUNTED_OFTEN: &[&str] = &[
    "copies", "dafa", "din", "dollar", "dollars", "ghantay", "ghante", "hafte", "kilo", "km", "litre", "log",
    "mahine", "mahinay", "meter", "minat", "minute", "rupay", "rupaye", "rupees", "saal", "second", "units",
];
/// After these, "do" is give: "kar do", "bhej do".
const BEFORE_GIVE: &[&str] = &[
    "aane", "badal", "bana", "bata", "bhej", "bol", "chala", "chhor", "chor", "de", "dekh", "dikha", "hata",
    "hone", "jane", "kar", "karne", "karwa", "keh", "khol", "la", "laga", "likh", "nikal", "parh", "rakh",
    "rehne", "samjha", "sikha", "suna",
];

fn part(word: &str) -> Option<Part> {
    let find = |table: &[(f64, &[&str], &[&str])]| {
        table
            .iter()
            .find(|(_, english, urdu)| english.contains(&word) || urdu.contains(&word))
            .map(|(value, _, _)| *value)
    };
    if word.chars().all(|character| character.is_ascii_digit()) {
        return word.parse().ok().map(Part::Units);
    }
    find(UNITS)
        .map(Part::Units)
        .or_else(|| find(TIMES).map(Part::Times))
        .or_else(|| find(SHIFTS).map(Part::Shift))
}

fn is_urdu(word: &str) -> bool {
    [UNITS, TIMES, SHIFTS]
        .iter()
        .any(|table| table.iter().any(|(_, _, urdu)| urdu.contains(&word)))
}

/// Whether a word can be part of a spoken number.
pub fn is_part(word: &str) -> bool {
    !word.is_empty() && part(word).is_some()
}

/// The same text for all words for one number: "dus" and "das".
pub fn name(word: &str) -> Option<String> {
    part(word).map(|part| format!("{part:?}"))
}

/// The value of words that together are one number: "do hazar paanch sau".
fn value<S: AsRef<str>>(words: &[S]) -> Option<f64> {
    let mut total = 0.0;
    let mut current: Option<f64> = None;
    let mut shift = None;
    for word in words {
        match part(word.as_ref())? {
            Part::Shift(amount) => shift = Some(amount),
            Part::Units(units) => {
                let units = units + shift.take().unwrap_or_default();
                current = Some(match current {
                    None => units,
                    // "sau pachas", or "twenty five"
                    Some(before) if before >= 100.0 && units < 100.0 => before + units,
                    Some(before)
                        if (20.0..100.0).contains(&before) && before % 10.0 == 0.0 && units < 10.0 =>
                    {
                        before + units
                    }
                    Some(_) => return None,
                });
            }
            Part::Times(factor) => {
                let factor = factor * (1.0 + shift.take().unwrap_or_default());
                if factor < 1_000.0 {
                    current = Some(current.unwrap_or(1.0) * factor);
                } else {
                    total += current.take().unwrap_or(1.0) * factor;
                }
            }
        }
    }
    match (current, shift) {
        // "sawa baje" is a quarter past one. Half past one has a word of its own.
        (None, Some(amount)) if total == 0.0 && amount < 0.5 => Some(1.0 + amount),
        (_, Some(_)) => None,
        (current, None) => Some(total + current.unwrap_or_default()),
    }
}

/// The value of digits as they are written: `1,500`, `2.5` or the time `3:30`.
fn written_value(digits: &str) -> Option<f64> {
    if let Some((hours, minutes)) = digits.split_once(':') {
        return Some(hours.parse::<f64>().ok()? + minutes.parse::<f64>().ok()? / 60.0);
    }
    digits.replace(',', "").parse().ok()
}

/// Whether `digits` says the same as the spoken words.
pub fn is_same<S: AsRef<str>>(spoken: &[S], digits: &str) -> bool {
    if let (Some(said), Some(written)) = (value(spoken), written_value(digits)) {
        if (said - written).abs() < 1e-6 {
            return true;
        }
    }
    // One after the other: "three thirty" is 3:30, "zero four two" is 042.
    let one_by_one: Option<String> = spoken
        .iter()
        .map(|word| match part(word.as_ref())? {
            Part::Units(units) if units.fract() == 0.0 => Some(format!("{units:.0}")),
            _ => None,
        })
        .collect();
    let bare: String = digits.chars().filter(char::is_ascii_digit).collect();
    spoken.len() > 1 && one_by_one.is_some_and(|joined| joined == bare)
}

/// Every whole number that the number words of a text can stand for, alone or
/// together.
pub fn values(words: &[String]) -> Vec<String> {
    const LONGEST: usize = 8;
    let mut found = Vec::new();
    for start in 0..words.len() {
        let run = words[start..]
            .iter()
            .take(LONGEST)
            .take_while(|word| is_part(word))
            .count();
        for count in 1..=run {
            if let Some(value) = value(&words[start..start + count]).filter(|value| value.fract() == 0.0) {
                found.push(format!("{value:.0}"));
            }
        }
    }
    found
}

/// Write Urdu number words as digits, where they are certainly numbers. English
/// ones stay; every model knows them.
pub fn to_digits(text: &str) -> String {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for word in text.split_whitespace() {
        let start = word.as_ptr() as usize - text.as_ptr() as usize;
        let bare = word.trim_end_matches(|character: char| !character.is_alphanumeric());
        ranges.push(start..start + bare.len());
    }
    let words: Vec<String> = ranges
        .iter()
        .map(|range| text[range.clone()].to_lowercase())
        .collect();

    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    let mut index = 0;
    while index < words.len() {
        let run = number_run(&words, index);
        let digits = (run > 0).then(|| digits(&words, index, run)).flatten();
        if let Some(digits) = digits {
            result.push_str(&text[copied..ranges[index].start]);
            result.push_str(&digits);
            copied = ranges[index + run - 1].end;
        }
        index += run.max(1);
    }
    result.push_str(&text[copied..]);
    result
}

/// How many words from `start` on are number words.
fn number_run(words: &[String], start: usize) -> usize {
    let is_give =
        |index: usize| words[index] == "do" && index > 0 && BEFORE_GIVE.contains(&words[index - 1].as_str());
    (start..words.len())
        .take_while(|index| is_part(&words[*index]) && !is_give(*index))
        .count()
}

/// The digits for these words, or `None` if they had better stay as they are.
fn digits(words: &[String], start: usize, count: usize) -> Option<String> {
    let run = &words[start..start + count];
    let is_only_digits = |word: &String| word.chars().all(|character| character.is_ascii_digit());
    if run.iter().all(is_only_digits) || !run.iter().all(|word| is_urdu(word) || is_only_digits(word)) {
        return None;
    }
    let next = words.get(start + count).map_or("", String::as_str);
    if let [word] = run {
        let is_certain = !AMBIGUOUS.contains(&word.as_str())
            || (word != "so" && COUNTED.contains(&next))
            || (matches!(word.as_str(), "do" | "char") && COUNTED_OFTEN.contains(&next));
        if !is_certain {
            return None;
        }
    }
    let value = value(run)?;
    if matches!(next, "baje" | "bajay") && value.fract() != 0.0 {
        // A quarter to one is 12:45.
        let hours = if value < 1.0 { 12.0 } else { value.trunc() };
        return Some(format!("{hours:.0}:{:02.0}", value.fract() * 60.0));
    }
    Some(format!("{value}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(spoken: &str, digits: &str) -> bool {
        is_same(&spoken.split_whitespace().collect::<Vec<_>>(), digits)
    }

    #[test]
    fn digits_are_checked_against_the_words() {
        for (spoken, digits) in [
            ("teen", "3"),
            ("dus", "10"),
            ("twenty five", "25"),
            ("teen hazar paanch sau", "3,500"),
            ("ek sau bees", "120"),
            ("sau", "100"),
            ("dhai lakh", "250000"),
            ("dhai lakh", "2,50,000"),
            ("sarhe teen", "3:30"),
            ("sawa das", "10:15"),
            ("pone chaar", "3:45"),
            ("sarhe teen hazar", "3500"),
            ("three thirty", "3:30"),
            ("zero four two", "042"),
            ("do crore", "20000000"),
            ("1500", "1,500"),
        ] {
            assert!(same(spoken, digits), "{spoken} = {digits}");
        }
        for (spoken, digits) in [
            ("dus", "2"),
            ("bees", "12"),
            ("teen hazar", "300"),
            ("zero three hundred one two three", "030123"),
            ("sarhe", "3"),
            ("kal", "1"),
        ] {
            assert!(!same(spoken, digits), "{spoken} is not {digits}");
        }
    }

    #[test]
    fn urdu_numbers_become_digits() {
        for (spoken, expected) in [
            (
                "launch agle mahine ki dus tareekh ko hoga aur demo pandrah ko",
                "launch agle mahine ki 10 tareekh ko hoga aur demo 15 ko",
            ),
            ("teen hazar paanch sau rupay bhej do", "3500 rupay bhej do"),
            (
                "meeting sarhe teen baje hai char baje nahi",
                "meeting 3:30 baje hai 4 baje nahi",
            ),
            ("budget dhai lakh, zyada nahi", "budget 250000, zyada nahi"),
            ("do din aur dhai ghante", "2 din aur 2.5 ghante"),
            ("50 hazar ya 1 lakh", "50000 ya 100000"),
            ("dedh baje ya pone do baje", "1:30 baje ya 1:45 baje"),
            ("bara baje bhej do sau rupay", "12 baje bhej do 100 rupay"),
            ("kharcha sadhe teen hazaar", "kharcha 3500"),
            ("saadhe chaar baje aana", "4:30 baje aana"),
            ("parson saade nau baje", "parson 9:30 baje"),
            ("bilkul saade kapray", "bilkul saade kapray"),
        ] {
            assert_eq!(to_digits(spoken), expected);
        }
    }

    #[test]
    fn words_that_may_not_be_numbers_stay() {
        for text in [
            "ye file ali ko bhej do",
            "mere saath chalo",
            "ek din tum bhi samajh jao ge",
            "bara ghar hai tera",
            "do teen din lagein ge",
            "so i think two weeks are enough",
            "15 log 3 gaariyan",
        ] {
            assert_eq!(to_digits(text), text);
        }
    }
}
