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
//! | The first `pending` or `in_progress` report of an edit ([`Source::Pending`]), Accept edits and Auto (and Manual's announcement before the card) | Edits that raise no card | No: it races the write. When the report carries a diff and the file already reads as written, the copy is made from the diff instead; at the step's end a copy that equals the file as written while the diff says it changed is dropped as too late. |
//! | The step ends with no copy ([`Source::Diff`]) | A write with no `pending` report | From the diff only: a new file (`oldText` null) when the file is exactly `newText`; a whole-file `oldText`; a fragment when `newText` occurs exactly once. |
//!
//! Not covered: what commands change, edits that raise no card and send no diff, files past
//! [`FILE_CAP`], and files outside the conversation's folder or behind a link (no copy is
//! taken there, and Undo never writes there).
//!
//! **Undo** restores every file of a step only when each still reads as Claude left it (its
//! SHA-256 equals the mark); a file Claude created is removed under the same check. **Redo**
//! writes the copy kept at Undo, under the mirror check. Both write by replacing the file in one
//! move (a temporary file beside it, then `MoveFileExW` with write-through), so a hard link is
//! never written through and a crash never leaves half a file. Both are refused while a reply
//! runs (the app checks that); each refusal says what to do next.
//!
//! **Telling Claude** (Hub decision Q4): the next message starts with one plain note, once
//! ([`Journal::note`], [`Journal::noted`]); an Undo and its Redo before the next message cancel.
//!
//! **Size.** One file's copy is at most [`FILE_CAP`]; a conversation's copies at most
//! [`CONVERSATION_CAP`], the oldest dropped first to make room. [`Undo::forget`] removes a
//! conversation's copies (delete forever, S5).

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
/// The journal's file name in a conversation's undo folder.
pub const JOURNAL: &str = "journal.jsonl";
/// The undo folder's name in the Workbench's data folder.
pub const FOLDER: &str = "undo";

/// How big copies may get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub file: u64,
    pub conversation: u64,
}

