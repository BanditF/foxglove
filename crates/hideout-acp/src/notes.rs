//! A project's notes (`CLAUDE.md`, else `AGENTS.md`), read by the client itself.
//!
//! The engine's sessions load user settings only (the S5 probe, 2026-12-07: a project's
//! `.claude/settings.json` ran its hooks and its `apiKeyHelper` replaced the key). So the engine
//! no longer reads the project's notes either; the client reads them here and sends the text as
//! appended system-prompt instructions. (The adapter's own `claude auth status` check still runs
//! in the project folder with every settings source loaded; see
//! `review\workbench\security-review-1752.md`, probe P2.)
//!
//! What must hold:
//! - Only the spec's `notes_files`, each a plain file name directly in the session's folder, are
//!   ever opened, in order; the first with any text wins (an empty or whitespace-only one falls
//!   through to the next). Nothing under `.claude` (or any other folder) is opened, and no link
//!   or other reparse point is ever read.
//! - The text is plain text: no `@import` is resolved, nothing is run.
//! - At most [`NOTES_LIMIT`] bytes of text go out (counted after invalid bytes become U+FFFD),
//!   cut on a character boundary; a longer file is cut and a log line says so.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// The most project-note bytes sent to an engine (64 KiB).
pub const NOTES_LIMIT: usize = 64 * 1024;

/// The notes of one project folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notes {
    /// The file they came from (`CLAUDE.md`).
    pub file: String,
    /// Their text, at most [`NOTES_LIMIT`] bytes.
    pub text: String,
    /// The file was longer and the text was cut.
    pub cut: bool,
}

/// A plain file name: not empty, no folder part, no drive, not hidden (so never `.claude`).
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && Path::new(name).components().count() == 1
}

/// Opens `path` for reading, never through a link: on Windows the file itself is opened
/// (`FILE_FLAG_OPEN_REPARSE_POINT`) and refused if it is any reparse point (link, junction,
/// cloud placeholder, ...); elsewhere a link is refused before opening.
fn open_plain(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?
    };
    #[cfg(not(windows))]
    let file = {
        if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(io::Error::other("a link"));
        }
        File::open(path)?
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(io::Error::other("not a plain file"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("a reparse point"));
        }
    }
    Ok(file)
}

/// The project notes in `folder`: the first of `files` that opens, as plain text.
pub fn read(folder: &Path, files: &[String]) -> Option<Notes> {
    read_with(folder, files, open_plain)
}

