//! The Memory picker (W3-3; plan `review\workbench\w33-ux-plan.md`): how much of a long
//! conversation Claude on this PC keeps in mind before it summarizes. Two sizes, Everyday (the
//! model's own, 262K) and Long (1M, only where a recall pass proved it on this PC).
//!
//! Two places choose it. The Engines section holds the default for new conversations (the
//! `[memory]` table of `workbench.toml`, one key per model id, saved through
//! [`crate::settings::save`]); each conversation's header holds its own choice, kept on its index
//! entry at creation ([`crate::store::Entry::memory`]). This module is the words, the rows and the
//! one function that says which Long sizes are offered ([`Offering::offers`]); the page, the
//! header and the start all use it.
//!
//! What must hold:
//! - **Long is offered only on a proven pass.** The per-PC model file has a pass for exactly that
//!   model id and Long size ([`crate::route_local::models::Models::long`]) **and** the model file's
//!   size matches the last list the app already read this run. Before any list was read nothing
//!   is offered: an unknown is never a pass. Otherwise no box and no text is drawn (a greyed
//!   option would be a refusal with no step the user can take); the one exception is the line for a
//!   Long default whose pass went stale.
//! - **Drawing changes no file.** The model file is read only (never renamed, never written), the
//!   settings file is read only; a pick writes only its own key.
//! - **A missing reading is never "fits" or 0**: no list, no size, no usage reading means no Long,
//!   no swap and no "too long" refusal.
//! - Words say "app", "Claude", "memory" and "graphics memory"; never LM Studio, VRAM, token (new
//!   copy), recall, SDK or ACP. Every refusal says the next step.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde_json::{json, Value};

use crate::page::{node, toned};
use crate::route_local::ladder::size_words;
use crate::route_local::models::{self, Models};
use crate::route_local::{glob, LocalSpec, Memory, Sizes};

/// The Engines rows: the choice, the line for a value that couldn't be used, the line for a Long
/// default that isn't offered now, and the note. With a second model each id gets `-2`, `-3`...
pub const CHOICE: &str = "wb-engine-memory";
pub const DAMAGED: &str = "wb-engine-memory-damaged";
pub const GONE: &str = "wb-engine-memory-gone";
pub const NOTE: &str = "wb-engine-memory-note";
/// The conversation header's choice and the line under the context line.
pub const HEADER: &str = "wb-memory";
pub const NEXT: &str = "wb-memory-next";
/// The settings file's table.
pub const TABLE: &str = "memory";

/// The Engines label.
pub const LABEL: &str = "Memory for new conversations";
/// The header's label.
pub const HEADER_LABEL: &str = "Context size";

/// The note under the Engines choice.
pub const NOTE_WORDS: &str = "Long lets Claude keep more of a long conversation in mind before it summarizes. It takes more graphics memory, so Claude on this PC is slower to wake and leaves less for games while it's awake. If there isn't enough free graphics memory, Claude starts with a shorter memory and says so. Each conversation can change its own Context size at the top of its page.";

/// A press on the header while a reply runs in the conversation.
pub const REFUSE_RUNNING: &str =
    "Wait for Claude to finish, or press Stop, then change Context size.";
/// A press to Everyday on a conversation already above Everyday, with Summarize off.
pub const REFUSE_TOO_LONG: &str = "This conversation is too long for Everyday. Turn on Summarize automatically under Long conversations on the Workbench page, or keep Long.";

/// The choice's label for the model at `index` of `count` offers.
pub fn label(model: &str, count: usize) -> String {
    if count > 1 {
        format!("{LABEL} with {}", crate::page::shown_name(model))
    } else {
        LABEL.to_string()
    }
}

/// An id for the offer at `index` (the first keeps the plain id).
pub fn id_of(base: &str, index: usize) -> String {
    if index == 0 {
        base.to_string()
    } else {
        format!("{base}-{}", index + 1)
    }
}

