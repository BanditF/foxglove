//! Deleting a conversation also removes what the engine keeps of it in its own config folder
//! (A0, 2026-12-07: transcripts and auto-memory live under `CLAUDE_CONFIG_DIR\projects\<key>`).
//! The key and every safety rule are the client's ([`hideout_acp::forget`]).
//!
//! The project folder holds every session of that folder (and of every folder whose name
//! makes the same key), and the folder's memory. So the last conversation on a project folder
//! removes the whole folder; while another conversation still uses it, only this
//! conversation's session goes. "Another conversation uses it" is asked by key
//! ([`hideout_acp::forget::same_project`]), and the client checks the folder for other
//! transcripts itself as well.
//!
//! When the engine's copy can't go, the conversation is still deleted and [`Kept`] says why,
//! with the one thing the user can do: Try again (a file in use, access denied: the Workbench
//! keeps the cleanup pending and tries again at its next start too), or Show folder (a folder
//! Hideout doesn't manage: it never deletes there).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use hideout_acp::forget::{forget, ForgetError, Scope};

/// The engine's copy, or part of it, stayed on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// Windows wouldn't let it go: `reason` in plain words. Try again.
    Busy {
        path: PathBuf,
        reason: String,
        removed: Vec<PathBuf>,
    },
    /// In a folder Hideout doesn't manage (not the engine's own, or a link out of it). Show
    /// folder.
    NotOurs {
        path: PathBuf,
        removed: Vec<PathBuf>,
    },
}

/// The one thing the user can do about a [`Kept`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptAction {
    TryAgain,
    /// Opens Explorer on [`Kept::path`].
    ShowFolder,
}

impl KeptAction {
    /// The button's words.
    pub fn label(self) -> &'static str {
        match self {
            KeptAction::TryAgain => "Try again",
            KeptAction::ShowFolder => "Show folder",
        }
    }
}

impl Kept {
    /// The path the copy stayed at (Show folder opens it).
    pub fn path(&self) -> &Path {
        match self {
            Kept::Busy { path, .. } | Kept::NotOurs { path, .. } => path,
        }
    }

    /// What was removed before it stopped.
    pub fn removed(&self) -> &[PathBuf] {
        match self {
            Kept::Busy { removed, .. } | Kept::NotOurs { removed, .. } => removed,
        }
    }

    pub fn action(&self) -> KeptAction {
        match self {
            Kept::Busy { .. } => KeptAction::TryAgain,
            Kept::NotOurs { .. } => KeptAction::ShowFolder,
        }
    }

    /// The words, naming the engine as a conversation does (`EngineSpec::short`: "Claude").
    /// Part of the copy when something went before it stopped.
    pub fn words(&self, engine: &str) -> String {
        let part = if self.removed().is_empty() {
            ""
        } else {
            "part of "
        };
        match self {
            Kept::Busy { reason, .. } => format!(
                "The conversation is deleted, but {part}{engine}'s own copy of it is still on \
                 this PC: {reason}. Press Try again."
            ),
            Kept::NotOurs { .. } => format!(
                "The conversation is deleted, but {part}{engine}'s own copy of it was kept, \
                 because it's in a folder Hideout doesn't manage and Hideout never deletes \
                 there. Press Show folder to check it and remove it yourself."
            ),
        }
    }
}

/// Why Windows wouldn't remove a file, in plain words.
pub fn plain_reason(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_ACCESS_DENIED
    match (e.raw_os_error(), e.kind()) {
        (Some(32 | 33), _) | (_, ResourceBusy) => "a file in it is in use".into(),
        (Some(5), _) | (_, PermissionDenied) => "Windows denied access".into(),
        (_, DirectoryNotEmpty) => "a file in it is in use".into(),
        (_, ReadOnlyFilesystem) => "the drive is read-only".into(),
        _ => "Windows couldn't remove it".into(),
    }
}