impl Default for Caps {
    fn default() -> Caps {
        Caps {
            file: FILE_CAP,
            conversation: CONVERSATION_CAP,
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
    fn of(bytes: Option<&[u8]>) -> State {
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

/// Why an Undo or Redo was refused, for the step's line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The file changed since (Claude's edit, or the Undo); Show file opens it.
    Drift { redo: bool, path: PathBuf },
    /// The file is gone.
    Gone { redo: bool },
    /// A reply runs in this conversation.
    Running { redo: bool },
    /// Windows wouldn't write it, in plain words.
    WriteFailed { redo: bool, reason: String },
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
    /// No copy was kept: no button, a quiet line.
    NoCopy,
}

/// A step's Undo row, as the page draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepView {
    pub state: StepState,
    /// The step's files, shown: "hello.txt", "a.txt and b.txt", "a.txt and 2 more files".
    pub name: String,
    /// The refusal of the last press, if it was refused.
    pub refusal: Option<Refusal>,
}

/// The step lines' words (plan A3 §4.2 J). `engine` is "Claude".
pub mod words {
    pub const UNDO: &str = "Undo";
    pub const REDO: &str = "Redo";
    pub const SHOW: &str = "Show file";

    pub fn undone(name: &str, engine: &str) -> String {
        format!("Undone. {name} is back to how it was before {engine}'s edit.")
    }

    pub fn undone_created(name: &str, engine: &str) -> String {
        format!("Undone. {name} is removed; {engine} had created it.")
    }

    pub fn redone(name: &str, engine: &str) -> String {
        format!("{engine}'s edit to {name} is back.")
    }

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

    pub fn gone(name: &str, engine: &str, redo: bool) -> String {
        if redo {
            format!(
                "{name} is gone, so Redo can't bring {engine}'s edit back. Ask {engine} to make \
                 the edit again."
            )
        } else {
            format!(
                "{name} is gone, so there's nothing to undo. Ask {engine} to make it again if you \
                 need it."
            )
        }
    }

    pub fn running(engine: &str, redo: bool) -> String {
        let press = if redo { "Redo" } else { "Undo" };
        format!(
            "{engine} is still working. Press Stop or wait for the reply to end, then press \
             {press}."
        )
    }

    pub fn no_copy(name: &str, engine: &str) -> String {
        format!(
            "Hideout didn't keep a copy of {name} before this edit, so it can't undo it. Ask \
             {engine} to change it back."
        )
    }

    pub fn write_failed(name: &str, reason: &str, redo: bool) -> String {
        let press = if redo { "Redo" } else { "Undo" };
        format!(
            "Couldn't write {name}: {reason}. Close it in other apps, then press {press} again."
        )
    }
}

/// Why Windows wouldn't write or read a file, in plain words.
pub fn plain_reason(e: &io::Error) -> String {
    use io::ErrorKind::*;
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_ACCESS_DENIED, ERROR_DISK_FULL,
    // ERROR_HANDLE_DISK_FULL
    match (e.raw_os_error(), e.kind()) {
        (Some(32 | 33), _) | (_, ResourceBusy) => "another app has it open".into(),
        (Some(5), _) | (_, PermissionDenied) => "Windows denied access".into(),
        (Some(39 | 112), _) | (_, StorageFull) => "the drive is full".into(),
        (_, ReadOnlyFilesystem) => "the drive is read-only".into(),
        _ => "Windows couldn't write it".into(),
    }
}

/// A file read for a copy or a check.
enum Fetched {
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

fn read_file(path: &Path, cap: u64) -> Fetched {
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

fn lower(p: &Path) -> Vec<String> {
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

/// Writes `bytes` to `path` by replacing it in one move: a new file beside it, synced, then
/// moved over it with write-through. A hard link is replaced, never written through.
fn put_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let tmp = path.with_file_name(format!(
        ".{}.{}.hideout-undo",
        name.to_string_lossy(),
        std::process::id()
    ));
    // A leftover of a crash, if it is a plain file.
    if fs::symlink_metadata(&tmp).is_ok_and(|m| m.is_file()) {
        let _ = fs::remove_file(&tmp);
    }
    let written = (|| {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        crate::store::replace_file(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// `text` with `\n` written as `\r\n`, when the file uses those and the diff doesn't.
fn crlf(text: &str, file: &str) -> Option<String> {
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

fn same_path(a: &Path, b: &Path) -> bool {
    lower(a) == lower(b)
}

fn diff_for<'a>(tool: &'a ToolCall, path: &Path) -> Option<&'a Diff> {
    tool.diffs
        .iter()
        .find(|d| same_path(Path::new(&d.path), path))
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
        };
        if let Ok(text) = fs::read_to_string(dir.join(JOURNAL)) {
            for l in text.lines() {
                if let Ok(v) = serde_json::from_str::<Value>(l) {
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
        let seq = self.copies[i].seq;
        if let Err(e) = self.write(json!({"kind": "dropped", "seq": seq})) {
            log::info!("workbench: undo journal: {e}");
        }
        self.copies[i].dropped = true;
        for what in ["before", "after"] {
            let _ = fs::remove_file(self.file(seq, what));
        }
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
            let Some(i) = self
                .copies
                .iter()
                .position(|c| !c.dropped && c.tool != keep && c.stored() > 0)
            else {
                return Err(io::Error::new(io::ErrorKind::FileTooLarge, "no room"));
            };
            self.drop_copy(i);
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
        // there, when it can.
        if source == Source::Pending {
            if let (Some(d), Some(cur)) = (diff_for(tool, path), bytes.as_deref()) {
                if written_already(d, cur) {
                    let before = from_diff(d, cur).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "written before the copy")
                    })?;
                    return self.keep(&tool.id, path, before, Source::Diff);
                }
            }
        }
        self.keep(&tool.id, path, bytes, source)
    }

    /// The step ended: completed, each file's mark as Claude left it (a copy from the diff
    /// first, where none was taken); failed, its copies go.
    pub fn settled(&mut self, tool: &ToolCall) {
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
                    if let Err(e) = self.mark(tool, &p) {
                        log::info!("workbench: no undo for {}: {e}", p.display());
                    }
                }
            }
            _ => {}
        }
    }

    fn mark(&mut self, tool: &ToolCall, path: &Path) -> io::Result<()> {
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
        let diff = diff_for(tool, path);
        let i = match i {
            // A copy equal to the file as written, while the diff says it changed, was taken
            // too late: the diff is the better source.
            Some(i)
                if self.copies[i].before == after
                    && diff.is_some_and(|d| d.old_text.as_deref() != Some(&d.new_text)) =>
            {
                self.drop_copy(i);
                None
            }
            i => i,
        };
        let i = match i {
            Some(i) => i,
            None => {
                let (Some(d), Some(cur)) = (diff, current.as_deref()) else {
                    return Err(refuse("no copy and no diff to make one"));
                };
                let before = from_diff(d, cur).ok_or_else(|| refuse("the diff can't say"))?;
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

    /// The Undo rows of `thread`'s completed steps that changed files (or that have copies),
    /// by tool call id.
    pub fn view(&self, thread: &Thread) -> HashMap<String, StepView> {
        let mut out = HashMap::new();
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
            let Item::Tool(line) = t else { continue };
            if line.status != ToolStatus::Completed {
                continue;
            }
            let tool = match asked.get(line.id.as_str()) {
                Some(card) if !line.kind.changes_files() => *card,
                _ => line,
            };
            let copies = self.live(&tool.id);
            let mut paths: Vec<PathBuf> = copies.iter().map(|c| c.path.clone()).collect();
            if paths.is_empty() && tool.kind.changes_files() {
                paths = tool.paths().into_iter().map(PathBuf::from).collect();
            }
            if paths.is_empty() {
                continue;
            }
            let state = if !self.complete(tool) {
                StepState::NoCopy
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
                        reason: plain_reason(&e),
                    })
                }
            };
            let Some(want) = want(c) else {
                return Err(drift());
            };
            if state != want {
                return Err(if state == State::Absent {
                    Refusal::Gone { redo }
                } else {
                    drift()
                });
            }
            now.push(bytes);
        }
        Ok(now)
    }

    /// Undo of `tool`'s step: each file back to its copy, only where it still reads as Claude
    /// left it. Claude's version is kept for Redo first. False: it was undone already (a press
    /// on a page drawn before), and nothing was done.
    pub fn undo(&mut self, tool: &str) -> Result<bool, Refusal> {
        let copies: Vec<Copy> = self.live(tool).into_iter().cloned().collect();
        if copies.is_empty() || copies.iter().any(|c| c.after.is_none()) {
            return Err(Refusal::Gone { redo: false });
        }
        if self.undone.contains(tool) {
            return Ok(false);
        }
        let now = self.check(&copies, false, |c| c.after.clone())?;
        // Claude's version, for Redo: kept when there's room; without it, Undo still works.
        let mut kept = Vec::new();
        for (c, bytes) in copies.iter().zip(&now) {
            let Some(b) = bytes else { continue };
            let ok = self.room(b.len() as u64, tool).is_ok()
                && self.ensure_dir().is_ok()
                && write_synced(&self.file(c.seq, "after"), b).is_ok();
            if ok {
                kept.push(c.seq);
            }
        }
        let written = self.restore(&copies, false, |j, c| match c.before {
            State::Absent => Ok(None),
            State::File { .. } => fs::read(j.file(c.seq, "before")).map(Some),
        });
        if let Err(r) = written {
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
            return Err(Refusal::Gone { redo: true });
        }
        self.check(&copies, true, |c| Some(c.before.clone()))?;
        self.restore(&copies, true, |j, c| match c.after {
            Some(State::File { .. }) => fs::read(j.file(c.seq, "after")).map(Some),
            _ => Ok(None),
        })?;
        if let Err(e) = self.write(json!({"kind": "redo", "tool": tool})) {
            log::warn!("workbench: undo journal: {e}");
        }
        self.done(tool, true);
        Ok(true)
    }

    /// Writes each file of `copies` as `bytes_of` says (None: removed), checked again just
    /// before each write.
    fn restore(
        &self,
        copies: &[Copy],
        redo: bool,
        bytes_of: impl Fn(&Journal, &Copy) -> io::Result<Option<Vec<u8>>>,
    ) -> Result<(), Refusal> {
        let failed = |e: &io::Error| Refusal::WriteFailed {
            redo,
            reason: plain_reason(e),
        };
        for c in copies {
            if inside(&self.folder, &c.path).is_err() {
                return Err(Refusal::Drift {
                    redo,
                    path: c.path.clone(),
                });
            }
            let bytes = bytes_of(self, c).map_err(|e| failed(&e))?;
            let r = match bytes {
                Some(b) => {
                    let want = if redo {
                        c.after.clone().unwrap_or(State::Absent)
                    } else {
                        c.before.clone()
                    };
                    if State::of(Some(&b)) != want {
                        // The kept copy isn't what was kept: never written.
                        return Err(Refusal::Gone { redo });
                    }
                    put_file(&c.path, &b)
                }
                None => match fs::remove_file(&c.path) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                    r => r,
                },
            };
            r.map_err(|e| failed(&e))?;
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
                .flat_map(|u| u.paths.iter().map(|p| p.display().to_string()))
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
        self.open.remove(id);
        if !crate::store::id_ok(id) {
            return Ok(());
        }
        let dir = self.dir(id);
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(m) if is_link(&m) => fs::remove_dir(&dir),
            Ok(_) => fs::remove_dir_all(&dir),
        }
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(state(&j, &tc), StepState::NoCopy);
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
        assert_eq!(j.undo("tb"), Err(Refusal::Gone { redo: false }));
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
            format!(
                "Note from Hideout: the user undid your edit to {}.",
                f.display()
            )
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
            assert_eq!(state(&j, &t), StepState::NoCopy);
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
