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
//! - Under the search toggle each folder of the user's conversations has its own toggle and the
//!   folder's state in words (C4b): off for one folder is `project_search_off`. A folder's name
//!   and the search program's line are untrusted text ([`crate::folders`]).
//! - The memory picker and pruning are not here (C4c, C4d).

use std::path::Path;

use serde_json::{json, Value};

use crate::context::ContextSettings;
use crate::folders::{self, Status};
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
pub const SEARCH_ON: &str = "Claude can search a conversation's folder by what the text means. The search runs on this PC's processor, never the graphics card. What it finds is part of the conversation: it stays on this PC with Claude on this PC, and goes to Anthropic with Claude with your API key.";
pub const SEARCH_OFF: &str = "Claude still finds files by name and by the words in them.";
pub const PAUSED_GAMING: &str = crate::gaming::SEARCH_UNNAMED;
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

pub const FOLDERS_TITLE: &str = "Search these folders:";
pub const FOLDERS_TITLE_ID: &str = "wb-lc-folders-title";
pub const FOLDERS_MORE_ID: &str = "wb-lc-f-more";
/// The ids of a folder's toggle and its line: `wb-lc-f-<key>` and `wb-lc-f-<key>-line`. The key
/// is the folder's own (`folders::folder_key`), so the ids stay put when the order changes and
/// the keyboard focus stays on the folder that was pressed.
pub const FOLDER_PREFIX: &str = "wb-lc-f-";
pub const FOLDER_READING: &str =
    "Still reading this folder's files. They are searchable as they are done.";
pub const FOLDER_ERROR: &str =
    "Search couldn't read this folder's files just now. It tries again when something changes.";

/// A folder that is never searched: its words, with the path cut for the page.
pub fn broad_words(path: &str) -> String {
    format!(
        "{}: not searched, because it's a whole drive, a network share or your home folder.",
        folders::label(path)
    )
}

/// The line under a folder that is over a limit.
pub fn over_files_words(limit: u64) -> String {
    format!(
        "More than {} files, so it isn't searched. Raise Most files in a folder above to search it.",
        commas(limit)
    )
}

pub fn over_text_words(limit_mb: u64) -> String {
    format!(
        "More than {} of text, so it isn't searched. Raise Most text in a folder above to search it.",
        text_words(limit_mb)
    )
}

/// Folders past the ten shown: which ones they are, and how to list one.
pub fn more_words(n: usize) -> String {
    if n == 1 {
        "1 more folder, used less recently, keeps its own setting. Start a conversation in it to list it here.".to_string()
    } else {
        format!("{n} more folders, used less recently, keep their own setting. Start a conversation in one to list it here.")
    }
}

/// A folder that is off with no reason given (a program from before C4b, or a status file not
/// yet written again): the app's own words. The program's text is never shown on the page.
pub const OFF_NO_REASON: &str = "This folder was too big to search the last time Claude started in it. Raise Most files in a folder or Most text in a folder above to search it.";

/// A press on a folder that is no longer in the list.
pub const LIST_CHANGED: &str = "This list changed. Pick again.";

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
    /// `project_search_off`: the folders search is off for, as written.
    pub off: Vec<String>,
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
            off: Vec::new(),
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
            off: search.off_folders,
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

/// One folder of the user's conversations on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRow {
    /// `folders::folder_key` of the path: the ids' tail.
    pub key: String,
    /// The folder as the conversation holds it (what `project_search_off` gets).
    pub path: String,
    /// Search is on for it (not in `project_search_off`).
    pub on: bool,
    /// A drive, a share or the home folder: never searched, so no toggle.
    pub broad: bool,
    /// The folder's state in words, and its tone.
    pub line: Option<(String, &'static str)>,
}

/// The folders on the page: at most [`folders::MAX_FOLDERS`], and how many more there are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folders {
    pub rows: Vec<FolderRow>,
    pub more: usize,
}

