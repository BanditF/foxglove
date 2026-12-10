//! The "Long conversations" section of the Workbench page (C4a; plan `review\workbench\c4-plan.md`):
//! what Claude does as a conversation grows long, and whether the app may search a project's
//! files. It sits under Engines, beside [`crate::engines::section`], and is a column of native
//! nodes: a heading, `toggle`s and `choice`s each followed by a quiet line saying what it means.
//!
//! The settings live in `<data>\workbench.toml` (`context.rs`, `search.rs`), and the page reads
//! them when it is drawn, so what it shows is what the next engine start uses. A press is
//! saved at once through [`crate::settings::save`]; the hub puts a control back and shows the
//! reason when the save is refused ([`SAVE_FAILED`]). Nothing here polls.
//!
//! What must hold:
//! - Every default is on at first run, nothing asks for consent, and a change applies to the next
//!   start of Claude (the last line says so); a running reply is never changed.
//! - Every control's words are its accessible name; the words say "app" and "Claude" (and, once,
//!   "Thicket, the AI app", where the search program is missing), never an internal word.
//! - Every refusal and every state that needs the user says what to do next.
//! - The history row is a fact, not a switch: the full history is the conversation itself.
//! - The page offers text limits up to 500 MB (a file may say up to 2048). A value written by hand
//!   that isn't an option is shown as it is, in its place, so the box never lies.
//! - Folders, the memory picker and pruning are not here (C4b to C4d).

use std::path::Path;

use serde_json::{json, Value};

use crate::context::ContextSettings;
use crate::page::{heading, node, toned, with_children};
use crate::search::{SearchSettings, MAX_FILES, MAX_TEXT_MB};
use crate::settings::{Damage, FILE};

/// The section's id.
pub const SECTION: &str = "wb-lc";
pub const SUMMARIZE: &str = "wb-lc-summarize";
pub const SEARCH: &str = "wb-lc-search";
pub const MAX_FILES_ID: &str = "wb-lc-max-files";
pub const MAX_TEXT_ID: &str = "wb-lc-max-text";
pub const DAMAGED: &str = "wb-lc-damaged";
pub const SEARCH_STATE: &str = "wb-lc-search-state";

pub const TITLE: &str = "Long conversations";
pub const SUMMARIZE_LABEL: &str = "Summarize automatically when the conversation gets long";
pub const SUMMARIZE_ON: &str = "Near the limit, Claude writes a short summary of the earlier messages and carries on. Every message stays in the conversation here.";
pub const SUMMARIZE_OFF: &str = "Claude stops when the conversation is too long for it. Start a new conversation in the same folder to go on.";
pub const HISTORY_LABEL: &str = "Full history";
pub const HISTORY_VALUE: &str = "Kept on this PC";
pub const HISTORY_NOTE: &str = "Summarizing only changes what Claude keeps in mind. Every message stays here until you delete the conversation.";
pub const SEARCH_LABEL: &str = "Let the app search the files in each conversation's folder";
pub const SEARCH_ON: &str = "Claude can search a conversation's folder by what the text means. The files are read on this PC's processor, never the graphics card, and nothing leaves this PC.";
pub const SEARCH_OFF: &str = "Claude still finds files by name and by the words in them.";
pub const PAUSED_GAMING: &str = "Search is paused while you're gaming. It carries on by itself when Gaming mode is off in the tray menu.";
pub const PAUSED_RESERVED: &str = "Search is paused while the graphics card is set aside for a game. It carries on by itself after you press Release GPU reservation in the tray menu.";
pub const NO_PROGRAM: &str = "Search isn't available yet: it needs Thicket, the AI app, on this PC. Install the AI app's newest version, then start a new conversation.";
pub const FILES_LABEL: &str = "Most files in a folder";
pub const TEXT_LABEL: &str = "Most text in a folder";
pub const LIMITS_NOTE: &str = "A folder over either limit isn't searched. Higher limits take longer to read the first time and use more memory.";
pub const DAMAGED_FIELD: &str = "Some settings couldn't be read, so their defaults are used. Change one here to save them again.";
pub const DAMAGED_FILE: &str = "The settings file couldn't be read, so the defaults are used. Change a setting here to start a new one; the old file is kept beside it.";
pub const SAVE_FAILED: &str =
    "Couldn't save the setting. Check that the drive has space, then try again.";
pub const STALE: &str = "The settings changed outside the app. Pick again.";
pub const ASIDE: &str = "wb-lc-aside";

