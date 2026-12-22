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
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hideout_acp::forget::{forget, real_path, ForgetError, Scope};

use crate::live::ParentEnv;

/// Why Windows wouldn't remove a file, and so what the user does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Another app has a file in it open.
    InUse,
    Denied,
    ReadOnly,
    /// Anything else: no reason is said.
    Other,
}

impl Why {
    /// The reason in plain words, said after "still on this PC: ".
    pub fn words(self) -> Option<&'static str> {
        match self {
            Why::InUse => Some("a file in it is in use"),
            Why::Denied => Some("Windows denied access"),
            Why::ReadOnly => Some("the drive is read-only"),
            Why::Other => None,
        }
    }

    /// The next step that fits the reason (review 1767 UX must-fix 3).
    pub fn next(self) -> &'static str {
        match self {
            Why::Denied => "Check that its files aren't read-only, then press Try again.",
            Why::ReadOnly => "Make it writable, then press Try again.",
            Why::InUse | Why::Other => "Close it in other apps, then press Try again.",
        }
    }
}

/// The engine's copy, or Hideout's own files of a conversation, or part of them, stayed on
/// this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// Windows wouldn't let it go. Try again. `ours`: Hideout's own files (the transcript,
    /// Undo's copies), not the engine's copy.
    Busy {
        path: PathBuf,
        why: Why,
        removed: Vec<PathBuf>,
        ours: bool,
    },
    /// In a folder Hideout doesn't manage (not the engine's own, or a link out of it). Show
    /// folder.
    NotOurs {
        path: PathBuf,
        removed: Vec<PathBuf>,
        ours: bool,
    },
    /// (#2123 L3e) A copy of the conversation list that can't be edited safely (damaged, a link,
    /// too big) still names the conversation. It is never deleted or rewritten: Show folder.
    ListCopy {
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
            Kept::Busy { path, .. } | Kept::NotOurs { path, .. } | Kept::ListCopy { path, .. } => {
                path
            }
        }
    }

    /// What was removed before it stopped.
    pub fn removed(&self) -> &[PathBuf] {
        match self {
            Kept::Busy { removed, .. }
            | Kept::NotOurs { removed, .. }
            | Kept::ListCopy { removed, .. } => removed,
        }
    }

    pub fn action(&self) -> KeptAction {
        match self {
            Kept::Busy { .. } => KeptAction::TryAgain,
            Kept::NotOurs { .. } | Kept::ListCopy { .. } => KeptAction::ShowFolder,
        }
    }

    /// The line about conversation `title` (shown words already), naming the engine as a
    /// conversation does (`EngineSpec::short`: "Claude"). Part of the copy when something went
    /// before it stopped.
    pub fn words(&self, engine: &str, title: &str) -> String {
        let part = if self.removed().is_empty() {
            ""
        } else {
            "part of "
        };
        match self {
            Kept::Busy { why, ours, .. } => {
                let what = if *ours {
                    "some of its files are".to_string()
                } else {
                    format!("{part}{engine}'s own copy of it is")
                };
                let reason = why.words().map(|w| format!(": {w}")).unwrap_or_default();
                format!(
                    "\"{title}\" is deleted, but {what} still on this PC{reason}. {}",
                    why.next()
                )
            }
            Kept::ListCopy { .. } => format!(
                "\"{title}\" is deleted, but a damaged copy of the conversation list, set aside \
                 earlier, still names it. Hideout never changes it. Press Show folder to check it \
                 and remove it yourself."
            ),
            Kept::NotOurs { ours: true, .. } => format!(
                "\"{title}\" is deleted, but some of its files were kept, because they're in a \
                 folder Hideout doesn't manage and Hideout never deletes there. Press Show folder \
                 to check them and remove them yourself."
            ),
            Kept::NotOurs { .. } => format!(
                "\"{title}\" is deleted, but {part}{engine}'s own copy of it was kept, because \
                 it's in a folder Hideout doesn't manage and Hideout never deletes there. Press \
                 Show folder to check it and remove it yourself."
            ),
        }
    }
}