/// What the search program's status says under a folder (`None`: nothing to say). A status for
/// a limit the user has since raised says nothing: the next start reads the new limit, and
/// "raise it" would be asking for what is already done.
pub fn status_line(s: &Status, l: &Long) -> Option<(String, &'static str)> {
    let attention = |t: String| (!t.is_empty()).then_some((t, "attention"));
    match s.state.as_str() {
        "off" => match (s.why.as_str(), s.limit) {
            ("files", n) if n > 0 => {
                if l.max_files > n {
                    None
                } else {
                    attention(over_files_words(n))
                }
            }
            ("text", n) if n > 0 => {
                if l.max_text_mb > n {
                    None
                } else {
                    attention(over_text_words(n))
                }
            }
            // The program says it is a whole drive, share or home folder: the app decides that
            // for itself (such a folder has no toggle), so there is nothing to raise.
            ("broad", _) => None,
            // An older program (no reason given) or one this page doesn't know: the app's words.
            _ => attention(OFF_NO_REASON.to_string()),
        },
        "error" => attention(FOLDER_ERROR.to_string()),
        "building" | "partial" => Some((FOLDER_READING.to_string(), "off")),
        // starting, ready, paused (the state line says so once), or news this page can't read.
        _ => None,
    }
}

/// The folders to list, from the conversations' folders (most recent first, as
/// [`folders::distinct`] gives them), what the settings say (`l`), the search program's files in
/// `search` (`<data>\search`) and whether a folder is never searched (`broad`).
pub fn folder_rows(
    paths: &[String],
    l: &Long,
    search: &Path,
    broad: &dyn Fn(&Path) -> bool,
) -> Folders {
    let rows = paths
        .iter()
        .take(folders::MAX_FOLDERS)
        .map(|path| {
            let is_broad = broad(Path::new(path));
            let norm = crate::search::norm(path);
            let on = !l.off.iter().any(|f| crate::search::norm(f) == norm);
            let line = if is_broad || !on {
                None
            } else {
                folders::read_status(search, path).and_then(|s| status_line(&s, l))
            };
            FolderRow {
                key: folders::folder_key(path),
                path: path.clone(),
                on,
                broad: is_broad,
                line,
            }
        })
        .collect();
    Folders {
        rows,
        more: paths.len().saturating_sub(folders::MAX_FOLDERS),
    }
}

fn folder_nodes(f: &Folders, out: &mut Vec<Value>) {
    if f.rows.is_empty() {
        return;
    }
    out.push(node(
        "label",
        FOLDERS_TITLE_ID,
        json!({"text": FOLDERS_TITLE}),
    ));
    for r in &f.rows {
        let id = format!("{FOLDER_PREFIX}{}", r.key);
        if r.broad {
            out.push(note(&format!("{id}-line"), &broad_words(&r.path)));
            continue;
        }
        out.push(toggle(&id, &folders::label(&r.path), r.on));
        if let Some((text, tone)) = &r.line {
            // (contract 1.43) One step in, under the toggle's words, so the line reads as
            // the toggle's own and not the next folder's.
            let mut line = toned(format!("{id}-line"), text.as_str(), tone);
            line["props"]["indent"] = json!(1);
            out.push(line);
        }
    }
    if f.more > 0 {
        out.push(note(FOLDERS_MORE_ID, &more_words(f.more)));
    }
}

fn toggle(id: &str, label: &str, on: bool) -> Value {
    node("toggle", id, json!({"label": label, "value": on}))
}

pub(crate) fn choice(id: &str, label: &str, opts: &[(String, u64)], current: u64) -> Value {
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
pub fn section(l: &Long, hold: Hold, folders: &Folders) -> Value {
    section_say(l, hold, folders, &crate::gaming::Cause::Unnamed)
}

/// [`section`] with the cause Gaming mode holds for (gaming v2), said under the search toggle.
pub fn section_say(l: &Long, hold: Hold, folders: &Folders, cause: &crate::gaming::Cause) -> Value {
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
        let words = match hold {
            Hold::Gaming => Some(cause.search()),
            other => other.words().map(str::to_string),
        };
        if let Some(words) = words {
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
        folder_nodes(folders, &mut kids);
    }
    kids.push(note("wb-lc-applies", APPLIES));
    with_children(node("column", SECTION, json!({})), kids)
}

/// A press on one of the section's controls, understood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Summarize(bool),
    Search(bool),
    MaxFiles(u64),
    MaxText(u64),
    /// Search for one folder: its path as the conversation holds it, and whether it is on.
    Folder {
        path: String,
        on: bool,
    },
}

impl Change {
    /// The change a `change` event asks for, given what the page showed (`l`: a hand-written
    /// value is an option too). `None`: not one of the section's controls or not one of its
    /// values.
    /// Whether `node` is one of the section's controls.
    pub fn is_control(node: &str) -> bool {
        [SUMMARIZE, SEARCH, MAX_FILES_ID, MAX_TEXT_ID].contains(&node)
            || node.starts_with(FOLDER_PREFIX)
    }

