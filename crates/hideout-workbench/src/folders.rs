//! The folders of the user's conversations, for the Long conversations section (C4b; plan
//! `review\workbench\c4-plan.md` section 3.4): which folders there are, how each is named on the
//! page, and what the search program last said about it.
//!
//! The search program writes `<data>\search\index\<key>\status.json` for each folder it works on
//! (`projectsearch.py`: `state`, `line`, `done`, `total`, `folder`, and, since C4b, `why` and
//! `limit`). The page reads it when it is drawn: a file read, no watch, no timer.
//!
//! What must hold:
//! - Everything here that comes from outside is plain text and untrusted: a folder name (a user can
//!   name a folder anything) and a status file (any program may write it). Control characters and
//!   the invisible characters that reorder or hide text are dropped, the length is bounded, and
//!   nothing is read as markup (the section draws them as `label` and `toggle` words).
//! - A status file is read through the same capped reader as the settings: a link, a file over 64
//!   KiB or anything but a plain file reads as no status.
//! - A status that isn't for this folder, or is for a limit the user has since raised, says nothing.
//! - The key is `projectsearch.folder_key` of the search program: the first 16 hex digits of the
//!   SHA-256 of the path with `/` for `\`, no trailing `/`, lower case. A test here and one in the
//!   program pin the same strings.

use std::path::Path;

use sha2::{Digest, Sha256};

use crate::store::Entry;

/// The most characters of a folder's path on its toggle.
pub const LABEL_MAX: usize = 70;
/// The most characters of the search program's own line, when it has no reason to give.
pub const LINE_MAX: usize = 200;
/// The most folders that get a toggle on the page.
pub const MAX_FOLDERS: usize = 10;

/// A folder's name for the search program's files: 16 hex digits.
pub fn folder_key(folder: &str) -> String {
    let norm = folder
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase();
    let digest = Sha256::digest(norm.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Whether `c` is dropped from text that comes from outside: a control character, and the
/// invisible ones that hide or reorder text (zero-width, bidirectional marks and overrides,
/// the byte-order mark, line and paragraph separators).
fn dropped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
        )
}

/// `s` as plain text: the dropped characters removed, the ends trimmed.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !dropped(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

/// At most `max` characters, keeping the end and marking the cut: `…\code\foxglove`.
pub fn cut_left(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1);
    let tail: String = s.chars().skip(n - keep).collect();
    format!("…{tail}")
}

/// At most `max` characters, keeping the start and marking the cut.
pub fn cut_right(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{head}…")
}

/// The words a folder's toggle carries: its path as plain text, cut to [`LABEL_MAX`].
pub fn label(path: &str) -> String {
    cut_left(&clean(path), LABEL_MAX)
}

/// The distinct folders of the conversations, most recently active first. Two entries whose
/// folders compare equal under [`crate::search::norm`] are one folder, shown as the most recent
/// one holds it. An entry with no folder is left out.
pub fn distinct(entries: &[Entry]) -> Vec<String> {
    let mut by_recent: Vec<&Entry> = entries
        .iter()
        .filter(|e| !e.folder.trim().is_empty())
        .collect();
    by_recent.sort_by_key(|e| std::cmp::Reverse(e.last_active));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    // One row for each folder under `norm` and under the key that names its ids, so two rows
    // can never share an id.
    let mut keys = std::collections::HashSet::new();
    for e in by_recent {
        if seen.insert(crate::search::norm(&e.folder)) && keys.insert(folder_key(&e.folder)) {
            out.push(e.folder.clone());
        }
    }
    out
}

/// What the search program last said about a folder (`status.json`), as plain text and numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// `starting`, `building`, `partial`, `ready`, `paused`, `off` or `error` (anything else is
    /// kept as it was said and read as no news).
    pub state: String,
    /// Why a folder is off: `files`, `text` or `broad`. Empty from a program that doesn't say
    /// (before C4b), which is the "older tool" case.
    pub why: String,
    /// The cap that was passed: a number of files, or MB of text. 0 when not said.
    pub limit: u64,
    /// The program's own words, cleaned and cut to [`LINE_MAX`].
    pub line: String,
}

