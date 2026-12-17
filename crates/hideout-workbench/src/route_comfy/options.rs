//! What a video model's Generate form offers (G5b, plan `review\workbench\ux-plan-g5b-generate.md`
//! §2.3): the shapes, lengths, qualities and styles the model's template data lists, and the one
//! faster setting. **Nothing here is shipped yet**: the option part of `templates\<id>\template.toml`
//! comes with the template data (PR 3), so only fixtures feed this reader today, and a model with
//! no data offers nothing (the page then says it can't make anything here).
//!
//! Read strictly, as the pin is: an unknown key, a repeated id, a size or step count out of bounds,
//! a title with a control character or a banned word, a "cheaper" that names an option the data
//! doesn't have, or a length title whose seconds don't match `frames / fps` refuses the whole text.
//! A refused text offers nothing; it is never half-read.
//!
//! A job's slot values come only from here and the description: [`Options::values`] hands the
//! template one value per slot name, and the description goes in as one text value (a [`Value`],
//! never spliced into anything).

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{json, Value};

/// The most of each kind of option.
pub const MAX_OPTIONS: usize = 12;
/// The longest title, in characters.
pub const TITLE_MAX: usize = 60;
/// The longest style text, in characters (it is joined to the description before it is one value).
pub const STYLE_TEXT_MAX: usize = 300;

/// One shape: the picture's or frame's size.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    pub id: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

/// One length of a video.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Length {
    pub id: String,
    pub title: String,
    pub frames: u32,
    pub fps: u32,
}

/// One quality: how many steps the maker takes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quality {
    pub id: String,
    pub title: String,
    pub steps: u32,
}

/// One style: words added after the description.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub id: String,
    pub title: String,
    pub text: String,
}

/// The faster setting a long job may be offered ("Make the faster one").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cheaper {
    pub quality: Option<String>,
    pub length: Option<String>,
    /// What changes, in words: "shorter and less detailed".
    pub words: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    shape: Vec<Shape>,
    #[serde(default)]
    length: Vec<Length>,
    #[serde(default)]
    quality: Vec<Quality>,
    #[serde(default)]
    style: Vec<Style>,
    cheaper: Option<Cheaper>,
}

/// A model's options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub shapes: Vec<Shape>,
    pub lengths: Vec<Length>,
    pub qualities: Vec<Quality>,
    pub styles: Vec<Style>,
    pub cheaper: Option<Cheaper>,
}

/// What a job picked, by option id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    pub shape: String,
    pub length: String,
    pub quality: String,
    /// Empty: no style.
    pub style: String,
}

