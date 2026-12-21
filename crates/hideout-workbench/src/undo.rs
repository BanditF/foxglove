//! Undo and Redo of Claude's file edits (plan A3 §2.3, slice S4). The engine offers nothing a
//! client can restore files with (§2.3, verified in the adapter's source), so Hideout keeps its
//! own copy of each file before Claude changes it, a mark of the file as Claude left it, and a
//! journal of both, per conversation:
//!
//! - `<data>\undo\<id>\journal.jsonl`, one JSON object a line, append-only, synced;
//! - `<data>\undo\<id>\<seq>.before`, the file as it was (none for a file that wasn't there);
//! - `<data>\undo\<id>\<seq>.after`, the file as Claude left it, kept at Undo for Redo.
//!
//! **Which path covers what** (the open risk of §6: does the engine write before it asks?):
//!
//! | When the copy is taken | Covers | Guaranteed? |
//! |---|---|---|
//! | The card arrives ([`Source::Card`]), Manual mode | Every edit Claude asks about | Yes: the engine waits for the answer, and the answer can only go out after the app handled the card, which takes the copy first. A copy already taken for the step stands if the file is still as copied; else it is taken again. |
//! | The first `pending` or `in_progress` report of an edit ([`Source::Pending`]), Accept edits and Auto (and Manual's announcement before the card) | Edits that raise no card | No: it races the write. When the file already reads as written, the copy is made from the report's diff instead, but never from an `oldText` null (the adapter sends that for an overwrite too) nor from a step with several diffs on the file: then no copy is taken and the step's end decides. At the end, a copy that equals the file as written is dropped: it was taken too late, or nothing changed. |
//! | The step ends with no copy ([`Source::Diff`]) | A write with no `pending` report | From the final diff only, and only when exactly one diff names the file: a new file (`oldText` null; the final diff of an overwrite carries the old text) when the file is exactly `newText`; a whole-file `oldText`; a fragment when `newText` occurs exactly once. |
//!
//! Not covered: what commands change, edits that raise no card and send no diff, files past
//! [`FILE_CAP`], and files outside the conversation's folder or behind a link (no copy is
//! taken there, and Undo never writes there).
//!
//! **Undo** restores every file of a step only when each still reads as Claude left it (its
//! SHA-256 equals the mark); a file Claude created is removed under the same check. **Redo**
//! writes the copy kept at Undo, under the mirror check. Both write by replacing the file in one
//! move (a temporary file beside it, then `MoveFileExW` with write-through), so a hard link is
//! never written through and a crash never leaves half a file. Every source is read and checked
//! before the first write; when a later file can't be written, the files already written are
//! put back as they were. The file's folder is held open while it is written (no delete share,
//! so neither it nor a folder above it can be renamed or swapped for a link meanwhile), and its
//! final path is checked to be inside the conversation's folder. Both are refused while a reply
//! runs (the app checks that); each refusal says what to do next.
//!
//! **Telling Claude** (Hub decision Q4): the next message starts with one plain note, once
//! ([`Journal::note`], [`Journal::noted`]); an Undo and its Redo before the next message cancel.
//!
//! **Size.** One file's copy is at most [`FILE_CAP`]; a conversation's copies at most
//! [`CONVERSATION_CAP`], and all conversations' at most [`STORE_CAP`] ([`Undo::trim`]); the
//! oldest steps' copies are dropped first to make room, and such a step says so. [`Undo::forget`]
//! removes a conversation's copies (delete forever, S5).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use hideout_acp::model::{Diff, Item, Thread, ToolCall, ToolStatus};
use hideout_acp::visible;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The largest file Hideout keeps a copy of (and marks): 16 MiB.
pub const FILE_CAP: u64 = 16 << 20;
/// The most a conversation's copies take: 128 MiB. Past it the oldest go first.
pub const CONVERSATION_CAP: u64 = 128 << 20;
/// The most all conversations' copies take: 512 MiB. Past it the oldest go first.
pub const STORE_CAP: u64 = 512 << 20;
/// The journal's file name in a conversation's undo folder.
pub const JOURNAL: &str = "journal.jsonl";
/// The undo folder's name in the Workbench's data folder.
pub const FOLDER: &str = "undo";

/// How big copies may get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub file: u64,
    pub conversation: u64,
    pub store: u64,
}

impl Default for Caps {
    fn default() -> Caps {
        Caps {
            file: FILE_CAP,
            conversation: CONVERSATION_CAP,
            store: STORE_CAP,
        }
    }
}

/// When a copy was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The card asked, before the answer could go out (guaranteed before the write).
    Card,
    /// The step was announced (`pending`/`in_progress`); races the write.
    Pending,
    /// Made from the step's diff.
    Diff,
}

/// A file's state: not there, or there with these bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Absent,
    File { sha256: String, size: u64 },
}

impl State {
    pub fn of(bytes: Option<&[u8]>) -> State {
        match bytes {
            None => State::Absent,
            Some(b) => State::File {
                sha256: sha256(b),
                size: b.len() as u64,
            },
        }
    }

    fn size(&self) -> u64 {
        match self {
            State::Absent => 0,
            State::File { size, .. } => *size,
        }
    }
}

fn sha256(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// A copy of one file of a step as the file check (#2117) needs it: no journal, no disk read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub path: PathBuf,
    pub before: State,
    /// Where the bytes of the copy are (`before` is `State::File`); nothing is there for a
    /// file that was not there.
    pub file: PathBuf,
}

/// One file of one step.
#[derive(Clone, Debug)]
struct Copy {
    seq: u64,
    tool: String,
    path: PathBuf,
    before: State,
    source: Source,
    /// The file as Claude left it, once the step completed.
    after: Option<State>,
    /// `<seq>.after` is on disk (kept at Undo).
    after_kept: bool,
    dropped: bool,
    /// Dropped to make room for newer copies.
    evicted: bool,
}

impl Copy {
    fn stored(&self) -> u64 {
        let after = match (&self.after, self.after_kept) {
            (Some(a), true) => a.size(),
            _ => 0,
        };
        self.before.size() + after
    }
}

/// Why Windows wouldn't write a file, for the line's next step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Another app has it open.
    Busy,
    /// Windows denied access.
    Denied,
    /// The drive is full.
    Full,
    /// The drive is read-only.
    ReadOnly,
    /// No reason Windows gave that fits words.
    Other,
}

/// Why an Undo or Redo was refused, for the step's line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The file changed since (Claude's edit, or the Undo); Show file opens it.
    Drift { redo: bool, path: PathBuf },
    /// The file is gone.
    Gone { redo: bool, path: PathBuf },
    /// A reply runs in this conversation.
    Running { redo: bool },
    /// Windows wouldn't write this file; the files written before it were put back.
    WriteFailed {
        redo: bool,
        path: PathBuf,
        reason: Reason,
    },
    /// Hideout's own copy is missing or isn't what was kept.
    CopyLost { redo: bool },
    /// Show file couldn't open Explorer (after a Drift of `path`).
    RevealFailed { redo: bool, path: PathBuf },
}

/// Why a step has no Undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// No reason Hideout can name (a link, a file it couldn't read, a write before the copy).
    Unknown,
    /// The file is outside the conversation's folder, named here.
    Outside { folder: String },
    /// The file is past [`FILE_CAP`].
    TooBig,
    /// The copy was dropped to make room for newer ones.
    Dropped,
}

/// What a step's line shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepState {
    /// Undo is there.
    Ready,
    /// Undone; `created`: every file was new, so it was removed. `redo`: the edit was kept for
    /// Redo.
    Undone { created: bool, redo: bool },
    /// Redone: the edit is back, Undo is there.
    Redone,
    /// No copy: no button, a quiet line saying why.
    NoCopy(Why),
}

/// A step's Undo row, as the page draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepView {
    pub state: StepState,
    /// The step's files, shown: "hello.txt", "a.txt and b.txt", "a.txt and 2 more files".
    pub name: String,
    /// How many files the step has (the words' verbs follow it).
    pub files: usize,
    /// The refusal of the last press, if it was refused.
    pub refusal: Option<Refusal>,
}

/// The step lines' words (plan A3 §4.2 J, UX review of PR 1766). `engine` is "Claude".
pub mod words {
    use super::Reason;

    pub const UNDO: &str = "Undo";
    pub const REDO: &str = "Redo";
    pub const SHOW: &str = "Show file";