/// The status of `folder`, from `<search>\index\<key>\status.json` where `search` is
/// `<data>\search`. `None`: no file, or one that can't be trusted (a link, too big, not JSON, not
/// an object, or written for another folder).
pub fn read_status(search: &Path, folder: &str) -> Option<Status> {
    let file = search
        .join("index")
        .join(folder_key(folder))
        .join("status.json");
    let bytes = crate::context::read_capped(&file).ok().flatten()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let o = v.as_object()?;
    // The program always says which folder it is for (before C4b too): a status that doesn't,
    // or says another, is not this folder's.
    let said = o.get("folder").and_then(|f| f.as_str())?;
    if crate::search::norm(said) != crate::search::norm(folder) {
        return None;
    }
    let text = |k: &str, max: usize| {
        o.get(k)
            .and_then(|t| t.as_str())
            .map(|t| cut_right(&clean(t), max))
            .unwrap_or_default()
    };
    Some(Status {
        state: text("state", 20).to_lowercase(),
        why: text("why", 20).to_lowercase(),
        limit: o.get("limit").and_then(|n| n.as_u64()).unwrap_or(0),
        line: text("line", LINE_MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_the_search_programs_own() {
        // The same strings are pinned in Arete's tests/test_projectsearch.py.
        for (folder, key) in [
            ("C:\\Users\\Me\\Code\\Fox\\", "1df7fa239b84ad8b"),
            ("c:/users/me/code/fox", "1df7fa239b84ad8b"),
            (
                "D:\\\u{41f}\u{440}\u{43e}\u{435}\u{43a}\u{442}\\Fox",
                "f1759a61d7cf9f42",
            ),
            ("C:\\Code\\\u{c4}\u{d6} Stra\u{df}e", "a99aef1e7d4de361"),
        ] {
            assert_eq!(folder_key(folder), key, "{folder}");
        }
    }

    #[test]
    fn outside_text_is_plain_and_bounded() {
        assert_eq!(clean("a\u{0}b\nc\r\u{202E}d\u{200B}e\u{FEFF} "), "abcde");
        assert_eq!(clean("  C:\\x  "), "C:\\x");
        assert_eq!(cut_left("short", 70), "short");
        let long = format!("C:\\{}\\code\\foxglove", "a".repeat(100));
        let cut = label(&long);
        assert_eq!(cut.chars().count(), 70);
        assert!(cut.starts_with('…') && cut.ends_with("\\code\\foxglove"));
        // Cuts on characters, not bytes.
        let wide = "\u{4e2d}".repeat(200);
        assert_eq!(label(&wide).chars().count(), 70);
        assert_eq!(cut_right(&wide, 5).chars().count(), 5);
        // Markup stays text (the page draws it as words).
        assert_eq!(label("C:\\<b>x</b>\\**y**"), "C:\\<b>x</b>\\**y**");
    }

    fn entry(folder: &str, last: u64) -> Entry {
        Entry {
            id: "0".repeat(32),
            title: String::new(),
            title_from: crate::store::TitleFrom::Message,
            folder: folder.into(),
            route: "local".into(),
            engine: "claude-agent".into(),
            engine_version: String::new(),
            model: crate::store::ModelPin {
                pin: None,
                name: String::new(),
            },
            session: None,
            user_mode: None,
            memory: Default::default(),
            role: None,
            ws: None,
            created: 0,
            last_active: last,
        }
    }

    /// A scratch folder next to the test binary, inside the target folder (never %TEMP%).
    fn scratch(name: &str) -> std::path::PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("wb-folders-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Puts `bytes` where the program writes folder's status.json, and reads it back.
    fn read_with(search: &Path, folder: &str, bytes: &[u8]) -> Option<Status> {
        let dir = search.join("index").join(folder_key(folder));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("status.json"), bytes).unwrap();
        read_status(search, folder)
    }

    #[test]
    fn a_status_that_cannot_be_trusted_reads_as_none_or_as_plain_defaults() {
        let search = scratch("status");
        let f = "C:\\Code\\Fox";
        let ok = format!(
            r#"{{"state":"off","why":"files","limit":5,"line":"x","folder":{}}}"#,
            serde_json::to_string(f).unwrap()
        );
        let good = read_with(&search, f, ok.as_bytes()).expect("a good one reads");
        assert_eq!((good.state.as_str(), good.limit), ("off", 5));
        // Not a status at all: over 64 KiB, not JSON, torn, not an object, no folder, another folder.
        let big = format!("{ok}{}", " ".repeat(65 * 1024));
        for (what, bytes) in [
            ("over 64 KiB", big.as_bytes().to_vec()),
            ("not JSON", b"state: off".to_vec()),
            ("torn", ok.as_bytes()[..20].to_vec()),
            ("an array", b"[]".to_vec()),
            ("a string", b"\"x\"".to_vec()),
            ("empty", Vec::new()),
            (
                "no folder",
                br#"{"state":"off","why":"files","limit":5}"#.to_vec(),
            ),
            (
                "folder is a number",
                br#"{"state":"off","folder":5}"#.to_vec(),
            ),
            (
                "another folder",
                br#"{"state":"off","folder":"C:\\Elsewhere"}"#.to_vec(),
            ),
        ] {
            assert_eq!(read_with(&search, f, &bytes), None, "{what}");
        }
        // The right folder, wrong types: plain defaults, never a panic or a number from nowhere.
        let typed = |extra: &str| {
            let body = format!(
                r#"{{"folder":{},{extra}}}"#,
                serde_json::to_string(f).unwrap()
            );
            read_with(&search, f, body.as_bytes()).expect(extra)
        };
        for limit in [
            "-1",
            "1.5",
            r#""20000""#,
            "null",
            "true",
            "99999999999999999999999",
        ] {
            let s = typed(&format!(r#""state":"off","why":"files","limit":{limit}"#));
            assert_eq!(s.limit, 0, "{limit}");
        }
        let s = typed(r#""state":5,"why":7,"line":["x"]"#);
        assert_eq!(s, Status::default());
        // A huge line is cut, not refused.
        let huge = "x".repeat(60 * 1024);
        let s = typed(&format!(r#""state":"off","line":"{huge}""#));
        assert_eq!(s.line.chars().count(), LINE_MAX);
        // A link where the file is: not read (skipped when the link can't be made here).
        #[cfg(windows)]
        {
            let dir = search.join("index").join(folder_key(f));
            let target = search.join("target.json");
            std::fs::write(&target, ok.as_bytes()).unwrap();
            let link = dir.join("status.json");
            std::fs::remove_file(&link).unwrap();
            if std::os::windows::fs::symlink_file(&target, &link).is_ok() {
                assert_eq!(read_status(&search, f), None, "a link");
            }
        }
        let _ = std::fs::remove_dir_all(&search);
    }

    #[test]
    fn folders_that_differ_only_in_case_are_one_folder_with_one_id() {
        // NTFS treats \\Ärger\\ and \\ärger\\ as one folder; so do `norm` and the key.
        let (a, b) = ("C:\\Ärger", "c:/ärger/");
        assert_eq!(crate::search::norm(a), crate::search::norm(b));
        assert_eq!(folder_key(a), folder_key(b));
        assert_eq!(distinct(&[entry(a, 1), entry(b, 2)]), [b]);
        // Different folders stay different rows with different ids.
        let rows = distinct(&[entry("C:\\Ärger", 1), entry("C:\\Ärger\\x", 2)]);
        assert_eq!(rows.len(), 2);
        assert_ne!(folder_key(&rows[0]), folder_key(&rows[1]));
    }

    #[test]
    fn folders_are_distinct_and_most_recent_first() {
        let es = [
            entry("C:\\a", 10),
            entry("C:\\b", 30),
            entry("c:/A/", 20),
            entry("", 99),
            entry("  ", 98),
        ];
        // `C:\a` and `c:/A/` are one folder, held as the more recent one says.
        assert_eq!(distinct(&es), ["C:\\b", "c:/A/"]);
    }
}