/// The refusal for a settings file that is read-only or open in another program: the next step
/// is to clear that, and the user needs the file's path to do it.
pub fn save_locked_words(file: &Path) -> String {
    format!(
        "Couldn't save the setting, because the settings file is read-only or open in another program. Close that program, or clear Read-only in the file's Properties, then try again. The file is {}.",
        file.display()
    )
}

/// Said after a save set an unreadable settings file aside: where the old one is.
pub fn aside_words(to: &Path) -> String {
    format!(
        "The old settings file couldn't be read. It is kept as {}.",
        to.display()
    )
}

pub const APPLIES: &str =
    "Changes apply to new conversations, and to open ones the next time Claude starts in them.";

/// The file offers these (the file itself takes up to 2048 MB, see `search.rs`).
const FILE_OPTIONS: [u64; 4] = [5_000, 20_000, 50_000, 100_000];
/// Text limits in MB. The page stops at 500 MB until the search tool's memory use at larger
/// limits is fixed (Hub decision, 2026-12-10).
const TEXT_OPTIONS: [u64; 3] = [50, 200, 500];

/// What the page shows, read from the settings file when the page is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Long {
    pub auto_compact: bool,
    pub search: bool,
    pub max_files: u64,
    pub max_text_mb: u64,
    pub damage: Damage,
    /// Where a save put an unreadable settings file (this run); said until the app restarts.
    pub aside: Option<std::path::PathBuf>,
}

impl Default for Long {
    fn default() -> Self {
        Long {
            auto_compact: true,
            search: true,
            max_files: MAX_FILES,
            max_text_mb: MAX_TEXT_MB,
            damage: Damage::None,
            aside: None,
        }
    }
}

impl Long {
    /// The settings in `<data>\workbench.toml` (the defaults for anything missing or damaged),
    /// and how much of it couldn't be read. Quiet: the log is the engine start's.
    pub fn read(data: &Path, engine: &str) -> Long {
        let (context, d1) = ContextSettings::read(Some(&data.join(FILE)), engine);
        let (search, d2) = SearchSettings::read_checked(data);
        Long {
            auto_compact: context.auto_compact,
            search: search.enabled,
            max_files: search.max_files,
            max_text_mb: search.max_text_mb,
            damage: d1.worst(d2),
            aside: None,
        }
    }
}

/// Why search is held or missing, said under its toggle (one at a time, in this order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    None,
    Gaming,
    Reserved,
    /// The search program isn't on this PC.
    NoProgram,
}

impl Hold {
    fn words(self) -> Option<&'static str> {
        match self {
            Hold::None => None,
            Hold::Gaming => Some(PAUSED_GAMING),
            Hold::Reserved => Some(PAUSED_RESERVED),
            Hold::NoProgram => Some(NO_PROGRAM),
        }
    }
}

/// `20000` as `20,000`.
pub fn commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A text limit as the box says it: `200 MB`, `1 GB` for a whole number of 1024.
pub fn text_words(mb: u64) -> String {
    if mb >= 1024 && mb.is_multiple_of(1024) {
        format!("{} GB", mb / 1024)
    } else {
        format!("{} MB", commas(mb))
    }
}

/// The options of a choice: the offered values, plus `current` in its place when it isn't one.
fn options(offered: &[u64], current: u64, words: fn(u64) -> String) -> Vec<(String, u64)> {
    let mut all: Vec<u64> = offered.to_vec();
    if !all.contains(&current) {
        all.push(current);
        all.sort_unstable();
    }
    all.into_iter().map(|n| (words(n), n)).collect()
}

fn file_options(current: u64) -> Vec<(String, u64)> {
    options(&FILE_OPTIONS, current, commas)
}

fn text_options(current: u64) -> Vec<(String, u64)> {
    options(&TEXT_OPTIONS, current, text_words)
}

fn toggle(id: &str, label: &str, on: bool) -> Value {
    node("toggle", id, json!({"label": label, "value": on}))
}

fn choice(id: &str, label: &str, opts: &[(String, u64)], current: u64) -> Value {
    let words: Vec<&str> = opts.iter().map(|(w, _)| w.as_str()).collect();
    let value = opts
        .iter()
        .find(|(_, n)| *n == current)
        .map_or("", |(w, _)| w.as_str());
    node(
        "choice",
        id,
        json!({"label": label, "options": words, "value": value}),
    )
}

fn note(id: &str, text: &str) -> Value {
    toned(id, text, "off")
}

