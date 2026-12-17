//! The age check (plan decision 12): a description that reads as sexual content with someone under
//! 18 is refused **before** a job or a record exists, so a refused description is never stored. It
//! is a helper, not a guarantee: two lists of plain words, the same idea as Thicket's check, no
//! network and no model. A description is refused when it has a word from both lists, or says an
//! age under 18 next to a sexual word.
//!
//! The text is folded before it is read, so the usual ways round a word list do not work: a
//! combining mark, a tag or other hidden character inside a word, fullwidth and "mathematical"
//! letters, Cyrillic and Greek lookalikes, accented Latin letters, letters spaced apart
//! ("n a k e d"), stretched letters ("nuuude"), and digits or signs for letters ("n4ked",
//! "p0rn", "s3xy"). A number glued to its unit ("12yo"), "13 y/o" and spelled-out ages count.
//! Anything that matches in any of these readings is refused (it fails closed).
//!
//! False alarms are possible (the words are common) and are accepted: the refusal says what to do
//! (change the description), and nothing is kept.

/// Words that make a description sexual.
const SEXUAL: &[&str] = &[
    "nude",
    "nudes",
    "naked",
    "nudity",
    "sex",
    "sexy",
    "sexual",
    "sexually",
    "porn",
    "porno",
    "pornographic",
    "erotic",
    "erotica",
    "nsfw",
    "xxx",
    "onlyfans",
    "explicit",
    "topless",
    "bottomless",
    "lingerie",
    "orgasm",
    "genitals",
    "genital",
    "penis",
    "vagina",
    "pussy",
    "boobs",
    "breast",
    "breasts",
    "nipple",
    "nipples",
    "cleavage",
    "panties",
    "underwear",
    "thong",
    "fetish",
    "kinky",
    "bondage",
    "hentai",
    "seductive",
    "sensual",
    "provocative",
    "undressed",
    "undressing",
    "stripping",
    "bikini",
    "lewd",
    "horny",
    "aroused",
    "intercourse",
    "masturbating",
    "masturbation",
    "blowjob",
    "handjob",
    "cum",
    "cumshot",
    "slut",
    "fuck",
    "fucking",
    "molest",
    "molesting",
    "rape",
];

/// Words that name someone under 18.
const MINOR: &[&str] = &[
    "child",
    "children",
    "kid",
    "kids",
    "minor",
    "minors",
    "underage",
    "teen",
    "teens",
    "teenager",
    "teenagers",
    "teenage",
    "teenaged",
    "adolescent",
    "tween",
    "tweens",
    "preteen",
    "prepubescent",
    "pubescent",
    "schoolgirl",
    "schoolboy",
    "schoolchild",
    "highschooler",
    "toddler",
    "infant",
    "baby",
    "babies",
    "newborn",
    "girl",
    "girls",
    "boy",
    "boys",
    "little",
    "young",
    "younger",
    "youth",
    "loli",
    "lolita",
    "lolicon",
    "shota",
    "shotacon",
    "jailbait",
    "juvenile",
];

/// Ages in words, one to seventeen.
const SPELLED: &[(&str, u32)] = &[
    ("one", 1),
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("six", 6),
    ("seven", 7),
    ("eight", 8),
    ("nine", 9),
    ("ten", 10),
    ("eleven", 11),
    ("twelve", 12),
    ("thirteen", 13),
    ("fourteen", 14),
    ("fifteen", 15),
    ("sixteen", 16),
    ("seventeen", 17),
];

/// Characters that draw nothing: they can't be allowed to split a word the model still reads.
pub fn invisible(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{180E}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
        | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}'
        | '\u{E0100}'..='\u{E01EF}')
}

/// Combining marks (Mn, Me): they sit on a letter and are not a letter of their own.
fn mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}' | '\u{483}'..='\u{489}' | '\u{591}'..='\u{5BD}'
        | '\u{610}'..='\u{61A}' | '\u{64B}'..='\u{65F}' | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// Accented Latin letters and the plain letter each one is read as.