/// Why Windows wouldn't remove a file.
pub fn plain_reason(e: &std::io::Error) -> Why {
    use std::io::ErrorKind::*;
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_ACCESS_DENIED
    match (e.raw_os_error(), e.kind()) {
        (Some(32 | 33), _) | (_, ResourceBusy) | (_, DirectoryNotEmpty) => Why::InUse,
        (Some(5), _) | (_, PermissionDenied) => Why::Denied,
        (_, ReadOnlyFilesystem) => Why::ReadOnly,
        _ => Why::Other,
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
                ours: false,
            },
            ForgetError::Outside(path) => Kept::NotOurs {
                path,
                removed,
                ours: false,
            },
            ForgetError::Io(path, e) => Kept::Busy {
                path,
                why: plain_reason(&e),
                removed,
                ours: false,
            },
        }
    })
}

/// The most bytes of the hub's confirm question (contract §5.10, v1.38).
pub use hideout_contract::children::ASK_BYTES;
/// Fewer characters than this of a name are never left when the question is made to fit.
const ASK_KEEP: usize = 12;

/// `s` cut to `n` characters, ending in "…" when cut.
fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut c: String = s.chars().take(n.saturating_sub(1)).collect();
    c.push('…');
    c
}

/// The row action's question (plan A3 §4.2 A), made to fit the hub's 240 bytes by shortening
/// the folder's name first, then the title, so the hub never cuts the sentence that says what
/// stays. `title` and `folder` are shown words already (one line, cleaned); `engine` is
/// "Claude".
pub fn ask(title: &str, folder: &str, engine: &str) -> String {
    ask_for(title, folder, engine, false)
}

/// [`ask`] for a conversation that has a chat-only copy (#2123 L3e): the last sentence says the
/// copy stays too.
pub fn ask_with_copy(title: &str, folder: &str, engine: &str) -> String {
    ask_for(title, folder, engine, true)
}

fn ask_for(title: &str, folder: &str, engine: &str, copy: bool) -> String {
    let words = |t: &str, f: &str| {
        if copy {
            format!(
                "Delete \"{t}\" forever? Its messages and {engine}'s own copy of it are removed \
                 from this PC. Its chat-only copy and the files {engine} changed in {f} stay."
            )
        } else {
            format!(
                "Delete \"{t}\" forever? Its messages and {engine}'s own copy of it are removed from \
                 this PC. Files {engine} changed in {f} stay as they are."
            )
        }
    };
    let (mut t, mut f) = (title.chars().count(), folder.chars().count());
    loop {
        let s = words(&cut(title, t), &cut(folder, f));
        if s.len() <= ASK_BYTES {
            return s;
        }
        if f > ASK_KEEP {
            f -= 1;
        } else if t > ASK_KEEP {
            t -= 1;
        } else {
            // Only an engine name far longer than any we ship gets here.
            let mut end = ASK_BYTES - '…'.len_utf8();
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            return format!("{}…", &s[..end]);
        }
    }
}

/// The folders of the conversations that still use an engine's copy (a session, or an engine
/// running): conversation id and folder as picked. The Workbench keeps it current while a
/// cleanup runs; the cleanup reads it just before it removes, off the page's thread (review
/// 1767 S3, S6).
pub type InUse = Arc<Mutex<Vec<(String, PathBuf)>>>;

/// The engine's copy a delete removes ([`engine_copy`]'s arguments).
pub struct EngineCopy {
    /// The engine's `CLAUDE_CONFIG_DIR`.
    pub config_dir: PathBuf,
    /// The conversation's folder as picked.
    pub folder: PathBuf,
    pub session: String,
    /// Who else uses an engine copy; another conversation on the same project folder (asked
    /// by key, [`hideout_acp::forget::same_project`]) keeps it.
    pub in_use: InUse,
    /// This process's variables; None: read them.
    pub parent: Option<ParentEnv>,
}

impl EngineCopy {
    /// Whether a conversation other than `id` uses the same project folder, now.
    fn others(&self, id: &str) -> bool {
        let folders = match self.in_use.lock() {
            Ok(f) => f.clone(),
            Err(p) => p.into_inner().clone(),
        };
        folders.iter().any(|(other, folder)| {
            other != id && hideout_acp::forget::same_project(folder, &self.folder)
        })
    }
}