/// The section, from what the file says (`l`) and what holds search (`hold`).
pub fn section(l: &Long, hold: Hold) -> Value {
    let mut kids = vec![heading(format!("{SECTION}-title"), 2, TITLE)];
    match l.damage {
        Damage::None => {}
        Damage::Fields => kids.push(toned(DAMAGED, DAMAGED_FIELD, "attention")),
        Damage::File => kids.push(toned(DAMAGED, DAMAGED_FILE, "attention")),
    }
    if let Some(to) = &l.aside {
        kids.push(toned(ASIDE, aside_words(to), "attention"));
    }
    kids.push(toggle(SUMMARIZE, SUMMARIZE_LABEL, l.auto_compact));
    kids.push(note(
        "wb-lc-summarize-note",
        if l.auto_compact {
            SUMMARIZE_ON
        } else {
            SUMMARIZE_OFF
        },
    ));
    kids.push(node(
        "value",
        "wb-lc-history",
        json!({"label": HISTORY_LABEL, "value": HISTORY_VALUE, "tone": "neutral", "live": true}),
    ));
    kids.push(note("wb-lc-history-note", HISTORY_NOTE));
    kids.push(toggle(SEARCH, SEARCH_LABEL, l.search));
    kids.push(note(
        "wb-lc-search-note",
        if l.search { SEARCH_ON } else { SEARCH_OFF },
    ));
    if l.search {
        if let Some(words) = hold.words() {
            kids.push(toned(SEARCH_STATE, words, "attention"));
        }
        kids.push(choice(
            MAX_FILES_ID,
            FILES_LABEL,
            &file_options(l.max_files),
            l.max_files,
        ));
        kids.push(choice(
            MAX_TEXT_ID,
            TEXT_LABEL,
            &text_options(l.max_text_mb),
            l.max_text_mb,
        ));
        kids.push(note("wb-lc-limits-note", LIMITS_NOTE));
    }
    kids.push(note("wb-lc-applies", APPLIES));
    with_children(node("column", SECTION, json!({})), kids)
}

/// A press on one of the section's controls, understood.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Summarize(bool),
    Search(bool),
    MaxFiles(u64),
    MaxText(u64),
}

impl Change {
    /// The change a `change` event asks for, given what the page showed (`l`: a hand-written
    /// value is an option too). `None`: not one of the section's controls or not one of its
    /// values.
    /// Whether `node` is one of the section's controls.
    pub fn is_control(node: &str) -> bool {
        [SUMMARIZE, SEARCH, MAX_FILES_ID, MAX_TEXT_ID].contains(&node)
    }

    pub fn from_event(node: &str, value: &Value, l: &Long) -> Option<Change> {
        let pick = |opts: Vec<(String, u64)>| {
            let said = value.as_str()?;
            opts.into_iter().find(|(w, _)| w == said).map(|(_, n)| n)
        };
        match node {
            SUMMARIZE => value.as_bool().map(Change::Summarize),
            SEARCH => value.as_bool().map(Change::Search),
            MAX_FILES_ID => pick(file_options(l.max_files)).map(Change::MaxFiles),
            MAX_TEXT_ID => pick(text_options(l.max_text_mb)).map(Change::MaxText),
            _ => None,
        }
    }