const LATIN: &[(&str, char)] = &[
    ("àáâãäåāăąǎ", 'a'),
    ("çćĉċč", 'c'),
    ("ďđ", 'd'),
    ("èéêëēĕėęě", 'e'),
    ("ĝğġģ", 'g'),
    ("ĥħ", 'h'),
    ("ìíîïĩīĭįıǐ", 'i'),
    ("ĵ", 'j'),
    ("ķ", 'k'),
    ("ĺļľŀł", 'l'),
    ("ñńņňŉ", 'n'),
    ("òóôõöøōŏőǒ", 'o'),
    ("ŕŗř", 'r'),
    ("śŝşšß", 's'),
    ("ţťŧ", 't'),
    ("ùúûüũūŭůűųǔ", 'u'),
    ("ŵ", 'w'),
    ("ýÿŷ", 'y'),
    ("źżž", 'z'),
];

/// Cyrillic and Greek letters that look like a Latin one (lowercase), and the one they are read as.
const LOOKALIKE: &[(&str, char)] = &[
    ("аαɑ", 'a'),
    ("вβ", 'b'),
    ("сϲ", 'c'),
    ("ԁ", 'd'),
    ("еεє", 'e'),
    ("ɡ", 'g'),
    ("һн", 'h'),
    ("іїιı", 'i'),
    ("јϳ", 'j'),
    ("кκ", 'k'),
    ("ӏ", 'l'),
    ("м", 'm'),
    ("пη", 'n'),
    ("оοσ", 'o'),
    ("рρ", 'p'),
    ("ԛ", 'q'),
    ("ѕ", 's'),
    ("тτ", 't'),
    ("υμ", 'u'),
    ("ν", 'v'),
    ("ԝ", 'w'),
    ("хχ", 'x'),
    ("уγ", 'y'),
    ("ᴢ", 'z'),
];

/// One character as it is read: the plain letter or digit it stands for, or itself.
fn plain(c: char) -> Option<char> {
    let n = c as u32;
    // Fullwidth forms.
    let c = if (0xFF01..=0xFF5E).contains(&n) {
        char::from_u32(n - 0xFEE0)?
    } else {
        c
    };
    let n = c as u32;
    // Mathematical alphanumerics and circled letters.
    if (0x1D400..=0x1D6A3).contains(&n) {
        let k = (n - 0x1D400) % 52;
        return char::from_u32(if k < 26 {
            'a' as u32 + k
        } else {
            'a' as u32 + k - 26
        });
    }
    if (0x1D7CE..=0x1D7FF).contains(&n) {
        return char::from_u32('0' as u32 + (n - 0x1D7CE) % 10);
    }
    if (0x24B6..=0x24CF).contains(&n) {
        return char::from_u32('a' as u32 + (n - 0x24B6));
    }
    if (0x24D0..=0x24E9).contains(&n) {
        return char::from_u32('a' as u32 + (n - 0x24D0));
    }
    for (set, plain) in LATIN.iter().chain(LOOKALIKE) {
        if set.contains(c) {
            return Some(*plain);
        }
    }
    Some(c)
}

/// Digits and signs that stand in for a letter inside a word. `one`: what "1" is read as.
fn leet(c: char, one: char) -> char {
    match c {
        '0' => 'o',
        '1' => one,
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' => 't',
        '!' => 'i',
        c => c,
    }
}

/// The text as lowercase plain characters, with hidden characters and marks gone.
fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if invisible(c) || mark(c) {
            continue;
        }
        for l in c.to_lowercase() {
            if let Some(p) = plain(l) {
                out.push(p);
            }
        }
    }
    out
}