fn id_ok(s: &str) -> bool {
    (1..=24).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn title_ok(s: &str) -> bool {
    let n = s.chars().count();
    (1..=TITLE_MAX).contains(&n)
        && !s
            .chars()
            .any(|c| c.is_control() || crate::generate::age::invisible(c))
        && s.trim() == s
        && !crate::generate::words::has_banned_word(s)
}

/// Every whole number of seconds a title promises as "about {n} second(s)". A number too big to
/// read counts as the biggest, so it never matches a real length.
fn seconds_in(title: &str) -> Vec<u32> {
    title
        .split("about ")
        .skip(1)
        .filter_map(|rest| {
            let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let tail = rest[n.len()..].trim_start();
            tail.starts_with("second")
                .then(|| n.parse().unwrap_or(u32::MAX))
        })
        .collect()
}

/// The largest option data read: far more than any model's.
const DATA_MAX: usize = 64 * 1024;

impl Length {
    /// How long the video is, to the nearest second.
    pub fn seconds(&self) -> u32 {
        (self.frames + self.fps / 2) / self.fps.max(1)
    }
}

impl Options {
    /// Reads the option data. Err: a reason for the log; the model then offers nothing.
    pub fn parse(text: &str) -> Result<Options, &'static str> {
        if text.len() > DATA_MAX {
            return Err("the option data is too big");
        }
        let raw: Raw = toml::from_str(text).map_err(|_| "the option data isn't readable")?;
        let unique = |ids: Vec<&str>| {
            ids.iter().all(|i| id_ok(i)) && ids.iter().collect::<HashSet<_>>().len() == ids.len()
        };
        if raw.shape.len() > MAX_OPTIONS
            || raw.length.len() > MAX_OPTIONS
            || raw.quality.len() > MAX_OPTIONS
            || raw.style.len() > MAX_OPTIONS
        {
            return Err("too many options");
        }
        if !unique(raw.shape.iter().map(|s| s.id.as_str()).collect())
            || !unique(raw.length.iter().map(|s| s.id.as_str()).collect())
            || !unique(raw.quality.iter().map(|s| s.id.as_str()).collect())
            || !unique(raw.style.iter().map(|s| s.id.as_str()).collect())
        {
            return Err("an option id is repeated or not a plain id");
        }
        // Choices are matched by title in the page, so a title is never repeated, and "No style"
        // is the page's own.
        let titles = |t: Vec<&str>| t.iter().collect::<HashSet<_>>().len() == t.len();
        if !titles(raw.shape.iter().map(|s| s.title.as_str()).collect())
            || !titles(raw.length.iter().map(|s| s.title.as_str()).collect())
            || !titles(raw.quality.iter().map(|s| s.title.as_str()).collect())
            || !titles(raw.style.iter().map(|s| s.title.as_str()).collect())
            || raw
                .style
                .iter()
                .any(|s| s.title == crate::generate::words::NO_STYLE)
        {
            return Err("an option title is repeated");
        }
        if raw.shape.is_empty() || raw.quality.is_empty() {
            return Err("a model needs at least one shape and one quality");
        }
        if !raw.shape.iter().all(|s| {
            title_ok(&s.title) && (64..=4096).contains(&s.width) && (64..=4096).contains(&s.height)
        }) {
            return Err("a shape is out of bounds");
        }
        if !raw.length.iter().all(|l| {
            title_ok(&l.title)
                && (1..=2000).contains(&l.frames)
                && (1..=120).contains(&l.fps)
                // A title never promises a length the run doesn't make.
                && seconds_in(&l.title).iter().all(|n| *n == l.seconds())
        }) {
            return Err("a length is out of bounds or its title promises another length");
        }
        if !raw
            .quality
            .iter()
            .all(|q| title_ok(&q.title) && (1..=200).contains(&q.steps))
        {
            return Err("a quality is out of bounds");
        }
        if !raw.style.iter().all(|s| {
            title_ok(&s.title)
                && (1..=STYLE_TEXT_MAX).contains(&s.text.chars().count())
                && !s.text.chars().any(char::is_control)
                && !crate::generate::words::has_banned_word(&s.text)
        }) {
            return Err("a style is out of bounds");
        }
        if let Some(c) = &raw.cheaper {
            let q = c
                .quality
                .as_ref()
                .is_none_or(|q| raw.quality.iter().any(|o| &o.id == q));
            let l = c
                .length
                .as_ref()
                .is_none_or(|l| raw.length.iter().any(|o| &o.id == l));
            if !q || !l || (c.quality.is_none() && c.length.is_none()) || !title_ok(&c.words) {
                return Err("the faster setting names an option the data doesn't have");
            }
        }
        Ok(Options {
            shapes: raw.shape,
            lengths: raw.length,
            qualities: raw.quality,
            styles: raw.style,
            cheaper: raw.cheaper,
        })
    }

    /// The picks to start from: the saved ones where the data still lists them, else the first
    /// option of each. A stored id the data no longer lists falls back with no line.
    pub fn defaults(&self, saved: &Picks) -> Picks {
        let first = |ids: Vec<&String>, want: &str| {
            ids.iter()
                .find(|i| i.as_str() == want)
                .or(ids.first())
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        Picks {
            shape: first(self.shapes.iter().map(|o| &o.id).collect(), &saved.shape),
            length: first(self.lengths.iter().map(|o| &o.id).collect(), &saved.length),
            quality: first(
                self.qualities.iter().map(|o| &o.id).collect(),
                &saved.quality,
            ),
            // No style is the first option when the data has styles.
            style: self
                .styles
                .iter()
                .find(|s| s.id == saved.style)
                .map(|s| s.id.clone())
                .unwrap_or_default(),
        }
    }

    pub fn shape(&self, id: &str) -> Option<&Shape> {
        self.shapes.iter().find(|s| s.id == id)
    }

    pub fn length(&self, id: &str) -> Option<&Length> {
        self.lengths.iter().find(|s| s.id == id)
    }

    pub fn quality(&self, id: &str) -> Option<&Quality> {
        self.qualities.iter().find(|s| s.id == id)
    }

    pub fn style(&self, id: &str) -> Option<&Style> {
        self.styles.iter().find(|s| s.id == id)
    }

    /// Whether `picks` names only options this data has (a style may be empty).
    pub fn fits(&self, picks: &Picks) -> bool {
        self.shape(&picks.shape).is_some()
            && self.quality(&picks.quality).is_some()
            && (self.lengths.is_empty() || self.length(&picks.length).is_some())
            && (picks.style.is_empty() || self.style(&picks.style).is_some())
    }

    /// The time table's key `WxHxFRAMESxSTEPS` (a picture has one frame), None when `picks` doesn't
    /// fit the data.
    pub fn size_key(&self, picks: &Picks) -> Option<String> {
        let (s, q) = (self.shape(&picks.shape)?, self.quality(&picks.quality)?);
        let frames = if self.lengths.is_empty() {
            1
        } else {
            self.length(&picks.length)?.frames
        };
        Some(format!("{}x{}x{}x{}", s.width, s.height, frames, q.steps))
    }

    /// The picks of the faster setting: the picks with the data's faster quality and length.
    pub fn cheaper_picks(&self, picks: &Picks) -> Option<Picks> {
        let c = self.cheaper.as_ref()?;
        let mut out = picks.clone();
        if let Some(q) = &c.quality {
            out.quality.clone_from(q);
        }
        if let Some(l) = &c.length {
            out.length.clone_from(l);
        }
        (out != *picks).then_some(out)
    }

    /// One value per slot name for `picks`, the description and the seed. The description is one
    /// text value: it is never spliced into anything. A style's words follow it after a blank line
    /// (joined here, in Rust, before it becomes the one value).
    pub fn values(&self, picks: &Picks, description: &str, seed: u64) -> Vec<(String, Value)> {
        let mut text = description.to_string();
        if let Some(s) = self.style(&picks.style) {
            text = format!("{text}\n\n{}", s.text);
        }
        let mut out = vec![("prompt".to_string(), Value::String(text))];
        if let Some(s) = self.shape(&picks.shape) {
            out.push(("width".into(), json!(s.width)));
            out.push(("height".into(), json!(s.height)));
        }
        if let Some(l) = self.length(&picks.length) {
            out.push(("frames".into(), json!(l.frames)));
        }
        if let Some(q) = self.quality(&picks.quality) {
            out.push(("steps".into(), json!(q.steps)));
        }
        out.push(("seed".into(), json!(seed)));
        out
    }
}