    /// Writes the change into the settings table (only its own key).
    pub fn edit(self, engine: &str, table: &mut toml::Table) {
        let int = |n: u64| toml::Value::Integer(n as i64);
        match self {
            Change::Summarize(on) => {
                crate::settings::context_record(table, engine)
                    .insert("auto_compact".into(), toml::Value::Boolean(on));
            }
            Change::Search(on) => {
                table.insert("project_search".into(), toml::Value::Boolean(on));
            }
            Change::MaxFiles(n) => {
                table.insert("search_max_files".into(), int(n));
            }
            Change::MaxText(n) => {
                table.insert("search_max_text_mb".into(), int(n));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_with_the_thousands_comma() {
        assert_eq!(commas(500), "500");
        assert_eq!(commas(5_000), "5,000");
        assert_eq!(commas(20_000), "20,000");
        assert_eq!(commas(100_000), "100,000");
        assert_eq!(commas(1_234_567), "1,234,567");
        assert_eq!(text_words(200), "200 MB");
        assert_eq!(text_words(1024), "1 GB");
        assert_eq!(text_words(2048), "2 GB");
        assert_eq!(text_words(1536), "1,536 MB");
    }

    #[test]
    fn a_value_the_file_holds_by_hand_is_an_option_in_its_place() {
        let words = |o: Vec<(String, u64)>| o.into_iter().map(|(w, _)| w).collect::<Vec<_>>();
        assert_eq!(
            words(file_options(35_000)),
            ["5,000", "20,000", "35,000", "50,000", "100,000"]
        );
        assert_eq!(
            words(file_options(20_000)).len(),
            4,
            "an offered one adds none"
        );
        assert_eq!(
            words(text_options(2048)),
            ["50 MB", "200 MB", "500 MB", "2 GB"]
        );
        assert_eq!(
            words(text_options(1)),
            ["1 MB", "50 MB", "200 MB", "500 MB"]
        );
    }

    #[test]
    fn a_press_is_understood_only_as_one_of_the_values_shown() {
        let l = Long {
            max_files: 35_000,
            ..Long::default()
        };
        let ev = |n: &str, v: Value| Change::from_event(n, &v, &l);
        assert_eq!(ev(SUMMARIZE, json!(false)), Some(Change::Summarize(false)));
        assert_eq!(ev(SEARCH, json!(true)), Some(Change::Search(true)));
        assert_eq!(
            ev(MAX_FILES_ID, json!("35,000")),
            Some(Change::MaxFiles(35_000))
        );
        assert_eq!(
            ev(MAX_FILES_ID, json!("5,000")),
            Some(Change::MaxFiles(5_000))
        );
        assert_eq!(ev(MAX_TEXT_ID, json!("500 MB")), Some(Change::MaxText(500)));
        for (n, v) in [
            (SUMMARIZE, json!("no")),
            (MAX_FILES_ID, json!("36,000")),
            (MAX_FILES_ID, json!(5000)),
            (MAX_TEXT_ID, json!("1 GB")),
            (MAX_TEXT_ID, json!("2 GB")),
            ("wb-lc-history", json!(true)),
        ] {
            assert_eq!(ev(n, v.clone()), None, "{n} {v}");
        }
    }

    fn texts(n: &Value, out: &mut Vec<(String, String)>) {
        let p = &n["props"];
        for k in ["text", "label", "value"] {
            if let Some(s) = p[k].as_str() {
                out.push((n["id"].as_str().unwrap_or_default().into(), s.into()));
            }
        }
        for o in p["options"].as_array().into_iter().flatten() {
            out.extend(
                o.as_str()
                    .map(|s| (n["id"].as_str().unwrap().into(), s.into())),
            );
        }
        for c in n["children"].as_array().into_iter().flatten() {
            texts(c, out);
        }
    }

    #[test]
    fn the_words_are_the_plans_and_name_no_internal_part() {
        let mut all = Vec::new();
        for hold in [Hold::None, Hold::Gaming, Hold::Reserved, Hold::NoProgram] {
            for damage in [Damage::None, Damage::Fields, Damage::File] {
                for (auto, search) in [(true, true), (false, false)] {
                    let l = Long {
                        auto_compact: auto,
                        search,
                        damage,
                        ..Long::default()
                    };
                    texts(&section(&l, hold), &mut all);
                }
            }
        }
        for (id, t) in &all {
            let lower = t.to_lowercase();
            for banned in [
                "hideout",
                "sdk",
                "acp",
                "mcp",
                "lm studio",
                "index",
                "compaction",
                "module",
                "plugin",
                "session",
                "engine",
            ] {
                assert!(!lower.contains(banned), "{id}: {t:?} says {banned}");
            }
            // Thicket is named once, where the program is missing: "Thicket, the AI app".
            if lower.contains("thicket") {
                assert_eq!(id, SEARCH_STATE, "{t:?}");
                assert!(t.contains("Thicket, the AI app"));
            }
        }
        // The plan's strings, exactly.
        for want in [
            "Long conversations",
            "Summarize automatically when the conversation gets long",
            "Full history",
            "Kept on this PC",
            "Let the app search the files in each conversation's folder",
            "Most files in a folder",
            "Most text in a folder",
            "Changes apply to new conversations, and to open ones the next time Claude starts in them.",
        ] {
            assert!(all.iter().any(|(_, t)| t.contains(want)), "{want}");
        }
        // Every state that needs the user says the next step.
        for t in [DAMAGED_FIELD, DAMAGED_FILE, SAVE_FAILED, NO_PROGRAM] {
            let t = t.to_lowercase();
            assert!(
                t.contains("change") || t.contains("try again") || t.contains("install"),
                "{t}"
            );
        }
    }
}