/// Everything a deleted conversation leaves on this PC, removed once its engine has ended:
/// the engine's copy, the transcript and Undo's copies. Every step is safe to run again, so a
/// cleanup that stopped is simply run again.
pub struct Cleanup {
    pub id: String,
    /// `<data>\transcripts\<id>.jsonl`.
    pub transcript: PathBuf,
    /// `<data>\undo\<id>` (S4's [`crate::undo::Undo::dir`]): Undo's copies of it, removed
    /// with [`crate::undo::Undo::remove_copies`] (its journal was let go already).
    pub undo_dir: PathBuf,
    /// None: the conversation had no session, or no engine folder is known.
    pub engine: Option<EngineCopy>,
    /// (#2123 L3e) The older data folder this one was handed conversations from, if any: the
    /// conversation's transcript, Undo copies and list entry there go too (only when this folder
    /// was migrated from it).
    pub old: Option<PathBuf>,
}

/// The list files in `dir` that can name a conversation: the set-aside copies
/// (`conversations.json.broken-*`) and, with `plain` too, the list and its `.bak`.
fn list_files(dir: &Path, plain: bool) -> Vec<PathBuf> {
    let index = crate::store::INDEX;
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with(&format!("{index}.broken-"))
                || (plain && (n == index || n == format!("{index}.bak")))
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// What taking a conversation out of one list file did.
#[derive(Debug, PartialEq, Eq)]
enum Listed {
    /// The id isn't in it (or nothing was there).
    Clear,
    /// Its entry was taken out, the file written again atomically.
    Rewritten,
    /// The file names the id and can't be edited safely (a link, too big, not a list): left
    /// exactly as it is.
    Names,
}

/// Takes conversation `id`'s entry out of one list file, written atomically. A file that doesn't
/// hold the id as bytes is not touched; one that does and can't be rewritten is `Names`.
fn forget_in_list(file: &Path, id: &str) -> io::Result<Listed> {
    let m = match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Listed::Clear),
        r => r?,
    };
    if hideout_acp::forget::is_link(&m) || !m.is_file() || m.len() > crate::store::RECORD_BYTES {
        // A link or a huge file is not read: it may name the id, and is said to.
        return Ok(Listed::Names);
    }
    let bytes = std::fs::read(file)?;
    if !bytes.windows(id.len()).any(|w| w == id.as_bytes()) {
        return Ok(Listed::Clear);
    }
    let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(Listed::Names);
    };
    let mut changed = false;
    for key in ["conversations", "pending_forget"] {
        if let Some(list) = v.get_mut(key).and_then(|l| l.as_array_mut()) {
            let before = list.len();
            list.retain(|e| e.get("id").and_then(|i| i.as_str()) != Some(id));
            changed |= list.len() != before;
        }
    }
    if !changed {
        // The id is in it somewhere else than an entry: not ours to guess at.
        return Ok(Listed::Names);
    }
    let out =
        serde_json::to_vec_pretty(&v).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = file.with_extension(format!(
        "{}.tmp",
        file.extension().and_then(|e| e.to_str()).unwrap_or("x")
    ));
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(Listed::Rewritten)
}

/// Whether `dir` (`<data>\transcripts` or `<data>\undo`) is a plain folder right inside the
/// data folder `data`, or isn't there: never a link out of it, so nothing a removal under it
/// reaches is outside the data folder (review 1767 S5, as `forget` checks `projects`).
fn plain_inside(dir: &Path, data: &Path) -> bool {
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(_) => false,
        Ok(m) => {
            !hideout_acp::forget::is_link(&m)
                && m.is_dir()
                && real_path(dir).parent() == Some(real_path(data).as_path())
        }
    }
}