    pub fn from_event(node: &str, value: &Value, l: &Long, folders: &Folders) -> Option<Change> {
        let pick = |opts: Vec<(String, u64)>| {
            let said = value.as_str()?;
            opts.into_iter().find(|(w, _)| w == said).map(|(_, n)| n)
        };
        match node {
            SUMMARIZE => value.as_bool().map(Change::Summarize),
            SEARCH => value.as_bool().map(Change::Search),
            MAX_FILES_ID => pick(file_options(l.max_files)).map(Change::MaxFiles),
            MAX_TEXT_ID => pick(text_options(l.max_text_mb)).map(Change::MaxText),
            // A toggle the page shows now: a folder that is gone, or is never searched, is stale.
            n => {
                let key = n.strip_prefix(FOLDER_PREFIX)?;
                let row = folders.rows.iter().find(|r| r.key == key && !r.broad)?;
                Some(Change::Folder {
                    path: row.path.clone(),
                    on: value.as_bool()?,
                })
            }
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
            Change::Folder { path, on } => {
                let here = crate::search::norm(&path);
                let mut off: Vec<toml::Value> = match table.remove("project_search_off") {
                    Some(toml::Value::Array(a)) => a.into_iter().filter(|v| v.is_str()).collect(),
                    _ => Vec::new(),
                };
                let same =
                    |v: &toml::Value| v.as_str().is_some_and(|f| crate::search::norm(f) == here);
                if on {
                    off.retain(|v| !same(v));
                } else if !off.iter().any(same) {
                    off.push(toml::Value::String(path));
                }
                table.insert("project_search_off".into(), toml::Value::Array(off));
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
        let none = Folders::default();
        let ev = |n: &str, v: Value| Change::from_event(n, &v, &l, &none);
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

    /// A scratch folder next to the test binary, inside the target folder (never %TEMP%).
    fn scratch(name: &str) -> std::path::PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("wb-long-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn status(state: &str, why: &str, limit: u64, line: &str) -> Status {
        Status {
            state: state.into(),
            why: why.into(),
            limit,
            line: line.into(),
        }
    }

    #[test]
    fn a_folders_state_is_said_in_the_plans_words() {
        let l = Long::default();
        let said = |s: Status| status_line(&s, &l);
        assert_eq!(
            said(status("off", "files", 20_000, "x")),
            Some((
                "More than 20,000 files, so it isn't searched. Raise Most files in a folder above to search it.".into(),
                "attention"
            ))
        );
        assert_eq!(
            said(status("off", "text", 200, "x")).unwrap().0,
            "More than 200 MB of text, so it isn't searched. Raise Most text in a folder above to search it."
        );
        assert_eq!(
            said(status("off", "text", 2048, "x")).unwrap().0,
            "More than 2 GB of text, so it isn't searched. Raise Most text in a folder above to search it."
        );
        assert_eq!(
            said(status("error", "", 0, "ignored")),
            Some((FOLDER_ERROR.into(), "attention"))
        );
        for state in ["building", "partial"] {
            assert_eq!(
                said(status(state, "", 0, "")),
                Some((FOLDER_READING.into(), "off")),
                "{state}"
            );
        }
        // Said once for all folders (paused), or nothing to say.
        for state in ["paused", "ready", "starting", "something new", ""] {
            assert_eq!(said(status(state, "", 0, "x")), None, "{state}");
        }
        // An older program gives no reason: the app's own words, never the program's text.
        for line in ["Search is off for this folder: more than 20,000 files.", ""] {
            assert_eq!(
                said(status("off", "", 0, line)),
                Some((OFF_NO_REASON.into(), "attention")),
                "{line:?}"
            );
        }
        assert_eq!(
            said(status("off", "elsewhere", 0, "x")).unwrap().0,
            OFF_NO_REASON
        );
        assert_eq!(said(status("off", "broad", 0, "x")), None);
        // A limit the user has raised since is no longer news; one still at or under it is.
        let raised = Long {
            max_files: 50_000,
            max_text_mb: 500,
            ..Long::default()
        };
        assert_eq!(
            status_line(&status("off", "files", 20_000, ""), &raised),
            None
        );
        assert_eq!(status_line(&status("off", "text", 200, ""), &raised), None);
        assert!(status_line(&status("off", "files", 50_000, ""), &raised).is_some());
    }

    #[test]
    fn a_press_on_a_folder_writes_its_path_and_a_press_back_removes_every_spelling() {
        let rows = Folders {
            rows: vec![
                FolderRow {
                    key: "aaaaaaaaaaaaaaaa".into(),
                    path: "C:\\Work\\Fox".into(),
                    on: true,
                    broad: false,
                    line: None,
                },
                FolderRow {
                    key: "bbbbbbbbbbbbbbbb".into(),
                    path: "D:\\".into(),
                    on: true,
                    broad: true,
                    line: None,
                },
            ],
            more: 0,
        };
        let l = Long::default();
        let press = |n: &str, v: Value| Change::from_event(n, &v, &l, &rows);
        let off = press("wb-lc-f-aaaaaaaaaaaaaaaa", json!(false)).unwrap();
        assert_eq!(
            off,
            Change::Folder {
                path: "C:\\Work\\Fox".into(),
                on: false
            }
        );
        let mut t: toml::Table =
            toml::from_str("other = 1\nproject_search_off = ['E:\\Else']").unwrap();
        off.clone().edit("claude-agent", &mut t);
        off.edit("claude-agent", &mut t);
        let list = |t: &toml::Table| -> Vec<String> {
            t["project_search_off"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            list(&t),
            ["E:\\Else", "C:\\Work\\Fox"],
            "once, the others kept"
        );
        assert_eq!(t["other"].as_integer(), Some(1));
        // On again removes it however it was written by hand.
        t.insert(
            "project_search_off".into(),
            toml::Value::Array(vec!["c:/work/fox/".into(), "E:\\Else".into()]),
        );
        Change::Folder {
            path: "C:\\Work\\Fox".into(),
            on: true,
        }
        .edit("claude-agent", &mut t);
        assert_eq!(list(&t), ["E:\\Else"]);
        // A folder that is not on the page, a never-searched one and a word for a bool are not
        // understood (the service says the page changed).
        assert_eq!(press("wb-lc-f-cccccccccccccccc", json!(true)), None);
        assert_eq!(press("wb-lc-f-bbbbbbbbbbbbbbbb", json!(true)), None);
        assert_eq!(press("wb-lc-f-aaaaaaaaaaaaaaaa", json!("off")), None);
        assert_eq!(press("wb-lc-f-more", json!(true)), None);
        assert!(Change::is_control("wb-lc-f-cccccccccccccccc"));
    }

    #[test]
    fn folders_list_ten_and_say_how_many_more() {
        assert_eq!(more_words(1), "1 more folder, used less recently, keeps its own setting. Start a conversation in it to list it here.");
        assert_eq!(more_words(2), "2 more folders, used less recently, keep their own setting. Start a conversation in one to list it here.");
        let paths: Vec<String> = (0..12).map(|i| format!("C:\\Code\\p{i}")).collect();
        let nowhere = scratch("none");
        let f = folder_rows(&paths, &Long::default(), &nowhere, &|_| false);
        assert_eq!(f.rows.len(), 10);
        assert_eq!(f.more, 2);
        assert_eq!(f.rows[0].path, "C:\\Code\\p0");
        let mut kids = Vec::new();
        folder_nodes(&f, &mut kids);
        let ids: Vec<&str> = kids.iter().filter_map(|k| k["id"].as_str()).collect();
        assert_eq!(ids.first(), Some(&FOLDERS_TITLE_ID));
        assert_eq!(ids.last(), Some(&FOLDERS_MORE_ID));
        assert_eq!(ids.len(), 12, "a title, ten toggles, the more line");
    }

    #[test]
    fn a_folder_the_user_turned_off_shows_no_old_status() {
        let search = scratch("off");
        let path = "C:\\Code\\Old";
        let dir = search.join("index").join(folders::folder_key(path));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("status.json"),
            r#"{"state":"off","line":"x","folder":"C:\\Code\\Old","why":"files","limit":20000}"#,
        )
        .unwrap();
        let paths = [path.to_string()];
        let on = folder_rows(&paths, &Long::default(), &search, &|_| false);
        assert!(on.rows[0].line.is_some());
        let off = Long {
            off: vec!["c:/code/old".into()],
            ..Long::default()
        };
        let f = folder_rows(&paths, &off, &search, &|_| false);
        assert!(!f.rows[0].on && f.rows[0].line.is_none());
        let broad = folder_rows(&paths, &Long::default(), &search, &|_| true);
        assert!(broad.rows[0].broad && broad.rows[0].line.is_none());
        let _ = std::fs::remove_dir_all(&search);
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
                    texts(&section(&l, hold, &Folders::default()), &mut all);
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