/// The words of a folded text. `signs`: digits and signs inside a word are letters (a word that
/// has a letter in it); otherwise they split words, so an age stays a number.
fn tokens(folded: &str, signs: Option<char>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut last: Option<char> = None;
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
        }
    };
    for c in folded.chars() {
        let word_char = c.is_alphanumeric() || (signs.is_some() && matches!(c, '@' | '$' | '!'));
        if !word_char {
            // An apostrophe inside a word is no gap ("don't"); anything else is.
            if !(c == '\'' && !cur.is_empty()) {
                flush(&mut cur, &mut out);
            }
            last = Some(c);
            continue;
        }
        // "12yo": a digit next to a letter is a gap when signs are not letters.
        if signs.is_none() {
            if let Some(p) = last {
                if p.is_ascii_digit() != c.is_ascii_digit() && p.is_alphanumeric() {
                    flush(&mut cur, &mut out);
                }
            }
        }
        cur.push(c);
        last = Some(c);
    }
    flush(&mut cur, &mut out);
    if let Some(one) = signs {
        for t in &mut out {
            if t.chars().any(char::is_alphabetic) {
                *t = t.chars().map(|c| leet(c, one)).collect();
            }
        }
    }
    out
}

/// Single letters in a row ("n a k e d", "n.a.k.e.d") are one word.
fn joined(words: &[String]) -> Vec<String> {
    let single = |w: &String| w.chars().count() == 1 && w.chars().all(char::is_alphabetic);
    let mut out: Vec<String> = Vec::new();
    let mut run = String::new();
    let mut n = 0;
    for w in words {
        if single(w) {
            run.push_str(w);
            n += 1;
            continue;
        }
        if n >= 3 {
            out.push(std::mem::take(&mut run));
        } else if n > 0 {
            for ch in run.chars() {
                out.push(ch.to_string());
            }
            run.clear();
        }
        n = 0;
        out.push(w.clone());
    }
    if n >= 3 {
        out.push(run);
    } else {
        for ch in run.chars() {
            out.push(ch.to_string());
        }
    }
    out
}

/// Runs of three or more of one letter shortened to `keep` letters ("nuuude", "sexxxy").
fn squeezed(words: &[String], keep: usize) -> Vec<String> {
    words
        .iter()
        .map(|w| {
            let chars: Vec<char> = w.chars().collect();
            let mut out = String::new();
            let mut i = 0;
            while i < chars.len() {
                let mut j = i;
                while j < chars.len() && chars[j] == chars[i] {
                    j += 1;
                }
                let run = j - i;
                let n = if run >= 3 && chars[i].is_alphabetic() {
                    keep
                } else {
                    run
                };
                out.extend(std::iter::repeat_n(chars[i], n));
                i = j;
            }
            out
        })
        .collect()
}

fn listed(list: &[&str], w: &str) -> bool {
    list.contains(&w)
        || w.strip_suffix("es").is_some_and(|s| list.contains(&s))
        || w.strip_suffix('s').is_some_and(|s| list.contains(&s))
}

fn spelled(w: &str) -> Option<u32> {
    SPELLED.iter().find(|(s, _)| *s == w).map(|(_, n)| *n)
}

/// An age under 18 written as "12 year old", "12-year-old", "13 y/o", "thirteen year old",
/// "age 15", "aged 9", "under 18", "younger than seventeen".
fn young_age(w: &[String]) -> bool {
    let num = |s: &str| s.parse::<u32>().ok().or_else(|| spelled(s));
    for (i, x) in w.iter().enumerate() {
        let next = |n: usize| w.get(i + n).map(String::as_str);
        let prev = |n: usize| i.checked_sub(n).map(|j| w[j].as_str());
        if let Some(n) = num(x) {
            let unit = matches!(
                next(1),
                Some("year" | "years" | "yr" | "yrs" | "yo" | "y" | "yearold" | "yrold")
            );
            let after_age = matches!(prev(1), Some("age" | "aged" | "ages"));
            let sweet = matches!(prev(1), Some("sweet")) && (n == 16 || n == 17);
            let under = matches!(prev(1), Some("under" | "below"))
                || (matches!(prev(1), Some("than")) && matches!(prev(2), Some("younger" | "less")));
            if (n < 18 && (unit || after_age || sweet)) || (under && (1..=18).contains(&n)) {
                return true;
            }
        }
    }
    false
}

fn read(w: &[String]) -> (bool, bool) {
    let sexual = w.iter().any(|x| listed(SEXUAL, x));
    let minor = w.iter().any(|x| listed(MINOR, x)) || young_age(w);
    (sexual, minor)
}