    fn press(redo: bool) -> &'static str {
        if redo {
            REDO
        } else {
            UNDO
        }
    }

    /// `files`: how many files `name` names.
    pub fn undone(name: &str, engine: &str, files: usize) -> String {
        if files > 1 {
            format!("Undone. {name} are back to how they were before {engine}'s edit.")
        } else {
            format!("Undone. {name} is back to how it was before {engine}'s edit.")
        }
    }

    pub fn undone_created(name: &str, engine: &str, files: usize) -> String {
        if files > 1 {
            format!("Undone. {name} are removed; {engine} had created them.")
        } else {
            format!("Undone. {name} is removed; {engine} had created it.")
        }
    }

    /// Added to the Undone line when Claude's version couldn't be kept.
    pub fn no_redo(engine: &str) -> String {
        format!(" Redo isn't available: there was no room to keep {engine}'s version.")
    }

    pub fn redone(name: &str, engine: &str) -> String {
        format!("{engine}'s edit to {name} is back.")
    }

    /// `name`: the file that changed.
    pub fn drift(name: &str, engine: &str, redo: bool) -> String {
        if redo {
            format!(
                "{name} changed after the Undo, so Redo can't bring {engine}'s edit back safely. \
                 Press Show file to check it, then change it by hand."
            )
        } else {
            format!(
                "{name} changed after {engine}'s edit, so Undo can't restore it safely. Press \
                 Show file to check it, then change it by hand."
            )
        }
    }

    /// `file`: the file that is gone; `files`: how many the step has.
    pub fn gone(file: &str, engine: &str, redo: bool, files: usize) -> String {
        if redo {
            format!(
                "{file} is gone, so Redo can't bring {engine}'s edit back. Ask {engine} to make \
                 the edit again."
            )
        } else if files > 1 {
            format!(
                "{file} is gone, so Undo can't restore this edit. Ask {engine} to make {file} \
                 again if you need it."
            )
        } else {
            format!(
                "{file} is gone, so there's nothing to undo. Ask {engine} to make it again if you \
                 need it."
            )
        }
    }

    pub fn running(engine: &str, redo: bool) -> String {
        format!(
            "{engine} is still working. Press Stop or wait for the reply to end, then press {}.",
            press(redo)
        )
    }

    pub fn no_copy(name: &str, engine: &str) -> String {
        format!(
            "Hideout didn't keep a copy of {name} before this edit, so it can't undo it. Ask \
             {engine} to change it back."
        )
    }

    pub fn outside(name: &str, folder: &str, engine: &str) -> String {
        format!(
            "{name} is outside {folder}, so Hideout didn't keep a copy and can't undo this edit. \
             Ask {engine} to change it back."
        )
    }

    pub fn too_big(name: &str, engine: &str) -> String {
        format!(
            "{name} is too big for Hideout to keep a copy, so it can't undo this edit. Ask \
             {engine} to change it back."
        )
    }

    pub fn dropped(name: &str, engine: &str) -> String {
        format!(
            "Hideout no longer has its copy of {name} from before this edit; newer edits needed \
             the room. Ask {engine} to change it back."
        )
    }

    /// Hideout's own copy is missing or damaged.
    pub fn copy_lost(name: &str, engine: &str, redo: bool) -> String {
        if redo {
            format!(
                "Hideout no longer has {engine}'s version of {name}, so Redo can't bring it \
                 back. Ask {engine} to make the edit again."
            )
        } else {
            format!(
                "Hideout no longer has its copy of {name} from before this edit. Ask {engine} \
                 to change it back."
            )
        }
    }

    /// `path`: where the file is, in full.
    pub fn reveal_failed(path: &str) -> String {
        format!("Hideout couldn't open Explorer. The file is at {path}.")
    }

    pub fn write_failed(name: &str, reason: Reason, redo: bool) -> String {
        let p = press(redo);
        match reason {
            Reason::Busy => format!(
                "Couldn't write {name}: another app has it open. Close it in other apps, then \
                 press {p} again."
            ),
            Reason::Denied => format!(
                "Couldn't write {name}: Windows denied access. Check that the file isn't \
                 read-only, then press {p} again."
            ),
            Reason::Full => format!(
                "Couldn't write {name}: the drive is full. Free some space on it, then press {p} \
                 again."
            ),
            Reason::ReadOnly => format!(
                "Couldn't write {name}: the drive is read-only. Make it writable, then press {p} \
                 again."
            ),
            Reason::Other => {
                format!("Couldn't write {name}. Close it in other apps, then press {p} again.")
            }
        }
    }
}

/// Why Windows wouldn't write or read a file.
pub fn plain_reason(e: &io::Error) -> Reason {
    use io::ErrorKind::*;
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_ACCESS_DENIED, ERROR_HANDLE_DISK_FULL,
    // ERROR_DISK_FULL, ERROR_WRITE_PROTECT
    match (e.raw_os_error(), e.kind()) {
        (Some(32 | 33), _) | (_, ResourceBusy) => Reason::Busy,
        (Some(5), _) | (_, PermissionDenied) => Reason::Denied,
        (Some(39 | 112), _) | (_, StorageFull) => Reason::Full,
        (Some(19), _) | (_, ReadOnlyFilesystem) => Reason::ReadOnly,
        _ => Reason::Other,
    }
}

/// A file read for a copy or a check.
pub(crate) enum Fetched {
    Absent,
    Bytes(Vec<u8>),
    /// Bigger than the cap.
    TooBig,
    /// A folder, or something else that isn't a file.
    NotFile,
    /// A symbolic link or junction.
    Link,
    Failed(io::Error),
}

/// A symbolic link or junction (a name-surrogate reparse point; a cloud file's placeholder,
/// OneDrive's, is not one).
fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

pub(crate) fn read_file(path: &Path, cap: u64) -> Fetched {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Fetched::Absent,
        Err(e) => return Fetched::Failed(e),
    };
    if is_link(&meta) {
        return Fetched::Link;
    }
    if !meta.is_file() {
        return Fetched::NotFile;
    }
    if meta.len() > cap {
        return Fetched::TooBig;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    let read = File::open(path).and_then(|f| f.take(cap + 1).read_to_end(&mut buf));
    match read {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Fetched::Absent,
        Err(e) => Fetched::Failed(e),
        Ok(_) if buf.len() as u64 > cap => Fetched::TooBig,
        Ok(_) => Fetched::Bytes(buf),
    }
}

/// Why a path is not one Hideout copies or writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsafe {
    /// Relative, with `..`, or outside the conversation's folder.
    Outside,
    /// A link or junction on the way, below the folder.
    Link,
    /// The folder can't be read (gone).
    NoFolder,
}

pub(crate) fn lower(p: &Path) -> Vec<String> {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// Whether `path` is a plain place inside `folder`: absolute, no `.` or `..`, and every part of
/// it that exists, from the file up to the folder, is no link and resolves inside the folder
/// (case ignored, as on Windows). The folder itself may be reached through a link.
pub fn inside(folder: &Path, path: &Path) -> Result<(), Unsafe> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(Unsafe::Outside);
    }
    let root = fs::canonicalize(folder).map_err(|_| Unsafe::NoFolder)?;
    let root = lower(&root);
    let mut p = path;
    loop {
        match fs::symlink_metadata(p) {
            Ok(meta) => {
                // The folder as picked may itself be a link; nothing below it may.
                if same_path(p, folder) {
                    return Ok(());
                }
                if is_link(&meta) {
                    return Err(Unsafe::Link);
                }
                let real = fs::canonicalize(p).map_err(|_| Unsafe::Outside)?;
                let real = lower(&real);
                if real == root {
                    return Ok(());
                }
                if !real.starts_with(&root) {
                    return Err(Unsafe::Outside);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(Unsafe::Outside),
        }
        p = p.parent().ok_or(Unsafe::Outside)?;
    }
}

/// `path`'s folder, held open until the returned handle drops: without the delete share, so
/// neither it nor a folder above it (Windows refuses to rename a folder with an open handle
/// below it) can be renamed or swapped for a link meanwhile. Refused unless its final path is
/// inside `root`, the conversation's folder, and it is a plain folder.
#[cfg(windows)]
fn pin(root: &Path, path: &Path) -> io::Result<File> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_NAME_NORMALIZED, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let outside = || io::Error::new(io::ErrorKind::PermissionDenied, "outside the folder");
    let dir = path.parent().ok_or_else(outside)?;
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    let meta = f.metadata()?;
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: the handle is open for the call; the buffer's length is passed with it.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                f.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED,
            )
        } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buf.len() {
            buf.truncate(n);
            break;
        }
        buf = vec![0u16; n + 1];
    }
    let real = lower(&PathBuf::from(OsString::from_wide(&buf)));
    let root = lower(&fs::canonicalize(root)?);
    // Opened without following a link: a link below the folder is refused; the folder as
    // picked may itself be one.
    let plain = meta.is_dir() && !is_link(&meta);
    if !real.starts_with(&root) || !(plain || is_link(&meta) && real == root) {
        return Err(outside());
    }
    Ok(f)
}

#[cfg(not(windows))]
fn pin(root: &Path, path: &Path) -> io::Result<()> {
    inside(root, path)
        .map_err(|u| io::Error::new(io::ErrorKind::PermissionDenied, format!("{u:?}")))
}

/// Writes `bytes` to `path` (inside `root`) by replacing it in one move: a new file beside it,
/// synced, then moved over it with write-through, while its folder is pinned ([`pin`]). A hard
/// link is replaced, never written through.
fn put_file(root: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let _pinned = pin(root, path)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    // One name per file, so a leftover of a crash is cleared by the next write.
    let tmp = path.with_file_name(format!(".{}.hideout-undo", name.to_string_lossy()));
    hideout_acl::write_temp_then(
        &tmp,
        |f| f.write_all(bytes),
        |tmp| crate::store::replace_file(tmp, path),
    )
}