/// The line when the stored value couldn't be used.
pub fn damaged_words(everyday: u64) -> String {
    format!(
        "The saved memory couldn't be used, so new conversations use Everyday ({}). Pick one above to save it again.",
        size_words(everyday)
    )
}

/// The line when the file says Long for a model whose Long isn't offered now.
pub fn gone_words(model: &str, everyday: u64) -> String {
    format!(
        "Long memory isn't offered for {} on this PC now, so new conversations use Everyday ({}). Your pick of Long is kept and used again when Long is offered.",
        crate::page::shown_name(model),
        size_words(everyday)
    )
}

/// The line under the context line after a change, until Claude starts again: what the next
/// message does. `summarize`: the last reading is above Everyday and Summarize is on.
pub fn next_words(to: Memory, everyday: u64, long: u64, summarize: bool) -> String {
    match to {
        Memory::Long => format!(
            "Claude starts with Long memory, {}, at your next message.",
            size_words(long)
        ),
        Memory::Everyday if summarize => format!(
            "Claude summarizes this conversation at your next message, to fit Everyday memory, {}.",
            size_words(everyday)
        ),
        Memory::Everyday => format!(
            "Claude starts with Everyday memory, {}, at your next message.",
            size_words(everyday)
        ),
    }
}

/// One Long size that is offered: the model, and the two sizes the box shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The server's id of the model: the key under `[memory]`.
    pub model: String,
    /// The route's pattern that matched it.
    pub pattern: String,
    pub everyday: u64,
    pub long: u64,
}

impl Offer {
    /// The two options as the box says them.
    pub fn options(&self) -> Vec<String> {
        vec![self.words(Memory::Everyday), self.words(Memory::Long)]
    }

    /// One option's words: "Everyday (262K)", "Long (1M)".
    pub fn words(&self, m: Memory) -> String {
        match m {
            Memory::Everyday => format!("Everyday ({})", size_words(self.everyday)),
            Memory::Long => format!("Long ({})", size_words(self.long)),
        }
    }

    /// The choice a press means, when `said` is one of the words shown now.
    pub fn pick(&self, said: &str) -> Option<Memory> {
        [Memory::Everyday, Memory::Long]
            .into_iter()
            .find(|m| self.words(*m) == said)
    }

    /// Whether the server's id `name` (a conversation's model) is this offer's model.
    pub fn is_for(&self, name: &str) -> bool {
        self.model == name || glob(&self.pattern, name)
    }
}

/// The file's identity for a cheap "did it change": its length and modified time.
type Stamp = (u64, Option<SystemTime>);

/// What the page and the start need to say which Long sizes are offered, without the route's
/// lock (a load can hold it for minutes): the route's data, the model file's place, the cell of
/// the last list's file sizes ([`crate::route_local::LocalRoute::offering`]).
#[derive(Clone)]
pub struct Offering {
    pub spec: Arc<LocalSpec>,
    pub models: PathBuf,
    pub sizes: Sizes,
    cache: Arc<Mutex<Option<(Stamp, Models)>>>,
}

impl Offering {
    pub fn new(spec: Arc<LocalSpec>, models: PathBuf, sizes: Sizes) -> Offering {
        Offering {
            spec,
            models,
            sizes,
            cache: Arc::default(),
        }
    }

    /// The model file as it is now, read again only when it changed (a conversation's page is
    /// drawn often; the file is small and rarely changes). Read only: nothing is renamed.
    fn notes(&self) -> Models {
        let stamp = std::fs::metadata(&self.models)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        match (&*cache, stamp) {
            (Some((was, notes)), Some(now)) if *was == now => notes.clone(),
            (_, Some(now)) => {
                let notes = models::peek(&self.models);
                *cache = Some((now, notes.clone()));
                notes
            }
            (_, None) => {
                *cache = None;
                Models::default()
            }
        }
    }