/// Removes the engine's copy of a conversation: session `session` in folder `folder`, with
/// config folder `config_dir` (the engine's `CLAUDE_CONFIG_DIR`). `others_in_project`: another
/// conversation still uses the same project folder (asked with
/// [`hideout_acp::forget::same_project`], not by path). `parent` reads this process's
/// variables. Returns what was removed.
pub fn engine_copy(
    config_dir: &Path,
    folder: &Path,
    session: &str,
    others_in_project: bool,
    parent: impl Fn(&str) -> Option<OsString>,
) -> Result<Vec<PathBuf>, Kept> {
    let scope = if others_in_project {
        Scope::Session(session)
    } else {
        Scope::Folder { session }
    };
    forget(config_dir, folder, scope, parent).map_err(|s| {
        log::warn!("workbench: the engine's copy was not (all) removed: {s}");
        let removed = s.removed;
        match s.error {
            ForgetError::NotEngineFolder => Kept::NotOurs {
                path: config_dir.to_path_buf(),
                removed,
            },
            ForgetError::Outside(path) => Kept::NotOurs { path, removed },
            ForgetError::Io(path, e) => Kept::Busy {
                path,
                reason: plain_reason(&e),
                removed,
            },
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_acp::forget::{project_key, real_path, same_project};

    const ID: &str = "11e81f40-b87c-4e44-a0f0-26a6c530f91c";
    const OTHER: &str = "22e81f40-b87c-4e44-a0f0-26a6c530f91c";

    #[test]
    fn the_last_conversation_on_a_project_folder_takes_it() {
        // Next to the test binary, inside the target folder.
        let d = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("hideout-workbench-delete")
            .join(std::process::id().to_string());
        let _ = std::fs::remove_dir_all(&d);
        let (config, work, twin) = (d.join("engine"), d.join("fox den"), d.join("fox-den"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&twin).unwrap();
        let key = project_key(&real_path(&work).to_string_lossy());
        let dir = config.join("projects").join(key);
        std::fs::create_dir_all(dir.join("memory")).unwrap();
        std::fs::write(dir.join(format!("{ID}.jsonl")), "{}").unwrap();
        std::fs::write(dir.join(format!("{OTHER}.jsonl")), "{}").unwrap();
        let none = |_: &str| None;
        let real_dir = real_path(&dir);
        // `fox-den`'s conversation (OTHER) shares the project folder: asked by key.
        assert!(same_project(&work, &twin));
        let gone = engine_copy(&config, &work, ID, true, none).unwrap();
        assert_eq!(gone.len(), 1);
        assert!(
            dir.join("memory").exists(),
            "the other conversation keeps it"
        );
        // Told wrongly that none uses it: the client still sees OTHER's transcript.
        std::fs::write(dir.join(format!("{ID}.jsonl")), "{}").unwrap();
        let gone = engine_copy(&config, &work, ID, false, none).unwrap();
        assert_eq!(gone.len(), 1);
        assert!(dir.join(format!("{OTHER}.jsonl")).exists());
        let gone = engine_copy(&config, &twin, OTHER, false, none).unwrap();
        assert_eq!(gone, vec![real_dir]);
        assert!(!dir.exists());

        let kept = engine_copy(Path::new("relative"), &work, ID, false, none).unwrap_err();
        assert_eq!(kept.action(), KeptAction::ShowFolder);
        assert_eq!(kept.path(), Path::new("relative"));
        assert_eq!(
            kept.words("Claude"),
            "The conversation is deleted, but Claude's own copy of it was kept, because it's \
             in a folder Hideout doesn't manage and Hideout never deletes there. Press Show \
             folder to check it and remove it yourself."
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_busy_copy_says_why_in_plain_words_and_what_went() {
        let busy = Kept::Busy {
            path: PathBuf::from(r"C:\e\projects\C--w"),
            reason: plain_reason(&std::io::Error::from_raw_os_error(32)),
            removed: vec![],
        };
        assert_eq!(busy.action().label(), "Try again");
        assert_eq!(
            busy.words("Claude"),
            "The conversation is deleted, but Claude's own copy of it is still on this PC: a \
             file in it is in use. Press Try again."
        );
        assert_eq!(
            plain_reason(&std::io::Error::from_raw_os_error(5)),
            "Windows denied access"
        );
        let part = Kept::NotOurs {
            path: PathBuf::from(r"C:\e\projects\C--w\x"),
            removed: vec![PathBuf::from(r"C:\e\projects\C--w\x.jsonl")],
        };
        let words = part.words("Claude");
        assert!(
            words.starts_with(
                "The conversation is deleted, but part of Claude's own copy of it was kept, "
            ),
            "{words}"
        );
    }
}