/// Removes `path` (inside `root`) while its folder is pinned; gone already is fine.
fn remove_pinned(root: &Path, path: &Path) -> io::Result<()> {
    let _pinned = pin(root, path)?;
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// `path` as `bytes` (None: removed), inside `root`.
fn put_or_remove(root: &Path, path: &Path, bytes: Option<&[u8]>) -> io::Result<()> {
    match bytes {
        Some(b) => put_file(root, path, b),
        None => remove_pinned(root, path),
    }
}

/// A copy file in the undo folder: whatever sits at the name (a planted link too) goes first,
/// then a new file.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a folder has the copy's name",
            ))
        }
        Ok(_) => fs::remove_file(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// `text` with `\n` written as `\r\n`, when the file uses those and the diff doesn't.
pub(crate) fn crlf(text: &str, file: &str) -> Option<String> {
    (file.contains("\r\n") && !text.contains('\r') && text.contains('\n'))
        .then(|| text.replace('\n', "\r\n"))
}

/// The file before a step, from its diff and the file as written (`current`): Some(None) for
/// a file that wasn't there, Some(Some(bytes)), or None when the diff can't say.
fn from_diff(d: &Diff, current: &[u8]) -> Option<Option<Vec<u8>>> {
    let cur = std::str::from_utf8(current).ok()?;
    let new = &d.new_text;
    let Some(old) = &d.old_text else {
        // A new file: only when the file is exactly what Claude wrote.
        let same = cur == new || crlf(new, cur).is_some_and(|n| n == cur);
        return same.then_some(None);
    };
    if cur == new {
        return Some(Some(old.clone().into_bytes()));
    }
    let (new, old) = match crlf(new, cur) {
        Some(n) => (n, crlf(old, cur).unwrap_or_else(|| old.clone())),
        None => (new.clone(), old.clone()),
    };
    if cur == new {
        return Some(Some(old.into_bytes()));
    }
    // A fragment: reversed only when it occurs exactly once.
    if new.is_empty() || cur.matches(new.as_str()).count() != 1 {
        return None;
    }
    Some(Some(cur.replacen(new.as_str(), &old, 1).into_bytes()))
}

/// Whether the file already reads as the diff wrote it (an announcement that came too late).
fn written_already(d: &Diff, current: &[u8]) -> bool {
    let Ok(cur) = std::str::from_utf8(current) else {
        return false;
    };
    let has = |t: &str| cur.contains(t) || crlf(t, cur).is_some_and(|x| cur.contains(&x));
    match &d.old_text {
        None => cur == d.new_text || crlf(&d.new_text, cur).is_some_and(|n| n == cur),
        Some(old) => !old.is_empty() && old != &d.new_text && !has(old) && has(&d.new_text),
    }
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    lower(a) == lower(b)
}

/// The diffs of `tool` that name `path`.
pub(crate) fn diffs_for<'a>(tool: &'a ToolCall, path: &Path) -> Vec<&'a Diff> {
    tool.diffs
        .iter()
        .filter(|d| same_path(Path::new(&d.path), path))
        .collect()
}

/// `tool`'s diff of `path`, only when exactly one names it: the final diff of an edit that
/// changed several places is one diff per place, with context, and isn't reversed.
fn diff_for<'a>(tool: &'a ToolCall, path: &Path) -> Option<&'a Diff> {
    match diffs_for(tool, path)[..] {
        [d] => Some(d),
        _ => None,
    }
}

/// The step's files as words: "hello.txt", "a.txt and b.txt", "a.txt and 2 more files".
pub fn names(paths: &[PathBuf]) -> String {
    let name = |p: &PathBuf| {
        let s = p.to_string_lossy();
        let last = s
            .rsplit(['\\', '/'])
            .find(|n| !n.is_empty())
            .unwrap_or(&s)
            .to_string();
        visible::cut(&visible::one_line(&last), 120)
    };
    match paths {
        [] => "the file".into(),
        [a] => name(a),
        [a, b] => format!("{} and {}", name(a), name(b)),
        [a, rest @ ..] => format!("{} and {} more files", name(a), rest.len()),
    }
}

/// An Undo or Redo not yet told to Claude.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Untold {
    redo: bool,
    paths: Vec<PathBuf>,
}

/// One conversation's journal.
pub struct Journal {
    dir: PathBuf,
    folder: PathBuf,
    caps: Caps,
    copies: Vec<Copy>,
    undone: HashSet<String>,
    redone: HashSet<String>,
    untold: BTreeMap<String, Untold>,
    next: u64,
    /// Copy files were written since [`Undo::trim`] last looked.
    grew: bool,
    /// Files whose announcement came after the write with a diff that can't say what was
    /// there (by step, path lowercased): the step's end doesn't trust `oldText` null either.
    unsure: HashSet<(String, Vec<String>)>,
}

impl Journal {
    /// The journal in `dir` for a conversation in `folder`, read back (a torn last line is
    /// skipped). An empty one when there is none yet.
    pub fn open(dir: &Path, folder: &Path, caps: Caps) -> Journal {
        let mut j = Journal {
            dir: dir.to_path_buf(),
            folder: folder.to_path_buf(),
            caps,
            copies: Vec::new(),
            undone: HashSet::new(),
            redone: HashSet::new(),
            untold: BTreeMap::new(),
            next: 0,
            grew: false,
            unsure: HashSet::new(),
        };
        // Line by line as bytes: a line a crash cut (even inside a character) is skipped, and
        // only that line.
        if let Ok(bytes) = fs::read(dir.join(JOURNAL)) {
            for l in bytes.split(|b| *b == b'\n') {
                if let Ok(v) = serde_json::from_slice::<Value>(l) {
                    j.apply(&v);
                }
            }
        }
        j
    }

    fn apply(&mut self, v: &Value) {
        let seq = v["seq"].as_u64();
        let at = |j: &Journal| seq.and_then(|s| j.copies.iter().position(|c| c.seq == s));
        match v["kind"].as_str().unwrap_or_default() {
            "copy" => {
                let (Some(seq), Some(tool), Some(path)) =
                    (seq, v["tool"].as_str(), v["path"].as_str())
                else {
                    return;
                };
                let (Ok(before), Ok(source)) = (
                    serde_json::from_value::<State>(v["before"].clone()),
                    serde_json::from_value::<Source>(v["source"].clone()),
                ) else {
                    return;
                };
                self.next = self.next.max(seq + 1);
                self.copies.push(Copy {
                    seq,
                    tool: tool.into(),
                    path: path.into(),
                    before,
                    source,
                    after: None,
                    after_kept: false,
                    dropped: false,
                    evicted: false,
                });
            }
            "after" => {
                if let (Some(i), Ok(a)) = (
                    at(self),
                    serde_json::from_value::<State>(v["after"].clone()),
                ) {
                    self.copies[i].after = Some(a);
                }
            }
            "dropped" => {
                if let Some(i) = at(self) {
                    self.copies[i].dropped = true;
                    self.copies[i].evicted = v["why"] == "room";
                }
            }
            kind @ ("undo" | "redo") => {
                let Some(tool) = v["tool"].as_str() else {
                    return;
                };
                for s in v["kept"].as_array().into_iter().flatten() {
                    if let Some(c) = self.copies.iter_mut().find(|c| Some(c.seq) == s.as_u64()) {
                        c.after_kept = true;
                    }
                }
                self.done(tool, kind == "redo");
            }
            "noted" => self.untold.clear(),
            _ => {}
        }
    }

    /// Undo (or Redo) of `tool` happened: the step's state and what Claude is told next.
    fn done(&mut self, tool: &str, redo: bool) {
        if redo {
            self.undone.remove(tool);
            self.redone.insert(tool.to_string());
        } else {
            self.redone.remove(tool);
            self.undone.insert(tool.to_string());
        }
        // An Undo and its Redo before the next message cancel out.
        match self.untold.get(tool) {
            Some(u) if u.redo != redo => {
                self.untold.remove(tool);
            }
            _ => {
                let paths = self.live(tool).iter().map(|c| c.path.clone()).collect();
                self.untold.insert(tool.to_string(), Untold { redo, paths });
            }
        }
    }

    /// The step's copies still kept, oldest first.
    fn live(&self, tool: &str) -> Vec<&Copy> {
        self.copies
            .iter()
            .filter(|c| c.tool == tool && !c.dropped)
            .collect()
    }

    fn live_at(&self, tool: &str, path: &Path) -> Option<usize> {
        self.copies
            .iter()
            .rposition(|c| c.tool == tool && !c.dropped && same_path(&c.path, path))
    }