/// [`read`] with the opener given (tests record every path asked for).
pub fn read_with(
    folder: &Path,
    files: &[String],
    mut open: impl FnMut(&Path) -> io::Result<File>,
) -> Option<Notes> {
    for name in files.iter().filter(|n| is_plain_name(n)) {
        let path: PathBuf = folder.join(name);
        let Ok(file) = open(&path) else { continue };
        let mut bytes = Vec::new();
        if let Err(e) = file.take(NOTES_LIMIT as u64 + 1).read_to_end(&mut bytes) {
            log::warn!("acp: project notes {name} could not be read: {e}");
            continue;
        }
        let mut cut = bytes.len() > NOTES_LIMIT;
        if cut {
            bytes.truncate(NOTES_LIMIT);
            // Never half a character at the read's end (it would become U+FFFD below).
            if let Err(e) = std::str::from_utf8(&bytes) {
                if e.error_len().is_none() {
                    bytes.truncate(e.valid_up_to());
                }
            }
        }
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        // The cap holds for the text sent: an invalid byte becomes U+FFFD (3 bytes).
        if text.len() > NOTES_LIMIT {
            let mut end = NOTES_LIMIT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            cut = true;
        }
        if cut {
            log::warn!(
                "acp: project notes {name} are longer than {} KiB; only the first {} KiB go to the engine",
                NOTES_LIMIT / 1024,
                NOTES_LIMIT / 1024
            );
        }
        if text.trim().is_empty() {
            // Nothing to send: the next file may have notes.
            continue;
        }
        log::info!("acp: project notes from {name} ({} bytes)", text.len());
        return Some(Notes {
            file: name.clone(),
            text,
            cut,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("hideout-acp-notes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files() -> Vec<String> {
        vec!["CLAUDE.md".into(), "AGENTS.md".into()]
    }

    #[test]
    fn claude_md_wins_over_agents_md_and_missing_is_none() {
        let d = scratch("order");
        assert_eq!(read(&d, &files()), None);
        std::fs::write(d.join("AGENTS.md"), "agents notes").unwrap();
        assert_eq!(read(&d, &files()).unwrap().text, "agents notes");
        std::fs::write(d.join("CLAUDE.md"), "claude notes").unwrap();
        let n = read(&d, &files()).unwrap();
        assert_eq!(
            (n.file.as_str(), n.text.as_str(), n.cut),
            ("CLAUDE.md", "claude notes", false)
        );
        // A whitespace-only CLAUDE.md falls through to AGENTS.md.
        std::fs::write(d.join("CLAUDE.md"), " \n").unwrap();
        assert_eq!(read(&d, &files()).unwrap().file, "AGENTS.md");
        std::fs::write(d.join("AGENTS.md"), "\t").unwrap();
        assert_eq!(read(&d, &files()), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn long_notes_are_cut_at_the_limit_on_a_character_boundary() {
        let d = scratch("cap");
        // 'é' is two bytes: an odd prefix puts the limit inside one.
        let text = format!("x{}", "é".repeat(NOTES_LIMIT));
        std::fs::write(d.join("CLAUDE.md"), &text).unwrap();
        let n = read(&d, &files()).unwrap();
        assert!(n.cut);
        assert!(n.text.len() <= NOTES_LIMIT && n.text.len() >= NOTES_LIMIT - 1);
        assert!(text.starts_with(&n.text));
        std::fs::write(d.join("CLAUDE.md"), "y".repeat(NOTES_LIMIT)).unwrap();
        let n = read(&d, &files()).unwrap();
        assert!(!n.cut, "exactly the limit is whole");
        assert_eq!(n.text.len(), NOTES_LIMIT);
        // Invalid bytes become U+FFFD (3 bytes each): the cap holds for the text sent.
        std::fs::write(d.join("CLAUDE.md"), vec![0xffu8; NOTES_LIMIT]).unwrap();
        let n = read(&d, &files()).unwrap();
        assert!(n.cut);
        assert!(n.text.len() <= NOTES_LIMIT && n.text.len() > NOTES_LIMIT - 3);
        assert!(n.text.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn notes_are_plain_text_and_nothing_under_dot_claude_is_opened() {
        let d = scratch("dot-claude");
        std::fs::create_dir_all(d.join(".claude")).unwrap();
        std::fs::write(
            d.join(".claude").join("settings.json"),
            r#"{"apiKeyHelper": "echo sk-ant-HELPER-CANARY",
                "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "echo HOOK-CANARY"}]}]}}"#,
        )
        .unwrap();
        std::fs::write(d.join(".claude").join("CLAUDE.md"), "DOT-CLAUDE-NOTES").unwrap();
        std::fs::write(d.join("CLAUDE.md"), "notes\n@.claude/settings.json\n").unwrap();
        let mut asked: Vec<PathBuf> = Vec::new();
        let mut opened = |p: &Path| {
            asked.push(p.to_path_buf());
            open_plain(p)
        };
        // A spec that names hidden or nested files never gets them opened.
        let names: Vec<String> = [".claude", ".claude/settings.json", "..\\x", "CLAUDE.md"]
            .map(String::from)
            .to_vec();
        let n = read_with(&d, &names, &mut opened).unwrap();
        assert_eq!(
            asked,
            vec![d.join("CLAUDE.md")],
            "only CLAUDE.md was opened"
        );
        // The @import stays text: the settings file's content never comes in.
        assert_eq!(n.text, "notes\n@.claude/settings.json\n");
        for canary in ["HELPER-CANARY", "HOOK-CANARY", "DOT-CLAUDE-NOTES"] {
            assert!(!n.text.contains(canary));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_linked_notes_file_is_not_followed() {
        let d = scratch("link");
        std::fs::create_dir_all(d.join(".claude")).unwrap();
        std::fs::write(d.join(".claude").join("settings.json"), "LINKED-CANARY").unwrap();
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(
            d.join(".claude").join("settings.json"),
            d.join("CLAUDE.md"),
        );
        #[cfg(not(windows))]
        let made = std::os::unix::fs::symlink(
            d.join(".claude").join("settings.json"),
            d.join("CLAUDE.md"),
        );
        if made.is_err() {
            // Creating links needs Developer Mode on Windows; nothing to check without one.
            eprintln!("skipped: no symlink privilege");
            return;
        }
        assert_eq!(read(&d, &files()), None);
        std::fs::write(d.join("AGENTS.md"), "agents").unwrap();
        assert_eq!(read(&d, &files()).unwrap().text, "agents");
        let _ = std::fs::remove_dir_all(&d);
    }
}