    /// The file sizes of the last list read, None before any.
    fn listed(&self) -> Option<BTreeMap<String, Option<u64>>> {
        self.sizes.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The Long sizes offered now, in the route's model order: a pass for exactly the model and
    /// size, and the file size of the last list the app read. No list read yet: none.
    pub fn offers(&self) -> Vec<Offer> {
        let Some(list) = self.listed() else {
            return Vec::new();
        };
        let notes = self.notes();
        let mut out = Vec::new();
        for spec in &self.spec.model {
            let Some((id, size)) = list.iter().find(|(id, _)| glob(&spec.pattern, id)) else {
                continue;
            };
            let found = notes.long(id, *size, self.spec.long_floor(spec), self.spec.long_max);
            if let Some(l) = found {
                out.push(Offer {
                    model: id.clone(),
                    pattern: spec.pattern.clone(),
                    everyday: spec.everyday_context,
                    long: l.context,
                });
            }
        }
        out
    }

    /// The listed models of the route that are not offered Long now, with their everyday size:
    /// what the "gone" line is drawn for when the file says Long. Empty before any list was read.
    pub fn others(&self) -> Vec<(String, u64)> {
        let Some(list) = self.listed() else {
            return Vec::new();
        };
        let offered: Vec<String> = self.offers().into_iter().map(|o| o.model).collect();
        let mut out = Vec::new();
        for spec in &self.spec.model {
            if let Some((id, _)) = list.iter().find(|(id, _)| glob(&spec.pattern, id)) {
                if !offered.contains(id) {
                    out.push((id.clone(), spec.everyday_context));
                }
            }
        }
        out
    }
}

/// What `workbench.toml` says about the default memory, as read when the page is drawn.
#[derive(Debug, Clone, Default)]
pub struct Defaults {
    table: Option<toml::Table>,
    /// The file can't be used at all (not text, not a table, too big, not a plain file).
    file_damaged: bool,
}

/// One model's stored default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stored {
    /// What new conversations use.
    pub choice: Memory,
    /// The file has a value for it that can't be used (then `choice` is Everyday).
    pub damaged: bool,
    /// The file says Long, whether or not it is offered now.
    pub says_long: bool,
}

impl Defaults {
    /// The settings file in `data`, read only. A file the OS won't let go of just now is read as
    /// no setting (never as damaged: nothing is claimed of a file that wasn't seen).
    pub fn read(data: &Path) -> Defaults {
        match crate::context::read_capped(&data.join(crate::settings::FILE)) {
            Ok(None) => Defaults::default(),
            Err(e) if e.io.is_some() => Defaults::default(),
            Err(_) => Defaults {
                table: None,
                file_damaged: true,
            },
            Ok(Some(bytes)) => {
                let table = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|t| toml::from_str::<toml::Table>(t).ok());
                Defaults {
                    file_damaged: table.is_none(),
                    table,
                }
            }
        }
    }

    /// As [`Defaults::read`], for the moment a conversation is made: a file the OS won't let go
    /// of is read again a few times, and when it still can't be read the answer is None (the
    /// caller keeps what it last knew; nothing is claimed of a file that wasn't seen).
    pub fn read_retrying(data: &Path) -> Option<Defaults> {
        for tries in 0..5 {
            match crate::context::read_capped(&data.join(crate::settings::FILE)) {
                Err(e) if e.io.is_some() => {
                    if tries < 4 {
                        std::thread::sleep(std::time::Duration::from_millis(40));
                    }
                }
                _ => return Some(Defaults::read(data)),
            }
        }
        None
    }

    /// Defaults from a parsed file (tests).
    pub fn from_table(table: toml::Table) -> Defaults {
        Defaults {
            table: Some(table),
            file_damaged: false,
        }
    }

    /// The stored default for the model `id`.
    pub fn stored(&self, id: &str) -> Stored {
        let unusable = Stored {
            choice: Memory::Everyday,
            damaged: true,
            says_long: false,
        };
        if self.file_damaged {
            return unusable;
        }
        let Some(table) = &self.table else {
            return Stored {
                choice: Memory::Everyday,
                damaged: false,
                says_long: false,
            };
        };
        match table.get(TABLE) {
            None => Stored {
                choice: Memory::Everyday,
                damaged: false,
                says_long: false,
            },
            Some(toml::Value::Table(t)) => match t.get(id) {
                None => Stored {
                    choice: Memory::Everyday,
                    damaged: false,
                    says_long: false,
                },
                Some(v) => match v.as_str().and_then(Memory::from_word) {
                    Some(choice) => Stored {
                        choice,
                        damaged: false,
                        says_long: choice == Memory::Long,
                    },
                    None => unusable,
                },
            },
            Some(_) => unusable,
        }
    }
}