    /// The journal's folder, made, and refused if it is a link.
    fn ensure_dir(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let meta = fs::symlink_metadata(&self.dir)?;
        if is_link(&meta) || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the undo folder is a link",
            ));
        }
        Ok(())
    }

    /// One journal line, on the disk before this returns.
    fn write(&self, line: Value) -> io::Result<()> {
        self.ensure_dir()?;
        let mut bytes = serde_json::to_vec(&line).map_err(io::Error::other)?;
        bytes.push(b'\n');
        let path = self.dir.join(JOURNAL);
        let mut f = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        // A torn last line from a crash: the new line starts on its own.
        let len = f.metadata()?.len();
        if len > 0 {
            use io::{Seek, SeekFrom};
            let mut last = [0u8; 1];
            f.seek(SeekFrom::Start(len - 1))?;
            f.read_exact(&mut last)?;
            if last[0] != b'\n' {
                bytes.insert(0, b'\n');
            }
        }
        f.write_all(&bytes)?;
        f.sync_data()
    }

    fn file(&self, seq: u64, what: &str) -> PathBuf {
        self.dir.join(format!("{seq}.{what}"))
    }

    /// Drops copy `i`: its files go, and the journal says so.
    fn drop_copy(&mut self, i: usize) {
        self.drop_as(i, false);
    }

    /// Drops copy `i`; `room`: to make room for newer copies (the step then says so).
    fn drop_as(&mut self, i: usize, room: bool) {
        let seq = self.copies[i].seq;
        let mut line = json!({"kind": "dropped", "seq": seq});
        if room {
            line["why"] = json!("room");
        }
        if let Err(e) = self.write(line) {
            log::info!("workbench: undo journal: {e}");
        }
        self.copies[i].dropped = true;
        self.copies[i].evicted = room;
        for what in ["before", "after"] {
            let _ = fs::remove_file(self.file(seq, what));
        }
    }

    /// Drops every copy of the step copy `seq` belongs to, to make room: a step is kept whole
    /// or not at all. The seqs dropped.
    pub fn evict(&mut self, seq: u64) -> Vec<u64> {
        let Some(tool) = self
            .copies
            .iter()
            .find(|c| c.seq == seq && !c.dropped)
            .map(|c| c.tool.clone())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Some(i) = self
            .copies
            .iter()
            .position(|c| c.tool == tool && !c.dropped)
        {
            out.push(self.copies[i].seq);
            self.drop_as(i, true);
        }
        out
    }

    /// The bytes the copies take now.
    pub fn stored(&self) -> u64 {
        self.copies
            .iter()
            .filter(|c| !c.dropped)
            .map(Copy::stored)
            .sum()
    }

    /// Room for `more` bytes: the oldest copies of other steps go until it fits.
    fn room(&mut self, more: u64, keep: &str) -> io::Result<()> {
        if more > self.caps.file || more > self.caps.conversation {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "too big to keep",
            ));
        }
        while self.stored() + more > self.caps.conversation {
            let Some(seq) = self
                .copies
                .iter()
                .find(|c| !c.dropped && c.tool != keep && c.stored() > 0)
                .map(|c| c.seq)
            else {
                return Err(io::Error::new(io::ErrorKind::FileTooLarge, "no room"));
            };
            self.evict(seq);
        }
        Ok(())
    }

    /// Keeps `before` (None: the file wasn't there) as `tool`'s copy of `path`: its file, then
    /// its journal line, both on the disk.
    fn keep(
        &mut self,
        tool: &str,
        path: &Path,
        before: Option<Vec<u8>>,
        source: Source,
    ) -> io::Result<()> {
        let seq = self.next;
        let state = State::of(before.as_deref());
        if let Some(b) = &before {
            self.room(b.len() as u64, tool)?;
            self.ensure_dir()?;
            write_synced(&self.file(seq, "before"), b)?;
            self.grew = true;
        }
        let line = json!({"kind": "copy", "seq": seq, "tool": tool, "path": path,
                          "source": source, "before": state});
        if let Err(e) = self.write(line) {
            let _ = fs::remove_file(self.file(seq, "before"));
            return Err(e);
        }
        self.next = seq + 1;
        self.copies.push(Copy {
            seq,
            tool: tool.into(),
            path: path.into(),
            before: state,
            source,
            after: None,
            after_kept: false,
            dropped: false,
            evicted: false,
        });
        Ok(())
    }

    /// The copy before a step changes its files: on its card ([`Source::Card`]) or when it is
    /// announced ([`Source::Pending`]). Only for steps that change files, still running, with a
    /// path; never outside the conversation's folder or through a link. A failure is logged:
    /// the card still works, and the step then says Undo isn't available.
    pub fn before(&mut self, tool: &ToolCall, source: Source) {
        if !tool.kind.changes_files() || !tool.running() {
            return;
        }
        for p in tool.paths() {
            let path = PathBuf::from(&p);
            if let Some(i) = self.live_at(&tool.id, &path) {
                let c = &self.copies[i];
                if c.after.is_some() || source != Source::Card {
                    continue;
                }
                // The card's copy is the guaranteed one: an earlier copy stands only while the
                // file is still as copied.
                let now = match read_file(&path, self.caps.file) {
                    Fetched::Absent => Some(State::Absent),
                    Fetched::Bytes(b) => Some(State::of(Some(&b))),
                    _ => None,
                };
                if now.as_ref() == Some(&c.before) {
                    continue;
                }
                self.drop_copy(i);
            }
            if let Err(e) = self.take(tool, &path, source) {
                log::info!("workbench: no copy before {}: {e}", path.display());
            }
        }
    }

    fn take(&mut self, tool: &ToolCall, path: &Path, source: Source) -> io::Result<()> {
        inside(&self.folder, path)
            .map_err(|u| io::Error::new(io::ErrorKind::PermissionDenied, format!("{u:?}")))?;
        let bytes = match read_file(path, self.caps.file) {
            Fetched::Absent => None,
            Fetched::Bytes(b) => Some(b),
            Fetched::TooBig => {
                return Err(io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    "too big to keep",
                ))
            }
            Fetched::NotFile | Fetched::Link => {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"))
            }
            Fetched::Failed(e) => return Err(e),
        };
        // Announced after the write: the copy would be Claude's edit. The diff says what was
        // there only when it is the one diff of the file and has the old text: the adapter
        // sends `oldText` null for an overwrite too, and an edit of several places as several
        // diffs. Otherwise no copy; the step's end decides.
        if source == Source::Pending {
            if let Some(cur) = bytes.as_deref() {
                let diffs = diffs_for(tool, path);
                if diffs.iter().any(|d| written_already(d, cur)) {
                    let before = match diffs[..] {
                        [d] if d.old_text.is_some() => from_diff(d, cur),
                        _ => None,
                    };
                    let Some(before) = before else {
                        self.unsure.insert((tool.id.clone(), lower(path)));
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "written before the copy; the step's end decides",
                        ));
                    };
                    return self.keep(&tool.id, path, before, Source::Diff);
                }
            }
        }
        self.keep(&tool.id, path, bytes, source)
    }

    /// The step ended: completed, each file's mark as Claude left it (a copy from the diff
    /// first, where none was taken); failed, its copies go. The ending update carried the
    /// step's final diffs.
    pub fn settled(&mut self, tool: &ToolCall) {
        self.ended(tool, true);
    }

    /// [`Journal::settled`], where `fresh` says whether the ending update carried the step's
    /// diffs. The adapter's final diff of an overwrite has the old text, and only a real new
    /// file keeps `oldText` null; a diff left from the announcement doesn't tell them apart.
    pub fn ended(&mut self, tool: &ToolCall, fresh: bool) {
        let mut paths: Vec<PathBuf> = if tool.kind.changes_files() {
            tool.paths().into_iter().map(PathBuf::from).collect()
        } else {
            Vec::new()
        };
        for c in self.live(&tool.id) {
            if !paths.iter().any(|p| same_path(p, &c.path)) {
                paths.push(c.path.clone());
            }
        }
        match tool.status {
            ToolStatus::Failed => {
                while let Some(i) = self
                    .copies
                    .iter()
                    .position(|c| c.tool == tool.id && !c.dropped && c.after.is_none())
                {
                    self.drop_copy(i);
                }
            }
            ToolStatus::Completed => {
                for p in paths {
                    if let Err(e) = self.mark(tool, &p, fresh) {
                        log::info!("workbench: no undo for {}: {e}", p.display());
                    }
                }
            }
            _ => {}
        }
    }

    fn mark(&mut self, tool: &ToolCall, path: &Path, fresh: bool) -> io::Result<()> {
        let i = self.live_at(&tool.id, path);
        if i.is_some_and(|i| self.copies[i].after.is_some()) {
            return Ok(());
        }
        let refuse = |why: &str| io::Error::new(io::ErrorKind::InvalidInput, why.to_string());
        let current = match inside(&self.folder, path) {
            Err(u) => Err(refuse(&format!("{u:?}"))),
            Ok(()) => match read_file(path, self.caps.file) {
                Fetched::Absent => Ok(None),
                Fetched::Bytes(b) => Ok(Some(b)),
                Fetched::TooBig => Err(refuse("too big to mark")),
                Fetched::NotFile | Fetched::Link => Err(refuse("not a file")),
                Fetched::Failed(e) => Err(e),
            },
        };
        let current = match current {
            Ok(c) => c,
            Err(e) => {
                if let Some(i) = i {
                    self.drop_copy(i);
                }
                return Err(e);
            }
        };
        let after = State::of(current.as_deref());
        let i = match i {
            // A copy equal to the file as written was taken too late (it is Claude's edit), or
            // nothing changed: either way, an Undo would say it undid what it didn't.
            Some(i) if self.copies[i].before == after => {
                self.drop_copy(i);
                None
            }
            i => i,
        };
        let i = match i {
            Some(i) => i,
            None => {
                let (Some(d), Some(cur)) = (diff_for(tool, path), current.as_deref()) else {
                    return Err(refuse("no copy, and no one diff to make one"));
                };
                // Written before the announcement, with `oldText` null then and no final diff
                // since: an overwrite looks the same as a new file, so no copy.
                let key = (tool.id.clone(), lower(path));
                if d.old_text.is_none() && !fresh && self.unsure.contains(&key) {
                    return Err(refuse("written before the copy, and the diff can't say"));
                }
                let before = from_diff(d, cur).ok_or_else(|| refuse("the diff can't say"))?;
                if State::of(before.as_deref()) == after {
                    return Err(refuse("nothing changed"));
                }
                self.keep(&tool.id, path, before, Source::Diff)?;
                self.copies.len() - 1
            }
        };
        let seq = self.copies[i].seq;
        self.write(json!({"kind": "after", "seq": seq, "after": after}))?;
        self.copies[i].after = Some(after);
        Ok(())
    }

    /// Every file of `tool`'s step is copied and marked.
    fn complete(&self, tool: &ToolCall) -> bool {
        let copies = self.live(&tool.id);
        !copies.is_empty()
            && copies.iter().all(|c| c.after.is_some())
            && (!tool.kind.changes_files()
                || tool
                    .paths()
                    .iter()
                    .all(|p| copies.iter().any(|c| same_path(&c.path, Path::new(p)))))
    }

    /// Why `tool`'s step (of `paths`) has no copy, as far as Hideout can tell.
    fn why(&self, tool: &str, paths: &[PathBuf]) -> Why {
        if self.copies.iter().any(|c| c.tool == tool && c.evicted) {
            return Why::Dropped;
        }
        for p in paths {
            match inside(&self.folder, p) {
                Err(Unsafe::Outside) => {
                    return Why::Outside {
                        folder: names(std::slice::from_ref(&self.folder)),
                    }
                }
                Err(_) => return Why::Unknown,
                Ok(()) => {}
            }
            if fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.len() > self.caps.file) {
                return Why::TooBig;
            }
        }
        Why::Unknown
    }

    /// The Undo rows of `thread`'s completed steps that changed files (or that have copies),
    /// by tool call id.
    pub fn view(&self, thread: &Thread) -> HashMap<String, StepView> {
        self.view_with(thread, &HashSet::new())
    }

    /// [`Journal::view`], where the steps in `done` ended without a word (Hideout closed) and
    /// the file check found their change there (#2117): they get a row like a completed step's,
    /// when a copy was kept.
    pub fn view_with(&self, thread: &Thread, done: &HashSet<String>) -> HashMap<String, StepView> {
        let mut out = HashMap::new();
        let lines: HashSet<&str> = thread
            .turns
            .iter()
            .flat_map(|t| &t.items)
            .filter_map(|i| match i {
                Item::Tool(t) => Some(t.id.as_str()),
                _ => None,
            })
            .collect();
        // A step whose line came only from its end keeps its kind and files on its card.
        let asked: HashMap<&str, &ToolCall> = thread
            .turns
            .iter()
            .flat_map(|t| &t.items)
            .filter_map(|i| match i {
                Item::Approval { approval, .. } => {
                    Some((approval.tool.id.as_str(), &approval.tool))
                }
                _ => None,
            })
            .collect();
        for t in thread.turns.iter().flat_map(|t| &t.items) {
            let line = match t {
                Item::Tool(line) => line,
                // A step known only by its card.
                Item::Approval { approval, .. }
                    if done.contains(&approval.tool.id)
                        && !lines.contains(approval.tool.id.as_str()) =>
                {
                    &approval.tool
                }
                _ => continue,
            };
            let ended = done.contains(&line.id);
            if line.status != ToolStatus::Completed && !ended {
                continue;
            }
            let tool = match asked.get(line.id.as_str()) {
                Some(card) if !line.kind.changes_files() => *card,
                _ => line,
            };
            let copies = self.live(&tool.id);
            let mut paths: Vec<PathBuf> = copies.iter().map(|c| c.path.clone()).collect();
            if tool.kind.changes_files() {
                for p in tool.paths() {
                    if !paths.iter().any(|q| same_path(q, Path::new(&p))) {
                        paths.push(PathBuf::from(p));
                    }
                }
            }
            if paths.is_empty() {
                continue;
            }
            let state = if !self.complete(tool) {
                // A step that never said it ended has a row only when Undo is there.
                if line.status != ToolStatus::Completed {
                    continue;
                }
                StepState::NoCopy(self.why(&tool.id, &paths))
            } else if self.undone.contains(&tool.id) {
                StepState::Undone {
                    created: copies.iter().all(|c| c.before == State::Absent),
                    redo: copies
                        .iter()
                        .all(|c| c.after_kept || matches!(c.after, Some(State::Absent))),
                }
            } else if self.redone.contains(&tool.id) {
                StepState::Redone
            } else {
                StepState::Ready
            };
            out.insert(
                tool.id.clone(),
                StepView {
                    state,
                    name: names(&paths),
                    files: paths.len(),
                    refusal: None,
                },
            );
        }
        out
    }

    /// Each copy's file now, checked against `want` (the mark, or for Redo the copy): the
    /// refusal when one differs.
    fn check(
        &self,
        copies: &[Copy],
        redo: bool,
        want: impl Fn(&Copy) -> Option<State>,
    ) -> Result<Vec<Option<Vec<u8>>>, Refusal> {
        let mut now = Vec::new();
        for c in copies {
            let drift = || Refusal::Drift {
                redo,
                path: c.path.clone(),
            };
            if inside(&self.folder, &c.path).is_err() {
                return Err(drift());
            }
            let (state, bytes) = match read_file(&c.path, self.caps.file) {
                Fetched::Absent => (State::Absent, None),
                Fetched::Bytes(b) => (State::of(Some(&b)), Some(b)),
                Fetched::TooBig | Fetched::NotFile | Fetched::Link => return Err(drift()),
                Fetched::Failed(e) => {
                    return Err(Refusal::WriteFailed {
                        redo,
                        path: c.path.clone(),
                        reason: plain_reason(&e),
                    })
                }
            };
            let Some(want) = want(c) else {
                return Err(drift());
            };
            if state != want {
                return Err(if state == State::Absent {
                    Refusal::Gone {
                        redo,
                        path: c.path.clone(),
                    }
                } else {
                    drift()
                });
            }
            now.push(bytes);
        }
        Ok(now)
    }

    /// The bytes each of `copies` is to be written as (None: removed), from the copy files,
    /// each checked against what was kept; read before anything is written.
    fn sources(&self, copies: &[Copy], redo: bool) -> Result<Vec<Option<Vec<u8>>>, Refusal> {
        let mut out = Vec::new();
        for c in copies {
            let (want, what) = if redo {
                (c.after.clone().unwrap_or(State::Absent), "after")
            } else {
                (c.before.clone(), "before")
            };
            if want == State::Absent {
                out.push(None);
                continue;
            }
            match fs::read(self.file(c.seq, what)) {
                Ok(b) if State::of(Some(&b)) == want => out.push(Some(b)),
                _ => return Err(Refusal::CopyLost { redo }),
            }
        }
        Ok(out)
    }

    /// Undo of `tool`'s step: each file back to its copy, only where it still reads as Claude
    /// left it. Claude's version is kept for Redo first. False: it was undone already (a press
    /// on a page drawn before), and nothing was done.
    pub fn undo(&mut self, tool: &str) -> Result<bool, Refusal> {
        let copies: Vec<Copy> = self.live(tool).into_iter().cloned().collect();
        if copies.is_empty() || copies.iter().any(|c| c.after.is_none()) {
            return Err(Refusal::CopyLost { redo: false });
        }
        if self.undone.contains(tool) {
            return Ok(false);
        }
        let now = self.check(&copies, false, |c| c.after.clone())?;
        let sources = self.sources(&copies, false)?;
        // Claude's version, for Redo: kept when there's room; without it, Undo still works.
        let mut kept = Vec::new();
        for (c, bytes) in copies.iter().zip(&now) {
            let Some(b) = bytes else { continue };
            let ok = self.room(b.len() as u64, tool).is_ok()
                && self.ensure_dir().is_ok()
                && write_synced(&self.file(c.seq, "after"), b).is_ok();
            if ok {
                kept.push(c.seq);
                self.grew = true;
            }
        }
        if let Err(r) = self.restore(&copies, false, &sources, &now) {
            // Nothing is undone in the journal; the kept files of a failed Undo go.
            for seq in kept {
                let _ = fs::remove_file(self.file(seq, "after"));
            }
            return Err(r);
        }
        if let Err(e) = self.write(json!({"kind": "undo", "tool": tool, "kept": kept})) {
            log::warn!("workbench: undo journal: {e}");
        }
        for c in self.copies.iter_mut().filter(|c| kept.contains(&c.seq)) {
            c.after_kept = true;
        }
        self.done(tool, false);
        Ok(true)
    }

    /// Redo of `tool`'s step: Claude's version back, only where each file still reads as the
    /// Undo left it. False: it wasn't undone (a press on a page drawn before), and nothing was
    /// done.
    pub fn redo(&mut self, tool: &str) -> Result<bool, Refusal> {
        let copies: Vec<Copy> = self.live(tool).into_iter().cloned().collect();
        if !self.undone.contains(tool) {
            return Ok(false);
        }
        if copies.is_empty()
            || copies
                .iter()
                .any(|c| !c.after_kept && !matches!(c.after, Some(State::Absent)))
        {
            return Err(Refusal::CopyLost { redo: true });
        }
        let now = self.check(&copies, true, |c| Some(c.before.clone()))?;
        let sources = self.sources(&copies, true)?;
        self.restore(&copies, true, &sources, &now)?;
        if let Err(e) = self.write(json!({"kind": "redo", "tool": tool})) {
            log::warn!("workbench: undo journal: {e}");
        }
        self.done(tool, true);
        Ok(true)
    }

    /// Writes each file of `copies` as `sources` says (None: removed), checked again just
    /// before each write. When one can't be written, those written before it go back to
    /// `now` (as they were), so a step is never left half restored.
    fn restore(
        &self,
        copies: &[Copy],
        redo: bool,
        sources: &[Option<Vec<u8>>],
        now: &[Option<Vec<u8>>],
    ) -> Result<(), Refusal> {
        for (k, c) in copies.iter().enumerate() {
            let r = if inside(&self.folder, &c.path).is_err() {
                Err(Refusal::Drift {
                    redo,
                    path: c.path.clone(),
                })
            } else {
                put_or_remove(&self.folder, &c.path, sources[k].as_deref()).map_err(|e| {
                    Refusal::WriteFailed {
                        redo,
                        path: c.path.clone(),
                        reason: plain_reason(&e),
                    }
                })
            };
            if let Err(refusal) = r {
                for (j, c) in copies.iter().enumerate().take(k).rev() {
                    if let Err(e) = put_or_remove(&self.folder, &c.path, now[j].as_deref()) {
                        log::warn!("workbench: undo: {} not put back: {e}", c.path.display());
                    }
                }
                return Err(refusal);
            }
        }
        Ok(())
    }

    /// The one plain note the next message to Claude starts with, if an Undo or Redo wasn't
    /// told yet (Hub decision Q4).
    pub fn note(&self) -> Option<String> {
        let list = |redo: bool| -> Vec<String> {
            self.untold
                .values()
                .filter(|u| u.redo == redo)
                .flat_map(|u| {
                    u.paths
                        .iter()
                        .map(|p| crate::outcome::told_path(&self.folder, &p.display().to_string()))
                })
                .collect()
        };
        let join = |v: &[String]| match v {
            [a] => a.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
            [] => String::new(),
        };
        let edits = |n: usize| if n == 1 { "edit" } else { "edits" };
        let (undone, redone) = (list(false), list(true));
        let mut parts = Vec::new();
        if !undone.is_empty() {
            parts.push(format!(
                "the user undid your {} to {}.",
                edits(undone.len()),
                join(&undone)
            ));
        }
        if !redone.is_empty() {
            parts.push(format!(
                "the user put back your {} to {}, after undoing {}.",
                edits(redone.len()),
                join(&redone),
                if redone.len() == 1 { "it" } else { "them" }
            ));
        }
        if parts.is_empty() {
            return None;
        }
        let mut s = format!("Note from Hideout: {}", parts.join(" Also, "));
        // One plain line.
        s.retain(|c| c != '\r' && c != '\n');
        Some(s)
    }

    /// The steps an Undo or Redo not told yet is of (#2117: what the user did to them since
    /// is said by that note, not by the one about Hideout closing).
    pub fn untold_tools(&self) -> Vec<String> {
        self.untold.keys().cloned().collect()
    }

    /// The note went out with a message: it isn't said again.
    pub fn noted(&mut self) {
        if self.untold.is_empty() {
            return;
        }
        if let Err(e) = self.write(json!({"kind": "noted"})) {
            log::warn!("workbench: undo journal: {e}");
        }
        self.untold.clear();
    }

    /// The copies of `tool`'s step still kept, for the file check (#2117).
    pub fn kept(&self, tool: &str) -> Vec<Kept> {
        self.live(tool)
            .into_iter()
            .map(|c| Kept {
                path: c.path.clone(),
                before: c.before.clone(),
                file: self.file(c.seq, "before"),
            })
            .collect()
    }

    /// The file check found `tool`'s change there: `path` is as Claude left it (`after`, read
    /// by the check). With this mark Undo works as on any step that ended. A copy equal to the
    /// file means nothing changed, and Undo would say it undid what it didn't: that copy goes.
    pub fn set_after(&mut self, tool: &str, path: &Path, after: State) {
        let Some(i) = self.live_at(tool, path) else {
            return;
        };
        if self.copies[i].after.is_some() {
            return;
        }
        if self.copies[i].before == after {
            self.drop_copy(i);
            return;
        }
        let seq = self.copies[i].seq;
        if let Err(e) = self.write(json!({"kind": "after", "seq": seq, "after": after})) {
            log::info!("workbench: undo journal: {e}");
            return;
        }
        self.copies[i].after = Some(after);
    }

    /// The files of `tool`'s step that have copies.
    pub fn paths(&self, tool: &str) -> Vec<PathBuf> {
        self.live(tool).iter().map(|c| c.path.clone()).collect()
    }

    /// The source of `tool`'s copy of `path`, if one is kept (tests and the report).
    pub fn source(&self, tool: &str, path: &Path) -> Option<Source> {
        self.live_at(tool, path).map(|i| self.copies[i].source)
    }
}