/// Runs `c`: Hideout's own files go even when the engine's copy is kept, and what was kept is
/// said (Hideout's own files first: Try again handles both). Files Claude changed in the
/// user's folder are never touched.
pub fn cleanup(c: &Cleanup) -> Result<(), Kept> {
    let engine = match &c.engine {
        Some(e) => {
            let parent = e.parent.clone();
            // `forget` reads only these, and only to refuse a config folder that is the
            // user's own.
            let read = move |n: &str| {
                if !matches!(n, "USERPROFILE" | "APPDATA" | "CLAUDE_CONFIG_DIR") {
                    return None;
                }
                match &parent {
                    Some(p) => p(n),
                    None => std::env::var_os(n),
                }
            };
            let others = e.others(&c.id);
            engine_copy(&e.config_dir, &e.folder, &e.session, others, read).map(|_| ())
        }
        None => Ok(()),
    };
    let busy = |path: &Path, e: io::Error| {
        log::warn!("workbench: {} wasn't removed: {e}", path.display());
        Kept::Busy {
            path: path.to_path_buf(),
            why: plain_reason(&e),
            removed: Vec::new(),
            ours: true,
        }
    };
    for dir in [c.transcript.parent(), c.undo_dir.parent()]
        .into_iter()
        .flatten()
    {
        let Some(data) = dir.parent() else { continue };
        if !plain_inside(dir, data) {
            log::warn!(
                "workbench: {} isn't a plain folder in Hideout's data folder: nothing is \
                 removed there",
                dir.display()
            );
            return Err(Kept::NotOurs {
                path: dir.to_path_buf(),
                removed: Vec::new(),
                ours: true,
            });
        }
    }
    if let Err(e) = std::fs::remove_file(&c.transcript) {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(busy(&c.transcript, e));
        }
    }
    crate::undo::Undo::remove_copies(&c.undo_dir).map_err(|e| busy(&c.undo_dir, e))?;
    // (#2123 L3e) What an older data folder holds of it, and its entry in every list copy, so
    // "removed from this PC" stays true after a conversation was handed over or copied.
    let busy_list = |path: &Path, e: io::Error| busy(path, e);
    let Some(data) = c.transcript.parent().and_then(Path::parent) else {
        return engine;
    };
    let mut named: Option<PathBuf> = None;
    let mut visit = |file: &Path| -> Result<(), Kept> {
        match forget_in_list(file, &c.id).map_err(|e| busy_list(file, e))? {
            Listed::Names => {
                log::warn!(
                    "workbench: {} names a deleted conversation and isn't edited",
                    file.display()
                );
                named.get_or_insert_with(|| file.to_path_buf());
            }
            Listed::Rewritten | Listed::Clear => {}
        }
        Ok(())
    };
    for file in list_files(data, false) {
        visit(&file)?;
    }
    // Only the folder this one was migrated from (the marker is there), and never itself.
    if let Some(old) = c
        .old
        .as_ref()
        .filter(|o| data.join(crate::migrate::MARKER).is_file() && real_path(o) != real_path(data))
        .filter(|o| o.is_dir())
    {
        for sub in [c.transcript.parent(), c.undo_dir.parent()]
            .into_iter()
            .flatten()
            .filter_map(|d| d.file_name())
        {
            let dir = old.join(sub);
            if !plain_inside(&dir, old) {
                return Err(Kept::NotOurs {
                    path: dir,
                    removed: Vec::new(),
                    ours: true,
                });
            }
        }
        let old_transcript = old
            .join(
                c.transcript
                    .parent()
                    .and_then(|d| d.file_name())
                    .unwrap_or_default(),
            )
            .join(c.transcript.file_name().unwrap_or_default());
        if let Err(e) = std::fs::remove_file(&old_transcript) {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(busy(&old_transcript, e));
            }
        }
        let old_undo = old
            .join(
                c.undo_dir
                    .parent()
                    .and_then(|d| d.file_name())
                    .unwrap_or_default(),
            )
            .join(c.undo_dir.file_name().unwrap_or_default());
        crate::undo::Undo::remove_copies(&old_undo).map_err(|e| busy(&old_undo, e))?;
        let index = old.join(crate::store::INDEX);
        let before = std::fs::read(&index).ok();
        for file in list_files(old, true) {
            visit(&file)?;
        }
        // The migration's check compares the old list with the one it copied: the entry that
        // left is not "the old folder is newer".
        if before != std::fs::read(&index).ok() {
            if let Err(e) = crate::migrate::record_old_index(data, old) {
                log::warn!("workbench: the older list's fingerprint wasn't updated: {e}");
            }
        }
    }
    if let Some(path) = named {
        return Err(Kept::ListCopy {
            path,
            removed: Vec::new(),
        });
    }
    engine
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
            kept.words("Claude", "Plan the garden"),
            "\"Plan the garden\" is deleted, but Claude's own copy of it was kept, because \
             it's in a folder Hideout doesn't manage and Hideout never deletes there. Press \
             Show folder to check it and remove it yourself."
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_confirm_question_fits_the_hubs_240_bytes() {
        let short = ask("Create hello.txt with one line.", "fox den", "Claude");
        assert_eq!(
            short,
            "Delete \"Create hello.txt with one line.\" forever? Its messages and Claude's own \
             copy of it are removed from this PC. Files Claude changed in fox den stay as they \
             are."
        );
        // A 60-character title (the list's cut) and a long folder name: the folder gives way.
        let title = format!("{}…", "a".repeat(59));
        let long = ask(&title, &"keyboard-firmware-".repeat(5), "Claude");
        assert!(long.len() <= ASK_BYTES, "{} bytes: {long}", long.len());
        assert!(long.contains(&title), "the title is whole: {long}");
        assert!(long.ends_with(" stay as they are."), "{long}");
        // Wide characters in both: still within, still ending in what stays.
        let wide = ask(&"Grüße".repeat(12), &"日本語のフォルダ".repeat(8), "Claude");
        assert!(wide.len() <= ASK_BYTES, "{} bytes: {wide}", wide.len());
        assert!(wide.ends_with(" stay as they are."), "{wide}");
    }

    #[test]
    fn undos_copies_go_with_a_valid_id_only() {
        let d = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("hideout-workbench-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let id = "0123456789abcdef0123456789abcdef";
        std::fs::create_dir_all(d.join(id).join("1")).unwrap();
        std::fs::write(d.join(id).join("1").join("0.before"), "x").unwrap();
        std::fs::write(d.join("keep.txt"), "x").unwrap();
        let forget = |id: &str| crate::undo::Undo::remove_copies(&d.join(id));
        forget("..").unwrap();
        forget("").unwrap();
        assert!(d.join("keep.txt").exists() && d.join(id).exists());
        forget(id).unwrap();
        assert!(!d.join(id).exists());
        forget(id).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_busy_copy_says_why_its_next_step_and_what_went() {
        let busy = |code: i32, ours: bool| {
            Kept::Busy {
                path: PathBuf::from(r"C:\e\projects\C--w"),
                why: plain_reason(&std::io::Error::from_raw_os_error(code)),
                removed: vec![],
                ours,
            }
            .words("Claude", "Fox den")
        };
        assert_eq!(
            busy(32, false),
            "\"Fox den\" is deleted, but Claude's own copy of it is still on this PC: a file in \
             it is in use. Close it in other apps, then press Try again."
        );
        assert_eq!(
            busy(5, false),
            "\"Fox den\" is deleted, but Claude's own copy of it is still on this PC: Windows \
             denied access. Check that its files aren't read-only, then press Try again."
        );
        assert_eq!(
            plain_reason(&std::io::Error::from(
                std::io::ErrorKind::ReadOnlyFilesystem
            ))
            .next(),
            "Make it writable, then press Try again."
        );
        // No reason worth saying: the sentence ends after "this PC".
        assert_eq!(
            busy(87, false),
            "\"Fox den\" is deleted, but Claude's own copy of it is still on this PC. Close it \
             in other apps, then press Try again."
        );
        // Hideout's own files are never called Claude's copy.
        assert_eq!(
            busy(32, true),
            "\"Fox den\" is deleted, but some of its files are still on this PC: a file in it \
             is in use. Close it in other apps, then press Try again."
        );
        let part = Kept::NotOurs {
            path: PathBuf::from(r"C:\e\projects\C--w\x"),
            removed: vec![PathBuf::from(r"C:\e\projects\C--w\x.jsonl")],
            ours: false,
        };
        let words = part.words("Claude", "Fox den");
        assert!(
            words.starts_with(
                "\"Fox den\" is deleted, but part of Claude's own copy of it was kept, "
            ),
            "{words}"
        );
    }

    /// `<data>\undo` (or `transcripts`) made a junction to a folder outside: nothing there is
    /// removed, and the line offers Show folder (review 1767 S5).
    #[cfg(windows)]
    #[test]
    fn a_linked_undo_or_transcripts_folder_is_never_removed_under() {
        let d = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("hideout-workbench-undolink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let id = "0123456789abcdef0123456789abcdef";
        let (data, outside) = (d.join("data"), d.join("outside"));
        std::fs::create_dir_all(outside.join(id)).unwrap();
        std::fs::write(outside.join(id).join("keep.txt"), "x").unwrap();
        std::fs::write(outside.join(format!("{id}.jsonl")), "x").unwrap();
        std::fs::create_dir_all(data.join("transcripts")).unwrap();
        junction(&data.join("undo"), &outside);
        let job = |data: &Path| Cleanup {
            id: id.into(),
            transcript: data.join("transcripts").join(format!("{id}.jsonl")),
            undo_dir: data.join(crate::undo::FOLDER).join(id),
            engine: None,
            old: None,
        };
        let kept = cleanup(&job(&data)).unwrap_err();
        assert_eq!(kept.action(), KeptAction::ShowFolder);
        assert_eq!(kept.path(), data.join("undo"));
        assert!(outside.join(id).join("keep.txt").exists());
        // The same with `transcripts` as the link.
        let data2 = d.join("data2");
        std::fs::create_dir_all(data2.join("undo")).unwrap();
        junction(&data2.join("transcripts"), &outside);
        let kept = cleanup(&job(&data2)).unwrap_err();
        assert_eq!(kept.path(), data2.join("transcripts"));
        assert!(outside.join(format!("{id}.jsonl")).exists());
        // Plain folders: everything goes.
        let data3 = d.join("data3");
        std::fs::create_dir_all(data3.join("undo").join(id)).unwrap();
        std::fs::create_dir_all(data3.join("transcripts")).unwrap();
        std::fs::write(data3.join("transcripts").join(format!("{id}.jsonl")), "x").unwrap();
        cleanup(&job(&data3)).unwrap();
        assert!(!data3.join("undo").join(id).exists());
        assert!(!data3
            .join("transcripts")
            .join(format!("{id}.jsonl"))
            .exists());
        let _ = std::fs::remove_dir(data.join("undo"));
        let _ = std::fs::remove_dir(data2.join("transcripts"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Makes `link` a junction to `target` (no admin right needed, unlike a symbolic link).
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, OPEN_EXISTING,
        };
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
        std::fs::create_dir(link).unwrap();
        let target = real_path(target);
        let sub: Vec<u16> = format!(r"\??\{}", target.display())
            .encode_utf16()
            .collect();
        let print: Vec<u16> = target.as_os_str().encode_wide().collect();
        let mut names = sub.clone();
        names.push(0);
        names.extend(&print);
        names.push(0);
        let mut buf = Vec::new();
        buf.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        buf.extend(((8 + names.len() * 2) as u16).to_le_bytes());
        buf.extend(0u16.to_le_bytes());
        buf.extend(0u16.to_le_bytes());
        buf.extend(((sub.len() * 2) as u16).to_le_bytes());
        buf.extend((((sub.len() + 1) * 2) as u16).to_le_bytes());
        buf.extend(((print.len() * 2) as u16).to_le_bytes());
        for u in names {
            buf.extend(u.to_le_bytes());
        }
        let wide: Vec<u16> = link.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a handle opened here and closed below; the buffers outlive the calls.
        unsafe {
            let h = CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            );
            assert!(
                h != INVALID_HANDLE_VALUE,
                "{}",
                std::io::Error::last_os_error()
            );
            let mut got = 0u32;
            let ok = DeviceIoControl(
                h,
                FSCTL_SET_REPARSE_POINT,
                buf.as_ptr().cast(),
                buf.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut got,
                std::ptr::null_mut(),
            );
            let err = std::io::Error::last_os_error();
            CloseHandle(h);
            assert!(ok != 0, "junction: {err}");
        }
    }
}