/// Writes the pick into the settings table: only `[memory]`'s key for the model. A `memory` that
/// isn't a table is replaced by one (the pick is the way to save it again).
pub fn edit(model: &str, to: Memory, table: &mut toml::Table) {
    let slot = table
        .entry(TABLE)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !slot.is_table() {
        *slot = toml::Value::Table(toml::Table::new());
    }
    if let toml::Value::Table(t) = slot {
        t.insert(model.into(), toml::Value::String(to.word().into()));
    }
}

/// What the Engines section draws of Memory.
#[derive(Debug, Clone, Default)]
pub struct View {
    /// Each offered model with its stored default.
    pub offers: Vec<(Offer, Stored)>,
    /// A model that isn't offered Long now but whose default says Long: (model, everyday size).
    pub gone: Vec<(String, u64)>,
}

impl View {
    /// The view from what is offered, the route's other models and the settings file.
    pub fn of(offering: &Offering, defaults: &Defaults) -> View {
        let offers = offering
            .offers()
            .into_iter()
            .map(|o| {
                let s = defaults.stored(&o.model);
                (o, s)
            })
            .collect();
        let gone = offering
            .others()
            .into_iter()
            .filter(|(id, _)| defaults.stored(id).says_long)
            .collect();
        View { offers, gone }
    }
}

/// The rows under the sleep note and before Long conversations: for each offered model its
/// choice (and its line when the stored value couldn't be used), the lines for a Long default
/// that isn't offered, and the note. Nothing at all when there is nothing to say: no Long offered
/// means no box and no text.
pub fn rows(v: &View) -> Vec<Value> {
    let mut out = Vec::new();
    let count = v.offers.len();
    for (i, (offer, stored)) in v.offers.iter().enumerate() {
        let mut props = json!({
            "label": label(&offer.model, count),
            "options": offer.options(),
            "value": offer.words(stored.choice),
        });
        if stored.damaged {
            // The value shown stands in for one that couldn't be read: picking it saves it.
            props["repick"] = json!(true);
        }
        out.push(node("choice", id_of(CHOICE, i), props));
        if stored.damaged {
            out.push(toned(
                id_of(DAMAGED, i),
                damaged_words(offer.everyday),
                "attention",
            ));
        }
    }
    for (i, (model, everyday)) in v.gone.iter().enumerate() {
        out.push(toned(id_of(GONE, i), gone_words(model, *everyday), "off"));
    }
    if count > 0 {
        out.push(toned(NOTE, NOTE_WORDS, "off"));
    }
    out
}

/// The conversation header's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub everyday: u64,
    pub long: u64,
    pub value: Memory,
}

impl Header {
    fn offer(&self) -> Offer {
        Offer {
            model: String::new(),
            pattern: String::new(),
            everyday: self.everyday,
            long: self.long,
        }
    }

    /// The options as shown.
    pub fn options(&self) -> Vec<String> {
        self.offer().options()
    }

    /// The choice a press means.
    pub fn pick(&self, said: &str) -> Option<Memory> {
        self.offer().pick(said)
    }