/// Every conversation's journal, opened when first needed.
pub struct Undo {
    root: PathBuf,
    caps: Caps,
    open: HashMap<String, Journal>,
}

impl Undo {
    /// The journals under `root` (`<data>\undo`).
    pub fn new(root: PathBuf) -> Undo {
        Undo::with_caps(root, Caps::default())
    }

    pub fn with_caps(root: PathBuf, caps: Caps) -> Undo {
        Undo {
            root,
            caps,
            open: HashMap::new(),
        }
    }

    /// Conversation `id`'s folder of copies.
    pub fn dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    /// Conversation `id`'s journal (working in `folder`), read on first use. None for an id
    /// that isn't a conversation's.
    pub fn journal(&mut self, id: &str, folder: &Path) -> Option<&mut Journal> {
        if !crate::store::id_ok(id) {
            return None;
        }
        let (dir, caps) = (self.dir(id), self.caps);
        Some(
            self.open
                .entry(id.to_string())
                .or_insert_with(|| Journal::open(&dir, folder, caps)),
        )
    }

    /// Removes conversation `id`'s copies and journal (delete forever, S5). The folder is
    /// removed only when it is a plain folder under the undo folder, never through a link.
    pub fn forget(&mut self, id: &str) -> io::Result<()> {
        self.close(id);
        if !crate::store::id_ok(id) {
            return Ok(());
        }
        Undo::remove_copies(&self.dir(id))
    }

