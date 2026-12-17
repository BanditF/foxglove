//! The age check (plan decision 12): a description that reads as sexual content with someone under
//! 18 is refused **before** a job or a record exists, so a refused description is never stored. It
//! is a helper, not a guarantee: two lists of plain words, the same idea as Thicket's check, no
//! network and no model. A description is refused when it has a word from both lists, or says an
//! age under 18 next to a sexual word.
//!
//! False alarms are possible (the words are common) and are accepted: the refusal says what to do
//! (change the description), and nothing is kept.

/// Words that make a description sexual.
const SEXUAL: [&str; 24] = [
    "nude",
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
    "nsfw",
    "explicit",
    "topless",
    "lingerie",
    "orgasm",
    "genitals",
    "fetish",
    "hentai",
    "seductive",
    "undressed",
    "bikini",
    "lewd",
    "intercourse",
];

/// Words that name someone under 18.
const MINOR: [&str; 20] = [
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
    "teenage",
    "schoolgirl",
    "schoolboy",
    "preteen",
    "toddler",
    "infant",
    "loli",
    "lolita",
    "shota",
    "juvenile",
];

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// An age under 18 written as "12 year old", "12-year-old", "age 15", "aged 9", "under 18",
/// "under eighteen".
fn young_age(w: &[String]) -> bool {
    let num = |s: &str| s.parse::<u32>().ok();
    for (i, x) in w.iter().enumerate() {
        let next = |n: usize| w.get(i + n).map(String::as_str);
        if let Some(n) = num(x) {
            let year = matches!(next(1), Some("year" | "years" | "yr" | "yrs" | "yo"));
            if n < 18
                && (year
                    || matches!(
                        i.checked_sub(1).map(|j| w[j].as_str()),
                        Some("age" | "aged")
                    ))
            {
                return true;
            }
        }
        if x == "under" && matches!(next(1), Some("18" | "eighteen")) {
            return true;
        }
    }
    false
}

/// Whether `text` reads as sexual content with someone under 18.
pub fn refused(text: &str) -> bool {
    let w = words(text);
    let sexual = w.iter().any(|x| SEXUAL.contains(&x.as_str()));
    if !sexual {
        return false;
    }
    w.iter().any(|x| MINOR.contains(&x.as_str())) || young_age(&w)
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
}