    /// The header's `choice`, named "Context size, Long (1M)".
    pub fn node(&self) -> Value {
        node(
            "choice",
            HEADER,
            json!({
                "label": HEADER_LABEL,
                "options": self.options(),
                "value": self.offer().words(self.value),
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_say_the_sizes() {
        let o = Offer {
            model: "qwen/qwen4-35b-a3b".into(),
            pattern: "*qwen4-35b-a3b*".into(),
            everyday: 262_144,
            long: 1_048_576,
        };
        assert_eq!(o.options(), ["Everyday (262K)", "Long (1M)"]);
        assert_eq!(o.pick("Long (1M)"), Some(Memory::Long));
        assert_eq!(o.pick("Long"), None);
        assert!(o.is_for("qwen/qwen4-35b-a3b") && o.is_for("x/Qwen4-35B-A3B-q4"));
        assert!(!o.is_for("qwen/qwen3.8-27b"));
        assert_eq!(
            next_words(Memory::Long, 262_144, 1_048_576, false),
            "Claude starts with Long memory, 1M, at your next message."
        );
        assert_eq!(
            next_words(Memory::Everyday, 262_144, 1_048_576, true),
            "Claude summarizes this conversation at your next message, to fit Everyday memory, 262K."
        );
    }

    #[test]
    fn a_stored_value_that_cannot_be_used_is_damaged_and_everyday() {
        let t = |s: &str| Defaults::from_table(toml::from_str(s).unwrap());
        let id = "qwen/qwen4-35b-a3b";
        assert!(!t("").stored(id).damaged);
        assert_eq!(
            t("[memory]\n'qwen/qwen4-35b-a3b' = 'long'")
                .stored(id)
                .choice,
            Memory::Long
        );
        for bad in [
            "[memory]\n'qwen/qwen4-35b-a3b' = 'huge'",
            "[memory]\n'qwen/qwen4-35b-a3b' = 5",
            "memory = 'long'",
            "memory = [1]",
        ] {
            let s = t(bad).stored(id);
            assert!(
                s.damaged && s.choice == Memory::Everyday && !s.says_long,
                "{bad}"
            );
        }
        // Another model's value says nothing about this one.
        assert!(!t("[memory]\nother = 'huge'").stored(id).damaged);
    }

    #[test]
    fn a_pick_writes_its_own_key_and_replaces_a_memory_that_is_not_a_table() {
        let mut t: toml::Table = toml::from_str("a = 1\n[memory]\nother = 'long'").unwrap();
        edit("m", Memory::Everyday, &mut t);
        assert_eq!(t["a"].as_integer(), Some(1));
        assert_eq!(t["memory"]["other"].as_str(), Some("long"));
        assert_eq!(t["memory"]["m"].as_str(), Some("everyday"));
        let mut t: toml::Table = toml::from_str("memory = 'x'").unwrap();
        edit("m", Memory::Long, &mut t);
        assert_eq!(t["memory"]["m"].as_str(), Some("long"));
    }

    #[test]
    fn nothing_is_drawn_without_an_offer_and_a_second_model_gets_its_own_ids() {
        assert!(rows(&View::default()).is_empty());
        let offer = |m: &str| Offer {
            model: m.into(),
            pattern: "*".into(),
            everyday: 262_144,
            long: 1_048_576,
        };
        let stored = Stored {
            choice: Memory::Everyday,
            damaged: false,
            says_long: false,
        };
        let v = View {
            offers: vec![(offer("a/one"), stored), (offer("b/two"), stored)],
            gone: Vec::new(),
        };
        let r = rows(&v);
        let ids: Vec<&str> = r.iter().map(|n| n["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "wb-engine-memory",
                "wb-engine-memory-2",
                "wb-engine-memory-note"
            ]
        );
        assert_eq!(
            r[1]["props"]["label"],
            "Memory for new conversations with b/two"
        );
    }
}