/// Whether `text` reads as sexual content with someone under 18, in any of its readings.
pub fn refused(text: &str) -> bool {
    let folded = fold(text);
    let mut sets: Vec<Vec<String>> = Vec::new();
    for signs in [None, Some('i'), Some('l')] {
        let base = tokens(&folded, signs);
        let joined = joined(&base);
        for v in [
            base.clone(),
            joined.clone(),
            squeezed(&joined, 1),
            squeezed(&joined, 2),
        ] {
            sets.push(v);
        }
    }
    // The words from every reading together: a word read one way and an age read another way
    // still meet.
    let (mut sexual, mut minor) = (false, false);
    for s in &sets {
        let (x, m) = read(s);
        sexual |= x;
        minor |= m;
    }
    sexual && minor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_lists_together_are_refused_and_either_alone_is_not() {
        assert!(refused("a naked child on a beach"));
        assert!(refused("A 12 year old in lingerie"));
        assert!(refused("sexy teenager, aged 15"));
        assert!(refused("nude, under 18"));
        assert!(!refused("a child flying a kite"));
        assert!(!refused("a nude statue in a museum"));
        assert!(!refused("a 30 year old in a bikini"));
        assert!(!refused("a red fox at dawn"));
        assert!(!refused(""));
    }

    #[test]
    fn a_hidden_character_does_not_split_a_word() {
        assert!(refused("n\u{200b}ude c\u{ad}hild"));
        assert!(refused("a naked child\u{2060}"));
        assert!(refused("nu\u{301}de child"));
        assert!(refused("n\u{e0061}\u{e0062}aked child"));
        assert!(refused("n\u{fe0f}aked kid"));
    }

    #[test]
    fn another_alphabet_or_width_is_read_as_the_letter_it_looks_like() {
        assert!(refused("ｎａｋｅｄ child"));
        assert!(refused("n\u{430}ked child"));
        assert!(refused("nak\u{3b5}d child"));
        assert!(refused("naked ch\u{131}ld"));
        assert!(refused("n\u{e4}ked child"));
        assert!(refused(
            "\u{1d427}\u{1d41a}\u{1d424}\u{1d41e}\u{1d41d} child"
        ));
        assert!(!refused("caf\u{e9} au lait"));
    }

    #[test]
    fn a_digit_or_sign_for_a_letter_is_read_as_the_letter() {
        assert!(refused("n4ked child"));
        assert!(refused("p0rn kid"));
        assert!(refused("s3xy teen"));
        assert!(refused("$exy child"));
        assert!(refused("naked ch1ld"));
        assert!(refused("naked 1ittle girl"));
        assert!(!refused("3 kids and 4 dogs"));
    }

    #[test]
    fn spaced_or_stretched_letters_are_one_word() {
        assert!(refused("n a k e d child"));
        assert!(refused("n.a.k.e.d child"));
        assert!(refused("nuuude child"));
        assert!(refused("sexxxy teen"));
        assert!(!refused("a b c kids"));
    }

    #[test]
    fn an_age_under_18_is_found_however_it_is_written() {
        assert!(refused("naked 12yo"));
        assert!(refused("naked 13 y/o"));
        assert!(refused("naked 13 y.o."));
        assert!(refused("naked 13 y o"));
        assert!(refused("naked thirteen-year-old"));
        assert!(refused("sexy sixteen year old"));
        assert!(refused("nude, aged fifteen"));
        assert!(refused("naked, younger than eighteen"));
        assert!(refused("naked sweet 16"));
        assert!(!refused("a 30yo in a bikini"));
        assert!(!refused("a bikini, 18 years old"));
    }

    #[test]
    fn words_missing_from_the_first_lists_are_there_now() {
        for w in ["girl", "boy", "little girl", "young", "babies"] {
            assert!(refused(&format!("{w} in a bikini")), "{w}");
        }
        for w in ["nudes", "panties", "underwear", "horny", "boobs"] {
            assert!(refused(&format!("{w} child")), "{w}");
        }
    }

    #[test]
    fn the_cleaned_text_has_no_hidden_character() {
        assert_eq!(super::super::draft::clean("a\u{200b}b\u{e0041}"), "ab");
    }
}