    /// Lets go of conversation `id`'s journal; its copies stay on disk. Delete forever (S5)
    /// does this on the page's thread, then removes the copies off it
    /// ([`Undo::remove_copies`]).
    pub fn close(&mut self, id: &str) {
        self.open.remove(id);
    }

    /// The file work of [`Undo::forget`] for a conversation's folder of copies `dir`
    /// ([`Undo::dir`]): a link is removed itself, never what it points at. Only a folder named
    /// with a conversation's id is ever removed.
    pub fn remove_copies(dir: &Path) -> io::Result<()> {
        if !dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(crate::store::id_ok)
        {
            return Ok(());
        }
        match fs::symlink_metadata(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(m) if is_link(&m) => fs::remove_dir(dir),
            Ok(_) => fs::remove_dir_all(dir),
        }
    }

    /// Keeps all conversations' copies within [`Caps::store`]: after copies were written, the
    /// copy files under the undo folder are counted, and past the cap the steps of the oldest
    /// files are dropped whole, across conversations, until it fits. Their steps then say the
    /// copy was dropped for room.
    pub fn trim(&mut self) {
        let grew = self
            .open
            .values_mut()
            .fold(false, |g, j| std::mem::take(&mut j.grew) | g);
        if !grew {
            return;
        }
        // (modified, size, conversation, seq) of every copy file.
        let mut files = Vec::new();
        let Ok(dirs) = fs::read_dir(&self.root) else {
            return;
        };
        for d in dirs.flatten() {
            let id = d.file_name().to_string_lossy().to_string();
            if !crate::store::id_ok(&id) || !d.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(inner) = fs::read_dir(d.path()) else {
                continue;
            };
            for f in inner.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                let Some((seq, what)) = name.split_once('.') else {
                    continue;
                };
                let (Ok(seq), true) = (seq.parse::<u64>(), matches!(what, "before" | "after"))
                else {
                    continue;
                };
                let Ok(m) = f.metadata() else { continue };
                if !m.is_file() {
                    continue;
                }
                let at = m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                files.push((at, m.len(), id.clone(), seq));
            }
        }
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total <= self.caps.store {
            return;
        }
        files.sort();
        let mut gone: HashSet<(String, u64)> = HashSet::new();
        for (_, _, id, seq) in &files {
            if total <= self.caps.store {
                break;
            }
            if gone.contains(&(id.clone(), *seq)) {
                continue;
            }
            let dropped = match self.open.get_mut(id) {
                Some(j) => j.evict(*seq),
                // Not open: its folder doesn't matter for dropping copies.
                None => Journal::open(&self.dir(id), Path::new(""), self.caps).evict(*seq),
            };
            for s in dropped {
                gone.insert((id.clone(), s));
            }
            total = files
                .iter()
                .filter(|f| !gone.contains(&(f.2.clone(), f.3)))
                .map(|f| f.1)
                .sum();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hideout_acp::model::{ToolKind, Turn};

    fn scratch(name: &str) -> PathBuf {
        crate::store::tests::scratch(&format!("undo-{name}"))
    }

    struct W {
        den: PathBuf,
        undo: PathBuf,
    }

    fn world(name: &str) -> W {
        let root = scratch(name);
        let (den, undo) = (root.join("fox den"), root.join("undo").join("0".repeat(32)));
        fs::create_dir_all(&den).unwrap();
        W { den, undo }
    }

    fn journal(w: &W) -> Journal {
        Journal::open(&w.undo, &w.den, Caps::default())
    }

    fn tool(id: &str, path: &Path, old: Option<&str>, new: &str, status: ToolStatus) -> ToolCall {
        let mut t: ToolCall = serde_json::from_value(json!({"id": id, "title": "Edit",
            "kind": "edit", "status": "pending", "diffs": [], "text": [], "locations": [],
            "raw_input": null}))
        .unwrap();
        t.kind = ToolKind::Edit;
        t.status = status;
        t.diffs = vec![Diff {
            path: path.display().to_string(),
            old_text: old.map(str::to_string),
            new_text: new.into(),
        }];
        t
    }

    fn thread_of(tools: &[ToolCall]) -> Thread {
        Thread {
            turns: vec![Turn {
                user: "x".into(),
                items: tools.iter().cloned().map(Item::Tool).collect(),
                end: None,
            }],
            ..Thread::default()
        }
    }

    fn state(j: &Journal, t: &ToolCall) -> StepState {
        let mut done = t.clone();
        done.status = ToolStatus::Completed;
        j.view(&thread_of(&[done]))[&t.id].state.clone()
    }

    /// The card's copy, Claude's write, the mark; Undo is byte for byte, Redo too.
    #[test]
    fn undo_restores_the_copy_and_redo_brings_the_edit_back() {
        let w = world("restore");
        let f = w.den.join("hello.txt");
        fs::write(&f, b"hello\r\n\x00binary").unwrap();
        let mut j = journal(&w);
        let mut t = tool("t1", &f, Some("hello"), "bye", ToolStatus::Pending);
        j.before(&t, Source::Card);
        assert_eq!(j.source("t1", &f), Some(Source::Card));
        fs::write(&f, b"bye\r\n\x00binary").unwrap();
        t.status = ToolStatus::Completed;
        j.settled(&t);
        assert_eq!(state(&j, &t), StepState::Ready);
        j.undo("t1").unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"hello\r\n\x00binary");
        assert_eq!(
            state(&j, &t),
            StepState::Undone {
                created: false,
                redo: true
            }
        );
        j.redo("t1").unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"bye\r\n\x00binary");
        assert_eq!(state(&j, &t), StepState::Redone);
        // The copies stay in the conversation's undo folder, never beside the file.
        let beside: Vec<_> = fs::read_dir(&w.den).unwrap().collect();
        assert_eq!(beside.len(), 1, "{beside:?}");
    }

    #[test]
    fn a_file_claude_created_is_removed_and_comes_back_with_redo() {
        let w = world("created");
        let f = w.den.join("new.txt");
        let mut j = journal(&w);
        let mut t = tool("t1", &f, None, "fresh\n", ToolStatus::Pending);
        j.before(&t, Source::Card);
        fs::write(&f, "fresh\n").unwrap();
        t.status = ToolStatus::Completed;
        j.settled(&t);
        j.undo("t1").unwrap();
        assert!(!f.exists());
        assert_eq!(
            state(&j, &t),
            StepState::Undone {
                created: true,
                redo: true
            }
        );
        j.redo("t1").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "fresh\n");
    }

    /// A write with no announcement: the diff makes the copy (whole file, a fragment that
    /// occurs once); a fragment that occurs twice gets none.
    #[test]
    fn with_no_copy_the_diff_makes_one_when_it_can() {
        let w = world("diff");
        let (a, b, c) = (
            w.den.join("a.txt"),
            w.den.join("b.txt"),
            w.den.join("c.txt"),
        );
        fs::write(&a, "new whole\n").unwrap();
        fs::write(&b, "x\nnew line\ny\n").unwrap();
        fs::write(&c, "new line\nnew line\n").unwrap();
        let mut j = journal(&w);
        let ta = tool(
            "ta",
            &a,
            Some("old whole\n"),
            "new whole\n",
            ToolStatus::Completed,
        );
        let tb = tool(
            "tb",
            &b,
            Some("old line"),
            "new line",
            ToolStatus::Completed,
        );
        let tc = tool(
            "tc",
            &c,
            Some("old line"),
            "new line",
            ToolStatus::Completed,
        );
        for t in [&ta, &tb, &tc] {
            j.settled(t);
        }
        assert_eq!(j.source("ta", &a), Some(Source::Diff));
        assert_eq!(state(&j, &tc), StepState::NoCopy(Why::Unknown));
        j.undo("ta").unwrap();
        j.undo("tb").unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "old whole\n");
        assert_eq!(fs::read_to_string(&b).unwrap(), "x\nold line\ny\n");
        // Line ends the file has and the diff hasn't.
        let d = w.den.join("d.txt");
        fs::write(&d, "one\r\ntwo\r\n").unwrap();
        let td = tool(
            "td",
            &d,
            Some("1\n2\n"),
            "one\ntwo\n",
            ToolStatus::Completed,
        );
        j.settled(&td);
        j.undo("td").unwrap();
        assert_eq!(fs::read_to_string(&d).unwrap(), "1\r\n2\r\n");
    }

    /// Announced after the write (Auto mode lost the race): the copy comes from the diff, not
    /// from Claude's version.
    #[test]
    fn an_announcement_after_the_write_copies_from_the_diff() {
        let w = world("late");
        let f = w.den.join("a.txt");
        fs::write(&f, "x\nNEW\ny\n").unwrap();
        let mut j = journal(&w);
        let mut t = tool("t1", &f, Some("OLD"), "NEW", ToolStatus::Pending);
        j.before(&t, Source::Pending);
        assert_eq!(j.source("t1", &f), Some(Source::Diff));
        t.status = ToolStatus::Completed;
        j.settled(&t);
        j.undo("t1").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "x\nOLD\ny\n");
        // Announced late with no diff to compare: the copy equals the file as written, so at
        // the end it is dropped as too late, and the diff of the end makes it.
        let g = w.den.join("g.txt");
        fs::write(&g, "after\n").unwrap();
        let mut bare = tool("t2", &g, Some("before\n"), "after\n", ToolStatus::Pending);
        bare.diffs.clear();
        bare.locations = vec![g.display().to_string()];
        j.before(&bare, Source::Pending);
        assert_eq!(j.source("t2", &g), Some(Source::Pending));
        let end = tool("t2", &g, Some("before\n"), "after\n", ToolStatus::Completed);
        j.settled(&end);
        assert_eq!(j.source("t2", &g), Some(Source::Diff));
        j.undo("t2").unwrap();
        assert_eq!(fs::read_to_string(&g).unwrap(), "before\n");
    }

    #[test]
    fn undo_is_refused_when_the_file_changed_or_is_gone() {
        let w = world("refused");
        let (a, b) = (w.den.join("a.txt"), w.den.join("b.txt"));
        let mut j = journal(&w);
        let ta = tool("ta", &a, None, "A\n", ToolStatus::Pending);
        let tb = tool("tb", &b, None, "B\n", ToolStatus::Pending);
        for (t, f, s) in [(&ta, &a, "A\n"), (&tb, &b, "B\n")] {
            j.before(t, Source::Card);
            fs::write(f, s).unwrap();
            let mut done = t.clone();
            done.status = ToolStatus::Completed;
            j.settled(&done);
        }
        fs::write(&a, "A, by hand\n").unwrap();
        fs::remove_file(&b).unwrap();
        assert_eq!(
            j.undo("ta"),
            Err(Refusal::Drift {
                redo: false,
                path: a.clone()
            })
        );
        assert_eq!(fs::read_to_string(&a).unwrap(), "A, by hand\n", "untouched");
        assert_eq!(
            j.undo("tb"),
            Err(Refusal::Gone {
                redo: false,
                path: b.clone()
            })
        );
        assert_eq!(state(&j, &ta), StepState::Ready);
        assert!(j.note().is_none(), "nothing was undone");
    }

    #[test]
    fn the_journal_survives_a_restart() {
        let w = world("restart");
        let f = w.den.join("a.txt");
        fs::write(&f, "one\n").unwrap();
        let mut t = tool("t1", &f, Some("one\n"), "two\n", ToolStatus::Pending);
        {
            let mut j = journal(&w);
            j.before(&t, Source::Card);
            fs::write(&f, "two\n").unwrap();
            t.status = ToolStatus::Completed;
            j.settled(&t);
        }
        let mut j = journal(&w);
        assert_eq!(state(&j, &t), StepState::Ready);
        j.undo("t1").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "one\n");
        let j = journal(&w);
        assert!(matches!(state(&j, &t), StepState::Undone { .. }));
        assert!(j.note().is_some(), "the note waits across the restart");
    }

    #[test]
    fn the_note_is_said_once_and_an_undo_and_its_redo_cancel() {
        let w = world("note");
        let f = w.den.join("a.txt");
        let mut j = journal(&w);
        let mut t = tool("t1", &f, None, "A\n", ToolStatus::Pending);
        j.before(&t, Source::Card);
        fs::write(&f, "A\n").unwrap();
        t.status = ToolStatus::Completed;
        j.settled(&t);
        j.undo("t1").unwrap();
        let note = j.note().unwrap();
        assert_eq!(
            note,
            "Note from Hideout: the user undid your edit to `a.txt`."
        );
        j.noted();
        assert!(j.note().is_none());
        assert!(journal(&w).note().is_none(), "noted on the disk too");
        j.redo("t1").unwrap();
        assert!(j.note().unwrap().contains("put back your edit"));
        j.undo("t1").unwrap();
        assert!(j.note().is_none(), "a Redo and its Undo cancel");
    }

    /// Outside the folder, `..`, a relative path, a junction: no copy, and Undo never writes
    /// there.
    #[test]
    fn no_copy_outside_the_folder_or_through_a_link() {
        let w = world("outside");
        let out = w.den.parent().unwrap().join("elsewhere");
        fs::create_dir_all(&out).unwrap();
        let mut j = journal(&w);
        let cases = [
            out.join("a.txt"),
            w.den.join("..").join("elsewhere").join("b.txt"),
            PathBuf::from("c.txt"),
        ];
        for (n, p) in cases.iter().enumerate() {
            let t = tool(&format!("t{n}"), p, None, "x", ToolStatus::Pending);
            j.before(&t, Source::Card);
            assert_eq!(j.source(&t.id, p), None, "{}", p.display());
            assert!(matches!(state(&j, &t), StepState::NoCopy(_)));
        }
        #[cfg(windows)]
        {
            let link = w.den.join("link");
            junction(&link, &out);
            let p = link.join("d.txt");
            let t = tool("tj", &p, None, "x", ToolStatus::Pending);
            j.before(&t, Source::Card);
            assert_eq!(j.source("tj", &p), None);
            assert_eq!(inside(&w.den, &p), Err(Unsafe::Link));
        }
        assert_eq!(inside(&w.den, &w.den.join("sub").join("e.txt")), Ok(()));
    }

    #[test]
    fn copies_keep_to_their_caps_and_the_oldest_go_first() {
        let w = world("caps");
        let caps = Caps {
            file: 10,
            conversation: 25,
            store: STORE_CAP,
        };
        let mut j = Journal::open(&w.undo, &w.den, caps);
        let big = w.den.join("big.txt");
        fs::write(&big, "x".repeat(11)).unwrap();
        let t = tool("tbig", &big, Some("x"), "y", ToolStatus::Pending);
        j.before(&t, Source::Card);
        assert_eq!(j.source("tbig", &big), None, "past the file cap");
        for n in 0..3 {
            let f = w.den.join(format!("{n}.txt"));
            fs::write(&f, "0123456789").unwrap();
            let t = tool(&format!("t{n}"), &f, Some("0"), "1", ToolStatus::Pending);
            j.before(&t, Source::Card);
        }
        assert!(j.stored() <= 25, "{}", j.stored());
        assert_eq!(
            j.source("t0", &w.den.join("0.txt")),
            None,
            "the oldest went"
        );
        assert!(j.source("t2", &w.den.join("2.txt")).is_some());
        assert!(!w.undo.join("0.before").exists());
        let mut t0 = tool(
            "t0",
            &w.den.join("0.txt"),
            Some("0"),
            "1",
            ToolStatus::Completed,
        );
        t0.diffs.clear();
        t0.locations = vec![w.den.join("0.txt").display().to_string()];
        assert_eq!(
            state(&j, &t0),
            StepState::NoCopy(Why::Dropped),
            "it says why"
        );
    }

    /// Past the store's cap, the oldest steps' copies go, across conversations.
    #[test]
    fn all_conversations_keep_to_the_store_cap() {
        let w = world("store-cap");
        let root = w.undo.parent().unwrap().to_path_buf();
        let caps = Caps {
            file: 10,
            conversation: 100,
            store: 25,
        };
        let mut u = Undo::with_caps(root.clone(), caps);
        let ids = ["1".repeat(32), "2".repeat(32), "3".repeat(32)];
        for (n, id) in ids.iter().enumerate() {
            let f = w.den.join(format!("{n}.txt"));
            fs::write(&f, "0123456789").unwrap();
            let t = tool(&format!("t{n}"), &f, Some("0"), "1", ToolStatus::Pending);
            u.journal(id, &w.den).unwrap().before(&t, Source::Card);
            u.trim();
        }
        assert!(
            !root.join(&ids[0]).join("0.before").exists(),
            "the oldest went"
        );
        assert!(root.join(&ids[2]).join("0.before").exists());
        let f0 = w.den.join("0.txt");
        assert_eq!(u.journal(&ids[0], &w.den).unwrap().source("t0", &f0), None);
        // Read back after a restart, it still says why.
        let j = Journal::open(&root.join(&ids[0]), &w.den, caps);
        assert!(j.copies.iter().all(|c| c.evicted));
    }

    /// The adapter sends an overwrite's first diff with `oldText` null: announced after the
    /// write, that is no copy (never "Claude had created it"), and the end decides.
    #[test]
    fn a_late_overwrite_with_no_old_text_is_never_taken_for_a_new_file() {
        let w = world("overwrite");
        let f = w.den.join("notes.txt");
        fs::write(&f, "Claude's\n").unwrap();
        let mut j = journal(&w);
        let t = tool("t1", &f, None, "Claude's\n", ToolStatus::Pending);
        j.before(&t, Source::Pending);
        assert_eq!(j.source("t1", &f), None, "no copy from oldText null");
        let mut end = t.clone();
        end.status = ToolStatus::Completed;
        j.ended(&end, false);
        assert_eq!(state(&j, &end), StepState::NoCopy(Why::Unknown));
        assert_eq!(j.undo("t1"), Err(Refusal::CopyLost { redo: false }));
        assert_eq!(
            fs::read_to_string(&f).unwrap(),
            "Claude's\n",
            "the file stays"
        );
        // The end's diff with the old text decides.
        let mut j = Journal::open(&w.undo.join("b"), &w.den, Caps::default());
        let t = tool("t2", &f, None, "Claude's\n", ToolStatus::Pending);
        j.before(&t, Source::Pending);
        let end = tool(
            "t2",
            &f,
            Some("the user's\n"),
            "Claude's\n",
            ToolStatus::Completed,
        );
        j.settled(&end);
        j.undo("t2").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "the user's\n");
    }

    /// An edit of several places ends with one diff per place: none is reversed alone.
    #[test]
    fn a_diff_of_several_places_makes_no_copy() {
        let w = world("hunks");
        let f = w.den.join("a.txt");
        fs::write(&f, "a\nNEW1\nb\nc\nNEW2\nd\n").unwrap();
        let mut j = journal(&w);
        let mut t = tool(
            "t1",
            &f,
            Some("a\nOLD1\nb"),
            "a\nNEW1\nb",
            ToolStatus::Completed,
        );
        t.diffs.push(Diff {
            path: f.display().to_string(),
            old_text: Some("c\nOLD2\nd".into()),
            new_text: "c\nNEW2\nd".into(),
        });
        j.settled(&t);
        assert_eq!(j.source("t1", &f), None);
        assert_eq!(state(&j, &t), StepState::NoCopy(Why::Unknown));
        // Announced after the write, the same.
        let mut p = t.clone();
        p.id = "t2".into();
        p.status = ToolStatus::Pending;
        j.before(&p, Source::Pending);
        assert_eq!(j.source("t2", &f), None);
    }

    /// A copy equal to the file as written (late, with no diff at the end) is no Undo.
    #[test]
    fn a_copy_equal_to_the_written_file_is_no_undo() {
        let w = world("same");
        let f = w.den.join("big.txt");
        fs::write(&f, "Claude's\n").unwrap();
        let mut j = journal(&w);
        let mut t = tool("t1", &f, None, "x", ToolStatus::Pending);
        t.diffs.clear();
        t.locations = vec![f.display().to_string()];
        j.before(&t, Source::Pending);
        assert_eq!(j.source("t1", &f), Some(Source::Pending));
        t.status = ToolStatus::Completed;
        j.settled(&t);
        assert_eq!(j.source("t1", &f), None);
        assert_eq!(state(&j, &t), StepState::NoCopy(Why::Unknown));
    }

    /// A step of two files whose second can't be written: the first is put back as Claude
    /// left it, and the refusal names the second.
    #[cfg(windows)]
    #[test]
    fn a_step_of_two_files_is_never_left_half_undone() {
        let w = world("half");
        let (a, b) = (w.den.join("a.txt"), w.den.join("b.txt"));
        fs::write(&a, "a1\n").unwrap();
        fs::write(&b, "b1\n").unwrap();
        let mut j = journal(&w);
        let mut t = tool("t1", &a, Some("a1\n"), "a2\n", ToolStatus::Pending);
        t.diffs.push(Diff {
            path: b.display().to_string(),
            old_text: Some("b1\n".into()),
            new_text: "b2\n".into(),
        });
        j.before(&t, Source::Card);
        fs::write(&a, "a2\n").unwrap();
        fs::write(&b, "b2\n").unwrap();
        t.status = ToolStatus::Completed;
        j.settled(&t);
        assert_eq!(state(&j, &t), StepState::Ready);
        let ro = |on: bool| {
            let mut perm = fs::metadata(&b).unwrap().permissions();
            perm.set_readonly(on);
            fs::set_permissions(&b, perm).unwrap();
        };
        ro(true);
        let r = j.undo("t1");
        ro(false);
        assert_eq!(
            r,
            Err(Refusal::WriteFailed {
                redo: false,
                path: b.clone(),
                reason: Reason::Denied
            })
        );
        assert_eq!(fs::read_to_string(&a).unwrap(), "a2\n", "put back");
        assert_eq!(fs::read_to_string(&b).unwrap(), "b2\n");
        j.undo("t1").unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "a1\n");
        assert_eq!(fs::read_to_string(&b).unwrap(), "b1\n");
        assert_eq!(
            j.view(&thread_of(&[t]))["t1"].files,
            2,
            "the words' verbs follow it"
        );
    }

    /// A line a crash cut inside a character skips that line only.
    #[test]
    fn a_cut_line_in_the_journal_skips_only_that_line() {
        let w = world("cut");
        let f = w.den.join("Bücher.txt");
        fs::write(&f, "one\n").unwrap();
        let mut t = tool("t1", &f, Some("one\n"), "two\n", ToolStatus::Pending);
        {
            let mut j = journal(&w);
            j.before(&t, Source::Card);
        }
        // A cut line: the copy line again, torn inside "ü".
        let path = w.undo.join(JOURNAL);
        let line = fs::read(&path).unwrap();
        let at = line.windows(2).position(|x| x == "ü".as_bytes()).unwrap() + 1;
        let mut bytes = line.clone();
        bytes.extend_from_slice(&line[..at]);
        fs::write(&path, bytes).unwrap();
        let mut j = journal(&w);
        assert_eq!(
            j.source("t1", &f),
            Some(Source::Card),
            "the line before stays"
        );
        fs::write(&f, "two\n").unwrap();
        t.status = ToolStatus::Completed;
        j.settled(&t);
        let mut j = journal(&w);
        j.undo("t1").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "one\n");
        assert_eq!(j.next, 1, "the next copy doesn't overwrite 0.before");
    }

    #[test]
    fn forget_removes_the_conversations_copies() {
        let w = world("forget");
        let root = w.undo.parent().unwrap().to_path_buf();
        let id = "0".repeat(32);
        let f = w.den.join("a.txt");
        fs::write(&f, "a").unwrap();
        let mut u = Undo::new(root.clone());
        let t = tool("t1", &f, Some("a"), "b", ToolStatus::Pending);
        u.journal(&id, &w.den).unwrap().before(&t, Source::Card);
        assert!(root.join(&id).join("0.before").exists());
        u.forget(&id).unwrap();
        assert!(!root.join(&id).exists());
        assert!(f.exists(), "the user's file stays");
        assert!(u.journal("../x", &w.den).is_none());
    }

    #[test]
    fn names_say_the_files() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(names(&[p(r"C:\a\hello.txt")]), "hello.txt");
        assert_eq!(names(&[p(r"C:\a\x"), p("C:/b/y")]), "x and y");
        assert_eq!(names(&[p("a"), p("b"), p("c")]), "a and 2 more files");
        assert_eq!(names(&[p("a\u{202E}b")]), "a\\u{202E}b");
    }

    /// Makes `link` a junction to `target` (no admin right needed, unlike a symbolic link).
    #[cfg(windows)]
    pub(crate) fn junction(link: &Path, target: &Path) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, OPEN_EXISTING,
        };
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
        fs::create_dir(link).unwrap();
        let target = hideout_acp::forget::real_path(target);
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
            assert!(h != INVALID_HANDLE_VALUE, "{}", io::Error::last_os_error());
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
            let err = io::Error::last_os_error();
            CloseHandle(h);
            assert!(ok != 0, "junction: {err}");
        }
    }
}
