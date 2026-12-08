//! Deleting a conversation also removes what the engine keeps of it in its own config folder
//! (A0, 2026-12-07: transcripts and auto-memory live under `CLAUDE_CONFIG_DIR\projects\<key>`).
//! The key and every safety rule are the client's ([`hideout_acp::forget`]).
//!
//! The project folder holds every session of that folder, and the folder's memory. So the last
//! conversation on a folder removes the whole project folder; while another conversation still
//! works in the same folder, only this conversation's session goes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use hideout_acp::forget::{forget, ForgetError, Scope};

/// What a delete removed on the engine's side, or the words that say what to do next.
pub type Deleted = Result<Vec<PathBuf>, String>;

/// Removes the engine's copy of a conversation: session `session` in folder `folder`, with
/// config folder `config_dir` (the engine's `CLAUDE_CONFIG_DIR`). `others_in_folder`: another
/// conversation still works in `folder`. `parent` reads this process's variables.
pub fn engine_copy(
    engine: &str,
    config_dir: &Path,
    folder: &Path,
    session: &str,
    others_in_folder: bool,
    parent: impl Fn(&str) -> Option<OsString>,
) -> Deleted {
    let scope = if others_in_folder {
        Scope::Session(session)
    } else {
        Scope::Folder { session }
    };
    forget(config_dir, folder, scope, parent).map_err(|e| {
        log::warn!("workbench: the engine's copy was not removed: {e}");
        let what = match e {
            ForgetError::NotEngineFolder | ForgetError::Outside(_) => {
                "it isn't in the engine's own folder".to_string()
            }
            ForgetError::Io(_, e) => hideout_acp::visible::one_line(&e.to_string()),
        };
        format!(
            "The conversation is deleted, but {engine}'s own copy of it was left in place \
             because {what}. Ask On-call to clear it."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hideout_acp::forget::{project_key, real_path};

    #[test]
    fn the_last_conversation_on_a_folder_takes_its_project_folder() {
        // Next to the test binary, inside the target folder.
        let d = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("hideout-workbench-delete")
            .join(std::process::id().to_string());
        let _ = std::fs::remove_dir_all(&d);
        let (config, work) = (d.join("engine"), d.join("work"));
        std::fs::create_dir_all(&work).unwrap();
        let key = project_key(&real_path(&work).to_string_lossy());
        let dir = config.join("projects").join(key);
        let id = "11e81f40-b87c-4e44-a0f0-26a6c530f91c";
        std::fs::create_dir_all(dir.join("memory")).unwrap();
        std::fs::write(dir.join(format!("{id}.jsonl")), "{}").unwrap();
        std::fs::write(dir.join("other-session.jsonl"), "{}").unwrap();
        let none = |_: &str| None;
        let real_dir = real_path(&dir);
        let gone = engine_copy("Claude Agent", &config, &work, id, true, none).unwrap();
        assert_eq!(gone.len(), 1);
        assert!(
            dir.join("memory").exists(),
            "another conversation keeps the folder"
        );
        let gone = engine_copy("Claude Agent", &config, &work, id, false, none).unwrap();
        assert_eq!(gone, vec![real_dir]);
        assert!(!dir.exists());
        let words = engine_copy(
            "Claude Agent",
            Path::new("relative"),
            &work,
            id,
            false,
            none,
        )
        .unwrap_err();
        assert!(words.ends_with("Ask On-call to clear it."), "{words}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
