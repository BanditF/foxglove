//! (F6 S4) The copy of the Workbench's old folder (`<hub>\workbench`) into the data root the
//! hub hands (`HIDEOUT_DATA_ROOT`), done before the store opens.
//!
//! The rules, in the order they are checked (plan `f6-data-root-plan.md` section 3):
//! - The root's `conversations.lock` is taken first and handed back in [`Run`], to be kept up to
//!   the store's open: nothing below is decided on a stale read, and no second Workbench can
//!   clean a finished copy. A held lock with a marker means the root is used (the store then
//!   opens read-only); without one the old folder is used.
//! - A link anywhere in a root that already exists is refused (the old folder is used).
//! - A `migrated.json` marker in the root is final: the root is used, the old folder is ignored.
//! - A folder that can't be read is never "empty": an unreadable old folder is used as the live
//!   one and logged, whatever the root holds. A root with a `migrating.partial` sentinel and no
//!   marker is a torn copy and is never opened as the store.
//! - No data in the (readable) old folder and no torn copy: nothing to copy, the root is used.
//! - A root inside the old folder, or the old folder inside the root, is refused.
//! - Data in the root without a marker and without the sentinel: both folders hold data. Nothing
//!   is guessed or copied; the old folder stays live until the user resolves it. The root gets a
//!   `migration-skipped.txt` note saying so, and the Workbench logs a line at every start and
//!   shows a note on its page ([`Note`]).
//! - A held `conversations.lock` of the old folder: another Workbench is alive; the old folder
//!   is used this run and the copy is tried again at the next start.
//! - A link in the old tree: not followed, copy skipped, old folder used.
//! - Else the sentinel is written, the whole old tree is copied (`name.tmp`, then a rename, per
//!   file; streamed, so memory is bounded), every copy is read back and compared by length and
//!   SHA-256, the old tree is listed again (paths, lengths, mtimes) to see it did not change
//!   meanwhile, and only then `migrated.json` is written, last and atomically, and the sentinel
//!   removed. A torn copy is cleaned (sentinel last) and redone; a mismatch, a changed source or
//!   an I/O error removes the partial copy and keeps the old folder in use.
//! - The copy never deletes, moves or writes anything in the old folder (a lock file that is
//!   missing is not made there either). The one later write there is a deleted conversation's
//!   own: its files, and its entry in the list (and the copies of it), taken out by
//!   [`crate::delete::cleanup`], which records the list's new fingerprint in the marker first.
//! - A marker is final, but it is not blind: at every start, once, the old folder's
//!   `conversations.json` is compared with what the marker recorded of it at copy time
//!   (`old_index`: length, modified time, SHA-256), so a clock set back, or a restored identical
//!   list, changes nothing. A marker without that field (or with one that does not parse) falls
//!   back to the list's date against the marker file's date. If it changed (an older
//!   Workbench ran on the old folder after the copy, e.g. after a downgrade), the root is still
//!   used, nothing is copied or merged, the start is logged and the page says some conversations
//!   are not listed ([`Outcome::RootOldNewer`]). A missing index, or any read error, says
//!   nothing (the error is logged). Only file dates are read; nothing is written there.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// The marker of a finished copy. Written last.
pub const MARKER: &str = "migrated.json";
/// Present in the root from the first copied byte until the marker exists.
pub const PARTIAL: &str = "migrating.partial";
/// Written in the root when both folders hold data (which one is live, and why).
pub const NOTE: &str = "migration-skipped.txt";
const LOCK: &str = "conversations.lock";
const INDEX: &str = "conversations.json";

/// Why the old folder keeps being used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// Both folders hold data and there is no marker.
    BothHaveData,
    /// A Workbench holds the old folder's lock.
    OldLocked,
    /// A Workbench holds the root's lock (and no copy is finished).
    RootLocked,
    /// A link in the old tree or in the root (not followed).
    Link(PathBuf),
    /// A copy did not read back the same (the partial copy is removed).
    Mismatch(PathBuf),
    /// The old tree changed while it was copied (the partial copy is removed).
    Changed,
    /// A torn copy is in the root and the old folder is empty or gone: nothing to copy from, and
    /// the torn root is not opened (the old, empty folder is).
    Torn,
    /// Any other failure: an unreadable folder, a nested pair, an I/O error.
    Failed(String),
}

/// What the page says about the folder in use (see the Workbench page). `None` from
/// [`Outcome::note`] means nothing to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// Both folders hold data; only the old one is shown.
    Both,
    /// The root is used, but the old folder holds newer conversations (an older Workbench).
    OldNewer,
    /// The copy was skipped and the old folder is used; nothing is hidden.
    Kept,
    /// A torn copy was refused; its conversations are not shown.
    Torn,
}

/// What [`run`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to copy (no old data), or the marker was already there.
    Root,
    /// The marker was there and the root is used, but the old folder's conversation list is
    /// newer than the marker (an older Workbench wrote to it afterwards). Not read or copied.
    RootOldNewer,
    /// The old tree is now in the root, verified, marker written.
    Migrated { files: usize, bytes: u64 },
    /// Use the old folder this run.
    Old(Keep),
    /// Test seam only: the run was stopped as if the process died.
    #[cfg(test)]
    Killed,
}

impl Outcome {
    /// Whether the store opens on the root.
    pub fn uses_root(&self) -> bool {
        matches!(
            self,
            Outcome::Root | Outcome::RootOldNewer | Outcome::Migrated { .. }
        )
    }

    /// What the page should say, if anything.
    pub fn note(&self) -> Option<Note> {
        match self {
            Outcome::RootOldNewer => Some(Note::OldNewer),
            Outcome::Old(Keep::BothHaveData) => Some(Note::Both),
            Outcome::Old(Keep::Torn) => Some(Note::Torn),
            // No folder is opened for this one (the Workbench exits), so no page.
            Outcome::Old(Keep::RootLocked) => None,
            Outcome::Old(_) => Some(Note::Kept),
            _ => None,
        }
    }

    /// One log line, `None` when there is nothing to say.
    pub fn line(&self) -> Option<String> {
        Some(match self {
            Outcome::Root => return None,
            #[cfg(test)]
            Outcome::Killed => return None,
            Outcome::RootOldNewer => {
                "the old data folder changed after the copy (an older Workbench?); it is not read, and its newer conversations are not listed"
                    .to_string()
            }
            Outcome::Migrated { files, bytes } => format!(
                "copied the old data folder into the data root ({files} files, {bytes} bytes; the old folder is kept)"
            ),
            Outcome::Old(k) => format!(
                "keeping the old data folder: {}",
                match k {
                    Keep::BothHaveData => format!(
                        "both folders hold data and nothing was copied (see {NOTE} in the data root)"
                    ),
                    Keep::OldLocked => "another Workbench holds the old folder".to_string(),
                    Keep::RootLocked => "another Workbench holds the data root".to_string(),
                    Keep::Link(p) => format!("a link in it ({}) is not followed", p.display()),
                    Keep::Mismatch(p) => format!("{} did not read back the same", p.display()),
                    Keep::Changed => "it changed while it was copied".to_string(),
                    Keep::Torn => {
                        "the data root holds a torn copy and the old data folder is empty"
                            .to_string()
                    }
                    Keep::Failed(e) => e.clone(),
                }
            ),
        })
    }
}

/// The result of [`run`]: what to open, and the root's lock when the root is to be opened (keep
/// it up to the store's open; see `Store::open_holding`).
pub struct Run {
    pub outcome: Outcome,
    pub lock: Option<File>,
}

/// A point of the run, for the test seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
enum Step {
    /// The sentinel is written.
    Sentinel,
    /// The n-th file (copy order) is copied; the path is the copy.
    Copy(usize),
    /// The n-th copy is read back and found good.
    Verify(usize),
    /// Everything is verified, the source is not yet listed again.
    Verified,
    /// The marker is written, the sentinel not yet removed.
    Marker,
    /// An entry of a torn root is removed (the n-th).
    Clean(usize),
}

/// Test seams: called at each [`Step`] with the path concerned; `false` stops the run as if the
/// process died (nothing is cleaned up, no lock is kept).
#[cfg(test)]
struct Seams<'a> {
    step: &'a dyn Fn(Step, &Path) -> bool,
}
#[cfg(not(test))]
struct Seams<'a>(std::marker::PhantomData<&'a ()>);

impl Seams<'_> {
    fn none() -> Seams<'static> {
        #[cfg(test)]
        {
            Seams { step: &|_, _| true }
        }
        #[cfg(not(test))]
        {
            Seams(std::marker::PhantomData)
        }
    }
    /// Whether the run dies here (never outside tests).
    fn dies(&self, _s: Step, _p: &Path) -> bool {
        #[cfg(test)]
        {
            !(self.step)(_s, _p)
        }
        #[cfg(not(test))]
        {
            false
        }
    }
}

/// Copies `old` into `root` when the rules allow it, and says which folder to open.
pub fn run(root: &Path, old: &Path) -> Run {
    run_with(root, old, &Seams::none())
}

/// What the Workbench opens (the binary's wiring, testable): the folder, with the root's lock
/// when it is the root, or a reason to open nothing.
pub enum Choice {
    /// `note` is what the page says about the folder (see [`Outcome::note`]).
    Open {
        dir: PathBuf,
        lock: Option<File>,
        note: Option<Note>,
    },
    Refuse(String),
}

/// [`run`] for the binary: `old` is `None` when no hub folder is known (then a torn root is
/// refused all the same, and any other outcome but "use the root" has no folder to fall to).
/// A Workbench that lost the root's lock before a copy was finished opens nothing: the other
/// one is copying into the root, and this one on the old folder would write where nobody
/// reads once the copy is done. It exits with a message and the hub starts it again.
pub fn choose(root: &Path, old: Option<&Path>) -> (Choice, Option<String>) {
    let none;
    let (o, known) = match old {
        Some(o) => (o, true),
        None => {
            // A sibling that is never made: "no old folder", for the same rules.
            none = root.with_file_name(format!(
                "{}.no-old-folder",
                root.file_name().unwrap_or_default().to_string_lossy()
            ));
            (none.as_path(), false)
        }
    };
    let run = run(root, o);
    let line = run.outcome.line();
    let note = run.outcome.note();
    let choice = if run.outcome.uses_root() {
        Choice::Open {
            dir: root.to_path_buf(),
            lock: run.lock,
            note,
        }
    } else if !known {
        Choice::Refuse(format!(
            "no folder to open: the data root can't be used and no old folder is known ({})",
            line.clone().unwrap_or_default()
        ))
    } else if run.outcome == Outcome::Old(Keep::RootLocked) {
        Choice::Refuse(
            "another Workbench is using the data root and has not finished it; not opening the old folder beside it (start again)"
                .into(),
        )
    } else {
        Choice::Open {
            dir: o.to_path_buf(),
            lock: None,
            note,
        }
    };
    (choice, line)
}

/// Opens the store of a [`Choice::Open`]: read-only when the note says an unfinished copy sits
/// in the root and the old folder is the one opened. A file written in the old folder then would
/// make the next start copy over, and wipe, the unfinished copy.
pub fn open_store(
    dir: &Path,
    lock: Option<File>,
    note: Option<Note>,
    replace: crate::store::Replace,
) -> (crate::store::Store, crate::store::Opened) {
    if note == Some(Note::Torn) {
        crate::store::Store::open_unfinished(dir, replace)
    } else {
        crate::store::Store::open_holding(dir, replace, lock)
    }
}

fn keep(k: Keep) -> Run {
    Run {
        outcome: Outcome::Old(k),
        lock: None,
    }
}

fn run_with(root: &Path, old: &Path, seams: &Seams) -> Run {
    let (lroot, lold) = (long(root), long(old));
    // Before anything is made: a root in the old folder (or the old folder in the root) would
    // be written into the old folder, or copy itself. Compared as text, case-blind.
    let norm = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let (nr, no) = (norm(&lroot), norm(&lold));
    if nr.starts_with(&no) || no.starts_with(&nr) {
        return keep(Keep::Failed(
            "the data root and the old data folder are nested".into(),
        ));
    }
    if !lroot.exists() {
        // The root is made private (the hub makes it too; this is for a hub that did not).
        if let Err(e) = hideout_acl::create_private_dir_all(root) {
            return keep(Keep::Failed(format!("the data root can't be made ({e})")));
        }
    }
    // The same by resolved path (a junction as the root itself), before the lock file is made.
    if let (Ok(r), Ok(o)) = (fs::canonicalize(&lroot), fs::canonicalize(&lold)) {
        if r.starts_with(&o) || o.starts_with(&r) {
            return keep(Keep::Failed(
                "the data root and the old data folder are nested".into(),
            ));
        }
    }
    // The root's lock first: everything below is read under it.
    let Some(root_lock) = crate::store::lock(root) else {
        // Another Workbench is on the root. A finished copy, or nothing to copy, means it is
        // the root's own; else it may be copying, and this one waits on the old folder.
        let done = lroot.join(MARKER).is_file()
            || (!lroot.join(PARTIAL).exists() && matches!(has_data(&lold, &[LOCK]), Ok(false)));
        return if done {
            Run {
                outcome: Outcome::Root,
                lock: None,
            }
        } else {
            keep(Keep::RootLocked)
        };
    };
    let outcome = decide(root, old, &lroot, &lold, seams);
    let lock = outcome.uses_root().then_some(root_lock);
    Run { outcome, lock }
}

/// The old conversation list as it was when the copy was made (the marker's `old_index`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct OldIndex {
    len: u64,
    modified_ms: u64,
    sha256: String,
}

/// The most the check reads of the old list (the copy itself is not capped; this is only a read
/// at every start).
const INDEX_CAP: u64 = 64 * 1024 * 1024;

/// The recorded fingerprint, from the marker's parsed text. `None`: no field (an older marker),
/// or one that is not what this writes (logged; the date check then stands in).
fn recorded_index(marker: &serde_json::Value) -> Option<OldIndex> {
    let v = marker.get("old_index")?;
    let parsed = (|| {
        let o = v.as_object()?;
        let sha = o.get("sha256")?.as_str()?;
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(OldIndex {
            len: o.get("len")?.as_u64()?,
            modified_ms: o.get("modified_ms")?.as_u64()?,
            sha256: sha.to_ascii_lowercase(),
        })
    })();
    if parsed.is_none() {
        eprintln!(
            "{}: the marker's old_index is not usable; the list's date is compared instead",
            crate::service::ID
        );
    }
    parsed
}

fn modified_ms(m: &fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// SHA-256 of a plain file of at most `cap` bytes (never reads more); `Ok(None)`: no such file.
fn capped_sha(p: &Path, cap: u64) -> io::Result<Option<(u64, [u8; 32])>> {
    let f = match File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !f.metadata()?.is_file() {
        return Err(io::Error::other("the old list is not a plain file"));
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    let mut f = f.take(cap + 1);
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        len += n as u64;
    }
    if len > cap {
        return Err(io::Error::other("the old list is too big to compare"));
    }
    Ok(Some((len, h.finalize().into())))
}

/// Whether the old list differs from the recorded one: another length, or (same length, other
/// time) other bytes. The same length and time is the same file without a read. Dates are never
/// compared with each other, so a clock change cannot hide a change, and a restored identical
/// list (any date) is not one. A missing list is "not changed".
fn old_differs(lold: &Path, rec: &OldIndex) -> io::Result<bool> {
    let m = match fs::metadata(lold.join(INDEX)) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if m.len() != rec.len {
        return Ok(true);
    }
    if modified_ms(&m) == rec.modified_ms {
        return Ok(false);
    }
    Ok(match capped_sha(&lold.join(INDEX), INDEX_CAP)? {
        None => false,
        Some((len, h)) => len != rec.len || hex(h) != rec.sha256,
    })
}

/// Whether the old folder's conversation list was changed after the copy (the one check at
/// start). With the marker's `old_index`: by its fingerprint (see [`old_differs`]). Without
/// one: the list's date against the marker file's date, with slack for clocks and copies that
/// end within the same moment (this one a set-back clock can defeat). A missing list is "not
/// newer". Nothing is written there.
fn old_is_newer(lroot: &Path, lold: &Path) -> io::Result<bool> {
    const SLACK: std::time::Duration = std::time::Duration::from_secs(2);
    let marker = lroot.join(MARKER);
    let text = crate::context::read_capped(&marker)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    if let Some(rec) = text.as_ref().and_then(recorded_index) {
        return old_differs(lold, &rec);
    }
    let old = match fs::metadata(lold.join(INDEX)) {
        Ok(m) => m.modified()?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let marked = fs::metadata(&marker)?.modified()?;
    Ok(old > marked + SLACK)
}

fn decide(root: &Path, old: &Path, lroot: &Path, lold: &Path, seams: &Seams) -> Outcome {
    let failed = |e: String| Outcome::Old(Keep::Failed(e));
    // A finished copy wins over everything below, a link added to the root later included: the
    // folder in use must not flip back to the old one.
    if lroot.join(MARKER).is_file() {
        // A sentinel left by a crash after the marker is harmless; tidy it.
        let _ = fs::remove_file(lroot.join(PARTIAL));
        return match old_is_newer(lroot, lold) {
            Ok(true) => Outcome::RootOldNewer,
            Ok(false) => Outcome::Root,
            Err(e) => {
                // Said in the log only: the page never claims "everything is here".
                eprintln!(
                    "{}: could not compare the old data folder with the copy: {e}",
                    crate::service::ID
                );
                Outcome::Root
            }
        };
    }
    // Before a copy: nothing is written through, or deleted behind, a link in the root.
    match find_link(lroot) {
        Ok(None) => {}
        Ok(Some(p)) => return Outcome::Old(Keep::Link(p)),
        Err(e) => return failed(format!("the data root can't be read ({e})")),
    }
    let torn = lroot.join(PARTIAL).exists();
    // An unreadable old folder is never "empty": it stays the live one.
    let old_has = match has_data(lold, &[LOCK]) {
        Ok(b) => b,
        Err(e) => return failed(format!("the old data folder can't be read ({e})")),
    };
    if !old_has {
        if torn {
            return Outcome::Old(Keep::Torn);
        }
        // Nothing to copy: the root is the live folder. The marker says so to every reader
        // (recall, the tools), which look at nothing else.
        return match write_marker(lroot, None, 0, 0, &Sha256::new().finalize().into(), None) {
            Ok(()) => Outcome::Root,
            Err(e) => failed(format!("the data root can't be marked ({e})")),
        };
    }
    let root_has = match has_data(lroot, &[LOCK, MARKER, PARTIAL, NOTE]) {
        Ok(b) => b,
        Err(e) => return failed(format!("the data root can't be read ({e})")),
    };
    if !torn && root_has {
        let text = format!(
            "Both data folders hold conversations and nothing was copied.\r\n\
             The Workbench keeps using the old folder:\r\n  {}\r\n\
             The conversations in this folder are not shown until the two are reconciled:\r\n  {}\r\n",
            old.display(),
            root.display()
        );
        let _ = fs::write(lroot.join(NOTE), text);
        return Outcome::Old(Keep::BothHaveData);
    }
    // The old folder's lock is taken only when its file exists (no Workbench ever ran without
    // making it), so that the old folder is not written to.
    let _old_lock = if lold.join(LOCK).exists() {
        match crate::store::lock(old) {
            Some(f) => Some(f),
            None => return Outcome::Old(Keep::OldLocked),
        }
    } else {
        None
    };
    let tree = match walk(lold) {
        Ok(t) => t,
        Err(Walk::Link(p)) => return Outcome::Old(Keep::Link(p)),
        Err(Walk::Io(e)) => return failed(format!("the old data folder can't be read ({e})")),
    };
    if torn {
        match clean(lroot, seams) {
            Ok(true) => return kill(),
            Ok(false) => {}
            Err(e) => return failed(format!("a torn copy can't be cleaned ({e})")),
        }
    }
    match copy_all(lroot, lold, old, &tree, seams) {
        Ok(Done::Finished { files, bytes }) => {
            let _ = fs::remove_file(lroot.join(NOTE));
            Outcome::Migrated { files, bytes }
        }
        Ok(Done::Died) => kill(),
        Err(why) => {
            // Never leave a partial copy that could be taken for data.
            let _ = clean(lroot, &Seams::none());
            Outcome::Old(why)
        }
    }
}

#[cfg(test)]
fn kill() -> Outcome {
    Outcome::Killed
}
#[cfg(not(test))]
fn kill() -> Outcome {
    unreachable!("only a test seam stops a run")
}

enum Done {
    Finished { files: usize, bytes: u64 },
    Died,
}

#[derive(Debug, PartialEq, Eq)]
struct File1 {
    rel: PathBuf,
    len: u64,
    mtime: Option<SystemTime>,
}

#[derive(Debug, PartialEq, Eq)]
struct Tree {
    dirs: Vec<PathBuf>,
    /// The index last.
    files: Vec<File1>,
}

enum Walk {
    Link(PathBuf),
    Io(io::Error),
}

fn walk(base: &Path) -> Result<Tree, Walk> {
    if is_link(base) {
        return Err(Walk::Link(base.to_path_buf()));
    }
    let mut tree = Tree {
        dirs: Vec::new(),
        files: Vec::new(),
    };
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for e in fs::read_dir(base.join(&rel)).map_err(Walk::Io)? {
            let e = e.map_err(Walk::Io)?;
            let r = rel.join(e.file_name());
            let m = fs::symlink_metadata(e.path()).map_err(Walk::Io)?;
            if is_link_meta(&m) {
                return Err(Walk::Link(r));
            }
            if m.is_dir() {
                tree.dirs.push(r.clone());
                stack.push(r);
            } else if r == Path::new(LOCK) {
                // The lock is a held handle, not data.
            } else {
                tree.files.push(File1 {
                    rel: r,
                    len: m.len(),
                    mtime: m.modified().ok(),
                });
            }
        }
    }
    tree.dirs.sort();
    tree.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    if let Some(i) = tree.files.iter().position(|f| f.rel == Path::new(INDEX)) {
        let idx = tree.files.remove(i);
        tree.files.push(idx);
    }
    Ok(tree)
}

fn copy_all(
    root: &Path,
    old: &Path,
    old_shown: &Path,
    tree: &Tree,
    seams: &Seams,
) -> Result<Done, Keep> {
    let fail = |e: io::Error| Keep::Failed(format!("the copy failed ({e})"));
    // The sentinel first: from here on a folder with data and no marker is a torn copy of ours.
    fs::write(root.join(PARTIAL), b"copy in progress\n").map_err(fail)?;
    if seams.dies(Step::Sentinel, root) {
        return Ok(Done::Died);
    }
    for d in &tree.dirs {
        fs::create_dir_all(root.join(d)).map_err(fail)?;
    }
    let mut sums = Vec::with_capacity(tree.files.len());
    let mut bytes = 0u64;
    for (i, f) in tree.files.iter().enumerate() {
        let to = root.join(&f.rel);
        let (len, hash) = copy_file(&old.join(&f.rel), &to).map_err(fail)?;
        bytes += len;
        sums.push((f.rel.clone(), len, hash));
        if seams.dies(Step::Copy(i), &to) {
            return Ok(Done::Died);
        }
    }
    // Read every copy back (a fresh read, not the bytes still in memory).
    let mut tree_hash = Sha256::new();
    for (i, (rel, len, hash)) in sums.iter().enumerate() {
        let to = root.join(rel);
        let (l2, h2) = hash_file(&to).map_err(fail)?;
        if (l2, h2) != (*len, *hash) {
            return Err(Keep::Mismatch(rel.clone()));
        }
        tree_hash.update(
            format!(
                "{}\0{}\0{}\n",
                rel.to_string_lossy().replace('\\', "/"),
                len,
                hex(*hash)
            )
            .as_bytes(),
        );
        if seams.dies(Step::Verify(i), &to) {
            return Ok(Done::Died);
        }
    }
    if seams.dies(Step::Verified, root) {
        return Ok(Done::Died);
    }
    // The source must be what it was when the copy began.
    match walk(old) {
        Ok(again) if &again == tree => {}
        Ok(_) => return Err(Keep::Changed),
        Err(Walk::Link(p)) => return Err(Keep::Link(p)),
        Err(Walk::Io(e)) => return Err(fail(e)),
    }
    // The old list as it was copied (the source was checked unchanged just above, and the copy
    // was read back equal): what the check at every start compares the old folder's list with.
    let old_index = tree
        .files
        .iter()
        .zip(&sums)
        .find(|(f, _)| f.rel == Path::new(INDEX))
        .map(|(f, (_, len, hash))| OldIndex {
            len: *len,
            modified_ms: f.mtime.map_or(0, |t| {
                t.duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64)
            }),
            sha256: hex(*hash),
        });
    // Last: with the marker the root is final.
    write_marker(
        root,
        Some(old_shown),
        sums.len(),
        bytes,
        &tree_hash.finalize().into(),
        old_index,
    )
    .map_err(fail)?;
    if seams.dies(Step::Marker, root) {
        return Ok(Done::Died);
    }
    // A stale sentinel after a crash here is harmless: the marker is checked first.
    let _ = fs::remove_file(root.join(PARTIAL));
    Ok(Done::Finished {
        files: sums.len(),
        bytes,
    })
}

/// The marker, atomically (`from` is `null` when there was nothing to copy).
fn write_marker(
    root: &Path,
    from: Option<&Path>,
    files: usize,
    bytes: u64,
    tree: &[u8; 32],
    old_index: Option<OldIndex>,
) -> io::Result<()> {
    let mut marker = serde_json::json!({
        "from": from.map(|p| p.to_string_lossy().into_owned()),
        "at": crate::store::now_ms(),
        "files": files,
        "bytes": bytes,
        "tree_sha256": hex(*tree),
    });
    // Additive: a marker without it is compared by dates, as before.
    if let Some(i) = old_index {
        marker["old_index"] = serde_json::json!({
            "len": i.len,
            "modified_ms": i.modified_ms,
            "sha256": i.sha256,
        });
    }
    let text = serde_json::to_vec_pretty(&marker).map_err(io::Error::other)?;
    hideout_acl::write_replace(&root.join(MARKER), &text)
}

/// (#2123 L3e) Whether the old folder's list is as the marker recorded it (by its fingerprint,
/// or by its date for a marker without one). `false` when it differs or can't be compared: then
/// nothing is recorded, and the start's note about a newer older folder stays true.
pub fn old_unchanged(root: &Path, old: &Path) -> bool {
    old_is_newer(root, old).is_ok_and(|newer| !newer)
}

/// (#2123 L3e) Before the old folder's list is written as `bytes`: the marker's `old_index` is
/// those bytes (length and SHA-256; the date is set to 0 so the bytes are compared, and the
/// real date follows with [`record_old_index`]). A marker without `old_index` gets one.
pub fn record_old_list(root: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = root.join(MARKER);
    let mut marker: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    marker["old_index"] = serde_json::json!({
        "len": bytes.len() as u64,
        "modified_ms": 0u64,
        "sha256": hex(Sha256::digest(bytes).into()),
    });
    let text = serde_json::to_vec_pretty(&marker).map_err(io::Error::other)?;
    hideout_acl::write_replace(&path, &text)
}

/// (#2123 L3e) After an entry was taken out of the old folder's list, the marker's `old_index`
/// is that list as it is now, so the next start doesn't read the edit as "the old folder is
/// newer". A marker without `old_index` stays as it is.
pub fn record_old_index(root: &Path, old: &Path) -> io::Result<()> {
    let path = root.join(MARKER);
    let mut marker: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if marker.get("old_index").is_none() {
        return Ok(());
    }
    let p = old.join(INDEX);
    let Some((len, hash)) = capped_sha(&p, INDEX_CAP)? else {
        return Ok(());
    };
    marker["old_index"] = serde_json::json!({
        "len": len,
        "modified_ms": modified_ms(&fs::metadata(&p)?),
        "sha256": hex(hash),
    });
    let text = serde_json::to_vec_pretty(&marker).map_err(io::Error::other)?;
    hideout_acl::write_replace(&path, &text)
}

/// Copies `from` to `to` through `to.tmp` and a rename, streaming; returns length and SHA-256.
fn copy_file(from: &Path, to: &Path) -> io::Result<(u64, [u8; 32])> {
    let mut tmp = to.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut src = File::open(from)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    // A leftover of a dead run is replaced, never followed or appended to.
    hideout_acl::write_temp_then(
        &tmp,
        |dst| loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            h.update(&buf[..n]);
            dst.write_all(&buf[..n])?;
            len += n as u64;
        },
        |tmp| crate::store::replace_file(tmp, to),
    )?;
    Ok((len, h.finalize().into()))
}

fn hash_file(p: &Path) -> io::Result<(u64, [u8; 32])> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok((len, h.finalize().into()));
        }
        h.update(&buf[..n]);
        len += n as u64;
    }
}

fn hex(b: [u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Removes everything in `root` but the lock file, the sentinel last (a crash in between leaves
/// a root that is still known to be torn). `Ok(true)`: a test seam stopped it.
fn clean(root: &Path, seams: &Seams) -> io::Result<bool> {
    let mut n = 0;
    for e in fs::read_dir(root)? {
        let e = e?;
        let name = e.file_name();
        if name == LOCK || name == PARTIAL {
            continue;
        }
        if e.file_type()?.is_dir() {
            fs::remove_dir_all(e.path())?;
        } else {
            fs::remove_file(e.path())?;
        }
        if seams.dies(Step::Clean(n), root) {
            return Ok(true);
        }
        n += 1;
    }
    match fs::remove_file(root.join(PARTIAL)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(false),
    }
}

/// Whether `dir` holds any file (or link) but the top-level `ignore`d names. A folder that does
/// not exist holds none; one that can't be read is an error, never "empty".
fn has_data(dir: &Path, ignore: &[&str]) -> io::Result<bool> {
    let mut stack = vec![(dir.to_path_buf(), true)];
    while let Some((d, top)) = stack.pop() {
        let rd = match fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) if top && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for e in rd {
            let e = e?;
            let name = e.file_name();
            if top && ignore.iter().any(|i| name == *i) {
                continue;
            }
            let m = fs::symlink_metadata(e.path())?;
            if m.is_dir() && !is_link_meta(&m) {
                stack.push((e.path(), false));
            } else {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The first link (symlink or reparse point) anywhere in `dir`, if any. A missing folder has none.
fn find_link(dir: &Path) -> io::Result<Option<PathBuf>> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = match fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for e in rd {
            let e = e?;
            let m = fs::symlink_metadata(e.path())?;
            if is_link_meta(&m) {
                return Ok(Some(e.path()));
            }
            if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    Ok(None)
}

fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| is_link_meta(&m))
}

fn is_link_meta(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}

/// `p` as a verbatim (`\\?\`) path on Windows, so a tree deeper than 260 characters is copied.
fn long(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if p.is_absolute() && !s.starts_with(r"\\") && !s.contains('/') {
            return PathBuf::from(format!(r"\\?\{s}"));
        }
    }
    p.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{lock, tests::scratch};
    use std::cell::{Cell, RefCell};

    fn put(dir: &Path, rel: &str, body: &[u8]) {
        let p = dir.join(rel);
        fs::create_dir_all(long(p.parent().unwrap())).unwrap();
        fs::write(long(&p), body).unwrap();
    }

    fn base_of(root: &Path) -> PathBuf {
        root.parent().unwrap().parent().unwrap().to_path_buf()
    }

    fn setup(name: &str) -> (PathBuf, PathBuf) {
        let base = scratch(name);
        let old = base.join("workbench");
        let root = base.join("app-data").join("hideout.workbench");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&root).unwrap();
        put(&old, INDEX, br#"{"version":1,"conversations":[]}"#);
        put(&old, "transcripts/a.jsonl", b"{\"x\":1}\n");
        put(&old, "engine/e/cfg.json", b"{}");
        (root, old)
    }

    fn run_seam(root: &Path, old: &Path, f: &dyn Fn(Step, &Path) -> bool) -> Run {
        run_with(root, old, &Seams { step: f })
    }

    /// Every file under `d` with its bytes, lock excluded, for byte-identical checks.
    fn snapshot(d: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        if let Ok(t) = walk(&long(d)) {
            for f in t.files {
                out.push((f.rel.clone(), fs::read(long(d).join(&f.rel)).unwrap()));
            }
        }
        out
    }

    fn no_data(root: &Path) -> bool {
        !has_data(&long(root), &[LOCK, NOTE]).unwrap()
    }

    #[test]
    fn clean_migrate_copies_verifies_and_writes_the_marker_last() {
        let (root, old) = setup("mig-clean");
        let before = snapshot(&old);
        let last = RefCell::new(PathBuf::new());
        let r = run_seam(&root, &old, &|s, p| {
            // Until the marker step there is no marker, and the sentinel stands.
            if s != Step::Marker {
                assert!(!root.join(MARKER).exists(), "{s:?}");
                assert!(root.join(PARTIAL).exists(), "{s:?}");
            }
            if matches!(s, Step::Copy(_)) {
                *last.borrow_mut() = p.to_path_buf();
            }
            true
        });
        let total = before.iter().map(|b| b.1.len() as u64).sum();
        assert_eq!(
            r.outcome,
            Outcome::Migrated {
                files: 3,
                bytes: total
            }
        );
        assert!(r.lock.is_some(), "the lock is kept for the store");
        assert_eq!(last.borrow().file_name().unwrap(), INDEX);
        let m: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join(MARKER)).unwrap()).unwrap();
        assert_eq!(m["files"], 3);
        assert_eq!(m["tree_sha256"].as_str().unwrap().len(), 64);
        assert!(!root.join(PARTIAL).exists());
        assert_eq!(snapshot(&root).len(), 4); // three files and the marker
        assert_eq!(snapshot(&old), before);
        assert!(!old.join(LOCK).exists());
        assert!(!root.join("transcripts").join("a.jsonl.tmp").exists());
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn the_store_opens_on_the_held_lock_and_a_second_run_cannot_clean_it() {
        // Two instances on one root (a hand-over): A finishes and keeps its lock up to its
        // store's open; B starts in that gap and must neither clean nor copy.
        let (root, old) = setup("mig-race-gap");
        let a = run(&root, &old);
        assert!(a.outcome.uses_root());
        assert!(lock(&root).is_none(), "A still holds the root lock");
        let before = snapshot(&root);
        let b = run(&root, &old);
        assert_eq!(b.outcome, Outcome::Root);
        assert!(b.lock.is_none());
        assert_eq!(snapshot(&root), before);
        let (store, opened) =
            crate::store::Store::open_holding(&root, crate::store::replace_file, a.lock);
        assert!(opened.writable(), "{opened:?}");
        drop(store);
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_second_run_while_the_first_copies_leaves_the_root_alone() {
        let (root, old) = setup("mig-race-mid");
        let b_out = RefCell::new(None);
        let a = run_seam(&root, &old, &|s, _| {
            if s == Step::Copy(0) {
                // B starts with A's sentinel present and no marker: the stale-flag clean of
                // the review. A holds the root lock, so B does nothing.
                *b_out.borrow_mut() = Some(run(&root, &old).outcome);
            }
            true
        });
        assert!(matches!(a.outcome, Outcome::Migrated { files: 3, .. }));
        assert_eq!(b_out.into_inner(), Some(Outcome::Old(Keep::RootLocked)));
        assert_eq!(snapshot(&root).len(), 4);
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_marker_in_the_root_means_no_second_copy() {
        let (root, old) = setup("mig-marker");
        assert!(run(&root, &old).outcome.uses_root());
        put(&old, "transcripts/new.jsonl", b"later");
        fs::write(old.join(INDEX), b"changed").unwrap();
        // Noted (the list differs from the one recorded), and still not copied.
        assert_eq!(run(&root, &old).outcome, Outcome::RootOldNewer);
        assert!(!root.join("transcripts/new.jsonl").exists());
        assert_ne!(fs::read(root.join(INDEX)).unwrap(), b"changed");
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_stale_sentinel_beside_a_marker_leaves_the_root_usable() {
        let (root, old) = setup("mig-stale");
        assert!(run(&root, &old).outcome.uses_root());
        fs::write(root.join(PARTIAL), b"x").unwrap();
        let before = snapshot(&root);
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        assert!(!root.join(PARTIAL).exists());
        assert_eq!(
            snapshot(&root).len(),
            before.len() - 1,
            "only the sentinel went"
        );
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_crash_at_every_step_is_finished_by_the_next_start() {
        // Steps: sentinel, each copy, each verify, verified, marker; then the same for the
        // restart after a crash in the clean of a torn root.
        let probe = |name: &str, die_at: &dyn Fn(Step) -> bool| {
            let (root, old) = setup(name);
            let before = snapshot(&old);
            let r = run_seam(&root, &old, &|s, _| !die_at(s));
            assert_eq!(r.outcome, Outcome::Killed, "{name}");
            // The dead run's lock is gone with it. Until the marker, the root is never used.
            let next = run(&root, &old);
            assert!(
                matches!(
                    next.outcome,
                    Outcome::Migrated { files: 3, .. } | Outcome::Root
                ),
                "{name}: {:?}",
                next.outcome
            );
            drop(next);
            assert_eq!(
                fs::read(root.join(INDEX)).unwrap(),
                before.last().unwrap().1,
                "{name}"
            );
            assert!(root.join(MARKER).exists(), "{name}");
            assert!(!root.join(PARTIAL).exists(), "{name}");
            assert_eq!(snapshot(&old), before, "{name}");
            let _ = fs::remove_dir_all(base_of(&root));
        };
        probe("mig-crash-sentinel", &|s| s == Step::Sentinel);
        for i in 0..3 {
            probe(&format!("mig-crash-copy{i}"), &|s| s == Step::Copy(i));
            probe(&format!("mig-crash-verify{i}"), &|s| s == Step::Verify(i));
        }
        probe("mig-crash-verified", &|s| s == Step::Verified);
        probe("mig-crash-marker", &|s| s == Step::Marker);
        // Dying in the clean of a torn root: the sentinel stays (it goes last), so the
        // restart is still a redo.
        let (root, old) = setup("mig-crash-clean");
        let first = run_seam(&root, &old, &|s, _| s != Step::Copy(0));
        assert_eq!(first.outcome, Outcome::Killed);
        drop(first);
        let second = run_seam(&root, &old, &|s, _| !matches!(s, Step::Clean(0)));
        assert_eq!(second.outcome, Outcome::Killed);
        drop(second);
        assert!(root.join(PARTIAL).exists());
        let third = run(&root, &old);
        assert!(matches!(third.outcome, Outcome::Migrated { files: 3, .. }));
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_torn_root_is_not_used_when_the_old_folder_is_unreadable_or_gone() {
        let (root, old) = setup("mig-torn-old-gone");
        let first = run_seam(&root, &old, &|s, _| s != Step::Copy(1));
        assert_eq!(first.outcome, Outcome::Killed);
        drop(first);
        // The old folder can't be listed (a file where the folder was): an error, not "empty".
        let held = old.with_file_name("workbench-moved");
        fs::rename(&old, &held).unwrap();
        fs::write(&old, b"not a folder").unwrap();
        let r = run(&root, &old);
        assert!(!r.outcome.uses_root(), "{:?}", r.outcome);
        assert!(matches!(r.outcome, Outcome::Old(Keep::Failed(_))));
        // The torn root was not cleaned, nor used; no conversation can be written into it.
        assert!(root.join(PARTIAL).exists());
        // The old folder is gone and empty: still not the root.
        fs::remove_file(&old).unwrap();
        let r = run(&root, &old);
        assert_eq!(r.outcome, Outcome::Old(Keep::Torn));
        assert_eq!(r.outcome.note(), Some(Note::Torn));
        // It comes back: the copy is redone.
        fs::rename(&held, &old).unwrap();
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn an_unreadable_old_folder_is_not_empty() {
        let base = scratch("mig-unreadable");
        let root = base.join("app-data").join("hideout.workbench");
        let old = base.join("workbench");
        fs::write(&old, b"a file where the folder should be").unwrap();
        let r = run(&root, &old);
        assert!(!r.outcome.uses_root(), "{:?}", r.outcome);
        assert!(r.outcome.line().is_some());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_held_old_lock_means_no_copy() {
        let (root, old) = setup("mig-lock");
        let held = lock(&old).unwrap();
        assert_eq!(run(&root, &old).outcome, Outcome::Old(Keep::OldLocked));
        assert!(no_data(&root));
        drop(held);
        assert!(run(&root, &old).outcome.uses_root());
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_held_root_lock_means_no_copy_unless_it_is_finished_or_nothing_is_to_copy() {
        let (root, old) = setup("mig-rootlock");
        let held = lock(&root).unwrap();
        assert_eq!(run(&root, &old).outcome, Outcome::Old(Keep::RootLocked));
        drop(held);
        assert!(run(&root, &old).outcome.uses_root());
        let held = lock(&root).unwrap();
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        drop(held);
        // A fresh install's second instance: nothing to copy, the root is its own.
        let base = scratch("mig-rootlock-fresh");
        let (root2, old2) = (base.join("r"), base.join("workbench"));
        fs::create_dir_all(&root2).unwrap();
        let held = lock(&root2).unwrap();
        assert_eq!(run(&root2, &old2).outcome, Outcome::Root);
        drop(held);
        let _ = fs::remove_dir_all(base_of(&root));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn both_folders_with_data_keep_the_old_one_and_leave_a_note() {
        let (root, old) = setup("mig-both");
        put(&root, INDEX, b"{\"version\":1,\"conversations\":[]}");
        let before = snapshot(&root);
        let r = run(&root, &old);
        assert_eq!(r.outcome, Outcome::Old(Keep::BothHaveData));
        assert!(r.lock.is_none());
        let mut after = snapshot(&root);
        after.retain(|f| f.0 != Path::new(NOTE));
        assert_eq!(after, before);
        assert!(!root.join(MARKER).exists());
        let note = fs::read_to_string(root.join(NOTE)).unwrap();
        assert!(note.contains("workbench") && note.contains("hideout.workbench"));
        assert!(r.outcome.line().unwrap().contains(NOTE));
        // The note is not data: it never turns an empty root into "has data".
        assert_eq!(run(&root, &old).outcome, Outcome::Old(Keep::BothHaveData));
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_hash_mismatch_rolls_back_and_keeps_the_old_folder() {
        let (root, old) = setup("mig-hash");
        let before = snapshot(&old);
        let r = run_seam(&root, &old, &|s, p| {
            if s == Step::Copy(1) {
                fs::write(p, b"flipped").unwrap();
            }
            true
        });
        assert!(
            matches!(r.outcome, Outcome::Old(Keep::Mismatch(_))),
            "{:?}",
            r.outcome
        );
        assert!(!r.outcome.uses_root());
        assert!(!root.join(MARKER).exists());
        assert!(no_data(&root));
        assert!(!root.join(PARTIAL).exists());
        assert_eq!(snapshot(&old), before);
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_source_that_changes_during_the_copy_is_not_migrated() {
        for how in ["longer", "new file", "same length, later mtime"] {
            let (root, old) = setup("mig-changed");
            let r = run_seam(&root, &old, &|s, _| {
                if s == Step::Verified {
                    match how {
                        "longer" => {
                            fs::write(old.join("transcripts/a.jsonl"), b"more bytes!").unwrap()
                        }
                        "new file" => put(&old, "transcripts/b.jsonl", b"new"),
                        _ => {
                            let f = File::options()
                                .write(true)
                                .open(old.join("engine/e/cfg.json"))
                                .unwrap();
                            f.set_modified(SystemTime::now() + std::time::Duration::from_secs(60))
                                .unwrap();
                        }
                    }
                }
                true
            });
            assert_eq!(r.outcome, Outcome::Old(Keep::Changed), "{how}");
            assert!(no_data(&root), "{how}");
            assert!(!root.join(PARTIAL).exists(), "{how}");
            assert!(!root.join(MARKER).exists(), "{how}");
            // Next start, nothing moves any more: it is copied.
            assert!(
                matches!(run(&root, &old).outcome, Outcome::Migrated { .. }),
                "{how}"
            );
            let _ = fs::remove_dir_all(base_of(&root));
        }
    }

    #[test]
    fn a_link_in_the_old_tree_is_not_followed() {
        let (root, old) = setup("mig-link");
        let target = scratch("mig-link-target");
        put(&target, "secret.txt", b"outside");
        let link = old.join("transcripts").join("l");
        if !make_dir_link(&target, &link) {
            eprintln!("no link could be made here; skipped");
            return;
        }
        let r = run(&root, &old);
        assert!(
            matches!(r.outcome, Outcome::Old(Keep::Link(_))),
            "{:?}",
            r.outcome
        );
        assert!(no_data(&root));
        assert!(target.join("secret.txt").exists());
        let _ = fs::remove_dir(&link);
        let _ = fs::remove_dir_all(base_of(&root));
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn a_link_inside_the_root_is_refused() {
        let (root, old) = setup("mig-rootlink");
        let target = scratch("mig-rootlink-target");
        put(&target, "keep.txt", b"outside");
        if !make_dir_link(&target, &root.join("transcripts")) {
            eprintln!("no link could be made here; skipped");
            return;
        }
        let r = run(&root, &old);
        assert!(
            matches!(r.outcome, Outcome::Old(Keep::Link(_))),
            "{:?}",
            r.outcome
        );
        // Nothing was written through the link, nothing deleted behind it.
        assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
        assert!(target.join("keep.txt").exists());
        let _ = fs::remove_dir(root.join("transcripts"));
        let _ = fs::remove_dir_all(base_of(&root));
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn a_root_inside_the_old_folder_or_the_other_way_round_is_refused() {
        let (_, old) = setup("mig-nested");
        let inside = old.join("app-data").join("hideout.workbench");
        let before = snapshot(&old);
        let r = run(&inside, &old);
        assert!(
            matches!(r.outcome, Outcome::Old(Keep::Failed(_))),
            "{:?}",
            r.outcome
        );
        let r = run(&old, &old);
        assert!(
            matches!(r.outcome, Outcome::Old(Keep::Failed(_))),
            "{:?}",
            r.outcome
        );
        let parent = old.parent().unwrap().to_path_buf();
        let r = run(&parent, &old);
        assert!(
            matches!(r.outcome, Outcome::Old(Keep::Failed(_))),
            "{:?}",
            r.outcome
        );
        // Nothing in the old folder was written but the empty folder that was asked for.
        assert_eq!(snapshot(&old), before);
        assert!(!inside.exists(), "nothing was made inside the old folder");
        assert!(!old.join(PARTIAL).exists());
        let _ = fs::remove_dir_all(&parent);
    }

    #[test]
    fn empty_and_multi_chunk_files_are_copied_exactly() {
        let (root, old) = setup("mig-sizes");
        put(&old, "transcripts/empty.jsonl", b"");
        let big: Vec<u8> = (0..(64 * 1024 * 2 + 777))
            .map(|i| (i * 31 % 251) as u8)
            .collect();
        put(&old, "transcripts/big.bin", &big);
        let r = run(&root, &old);
        assert!(
            matches!(r.outcome, Outcome::Migrated { files: 5, .. }),
            "{:?}",
            r.outcome
        );
        assert_eq!(fs::read(root.join("transcripts/empty.jsonl")).unwrap(), b"");
        assert_eq!(fs::read(root.join("transcripts/big.bin")).unwrap(), big);
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_stale_tmp_file_in_the_root_is_replaced() {
        let (root, old) = setup("mig-staletmp");
        let first = run_seam(&root, &old, &|s, _| s != Step::Sentinel);
        assert_eq!(first.outcome, Outcome::Killed);
        drop(first);
        put(&root, "transcripts/a.jsonl.tmp", b"junk from a dead run");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        assert_eq!(
            fs::read(root.join("transcripts/a.jsonl")).unwrap(),
            b"{\"x\":1}\n"
        );
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[cfg(windows)]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        // A junction, made with the system's own call (no process, so no console).
        use std::os::windows::fs::symlink_dir;
        symlink_dir(target, link).is_ok() || junction(target, link)
    }
    #[cfg(windows)]
    fn junction(target: &Path, link: &Path) -> bool {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a window-free fallback where symlinks need a privilege.
        std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(not(windows))]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }

    #[test]
    fn no_old_data_marks_the_root_live_for_every_reader() {
        let base = scratch("mig-none");
        let root = base.join("root");
        let old = base.join("workbench");
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        let m: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join(MARKER)).unwrap()).unwrap();
        assert!(m["from"].is_null());
        assert_eq!(m["files"], 0);
        fs::remove_file(root.join(MARKER)).unwrap();
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join(LOCK), b"").unwrap();
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        assert!(root.join(MARKER).exists());
        // Later data in the old folder (a downgrade ran there) is not copied over the marker.
        put(&old, INDEX, b"{}");
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        assert!(!root.join(INDEX).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_marker_wins_over_a_link_added_to_the_root_later() {
        let (root, old) = setup("mig-marker-link");
        assert!(run(&root, &old).outcome.uses_root());
        let target = scratch("mig-marker-link-target");
        if !make_dir_link(&target, &root.join("backup")) {
            eprintln!("no link could be made here; skipped");
            return;
        }
        let r = run(&root, &old);
        assert_eq!(r.outcome, Outcome::Root);
        assert!(r.lock.is_some());
        let _ = fs::remove_dir(root.join("backup"));
        let _ = fs::remove_dir_all(base_of(&root));
        let _ = fs::remove_dir_all(&target);
    }

    /// The Workbench's choice and the readers' (recall, the tools) agree on every row.
    #[test]
    fn the_store_and_the_readers_pick_the_same_folder_in_every_row() {
        use std::collections::HashMap;
        use std::ffi::OsString;
        struct Row {
            name: &'static str,
            prep: fn(&Path, &Path) -> Option<Box<dyn std::any::Any>>,
            /// `None`: the Workbench opens nothing.
            live_is_root: Option<bool>,
        }
        fn mkdata(old: &Path) {
            put(old, INDEX, b"{}");
            put(old, "transcripts/a.jsonl", b"x");
        }
        let rows = [
            Row {
                name: "fresh install",
                prep: |_, _| None,
                live_is_root: Some(true),
            },
            Row {
                name: "old data: copied",
                prep: |_, old| {
                    mkdata(old);
                    None
                },
                live_is_root: Some(true),
            },
            Row {
                name: "both have data",
                prep: |root, old| {
                    mkdata(old);
                    put(root, INDEX, b"{}");
                    None
                },
                live_is_root: Some(false),
            },
            Row {
                name: "old locked",
                prep: |_, old| {
                    mkdata(old);
                    Some(Box::new(lock(old).unwrap()))
                },
                live_is_root: Some(false),
            },
            Row {
                name: "root locked by another, no marker",
                prep: |root, old| {
                    mkdata(old);
                    fs::create_dir_all(root).unwrap();
                    Some(Box::new(lock(root).unwrap()))
                },
                live_is_root: None,
            },
            Row {
                name: "old unreadable",
                prep: |_, old| {
                    fs::remove_dir_all(old).unwrap();
                    fs::write(old, b"a file").unwrap();
                    None
                },
                live_is_root: Some(false),
            },
            Row {
                name: "torn root, old gone",
                prep: |root, old| {
                    fs::remove_dir_all(old).unwrap();
                    put(root, PARTIAL, b"x");
                    None
                },
                live_is_root: Some(false),
            },
            Row {
                name: "marker in root with a link under it",
                prep: |root, old| {
                    mkdata(old);
                    put(root, MARKER, b"{}");
                    let t = old.with_file_name("elsewhere");
                    fs::create_dir_all(&t).unwrap();
                    if !make_dir_link(&t, &root.join("backup")) {
                        fs::remove_dir_all(&t).unwrap();
                    }
                    None
                },
                live_is_root: Some(true),
            },
        ];
        for row in rows {
            for hub_only in [false, true] {
                let base = scratch("mig-table");
                let old = base.join("workbench");
                let root = base.join("app-data").join(crate::service::ID);
                fs::create_dir_all(&old).unwrap();
                fs::create_dir_all(&root).unwrap();
                let _held = (row.prep)(&root, &old);
                let (choice, _) = choose(&root, Some(&old));
                let (opened, torn) = match choice {
                    Choice::Open { dir, note, .. } => (Some(dir), note == Some(Note::Torn)),
                    Choice::Refuse(_) => (None, false),
                };
                let want = row
                    .live_is_root
                    .map(|r| if r { root.clone() } else { old.clone() });
                assert_eq!(opened, want, "store: {}", row.name);
                if let Some(dir) = opened {
                    let mut vars: HashMap<&str, OsString> = HashMap::new();
                    vars.insert("HIDEOUT_HOME", base.clone().into());
                    if !hub_only {
                        vars.insert("HIDEOUT_DATA_ROOT", root.clone().into());
                    }
                    let read =
                        crate::store::live_data_dir_from(|k| vars.get(k).cloned(), |p| p.is_file())
                            .map(|r| r.0);
                    // (#2006) An unfinished copy: the old folder is read-only, so no reader
                    // is given a folder to write in.
                    let want_read = if torn { None } else { Some(dir) };
                    assert_eq!(
                        read, want_read,
                        "reader (hub only: {hub_only}): {}",
                        row.name
                    );
                }
                let _ = fs::remove_dir_all(&base);
                let _ = fs::remove_dir_all(old.with_file_name("elsewhere"));
            }
        }
    }

    #[test]
    fn the_binarys_wiring_refuses_what_it_must_not_open() {
        // No hub folder known: a torn root is refused, a clean one is used (and marked).
        let base = scratch("mig-choose");
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        put(&root, PARTIAL, b"x");
        put(&root, "transcripts/half.jsonl", b"x");
        let (c, _) = choose(&root, None);
        assert!(matches!(c, Choice::Refuse(_)));
        assert!(
            root.join(PARTIAL).exists(),
            "the torn root is left as it is"
        );
        fs::remove_dir_all(&root).unwrap();
        match choose(&root, None).0 {
            Choice::Open { dir, lock, .. } => {
                assert_eq!(dir, root);
                assert!(lock.is_some(), "the root's lock is handed on");
                assert!(root.join(MARKER).exists());
            }
            Choice::Refuse(why) => panic!("{why}"),
        }
        let _ = fs::remove_dir_all(&base);
        // A Workbench that lost the root's lock mid-copy opens nothing.
        let (root, old) = setup("mig-choose-lost");
        let held = lock(&root).unwrap();
        assert!(matches!(choose(&root, Some(&old)).0, Choice::Refuse(_)));
        assert!(!old.join(LOCK).exists(), "the old folder was not touched");
        drop(held);
        // A refused nested pair opens the old folder (a plain failure keeps the old one).
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_root_that_is_an_alias_of_a_path_inside_old_gets_no_lock_file_there() {
        let (_, old) = setup("mig-alias");
        let inner = old.join("inner");
        fs::create_dir_all(&inner).unwrap();
        let alias = old.with_file_name("alias");
        if !make_dir_link(&inner, &alias) {
            eprintln!("no link could be made here; skipped");
            return;
        }
        let r = run(&alias, &old);
        assert!(
            matches!(r.outcome, Outcome::Old(Keep::Failed(_))),
            "{:?}",
            r.outcome
        );
        assert!(!inner.join(LOCK).exists());
        let _ = fs::remove_dir(&alias);
        let _ = fs::remove_dir_all(old.parent().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn a_tree_deeper_than_260_characters_is_copied() {
        let (root, old) = setup("mig-long");
        let deep = format!("{}/f.txt", vec!["d".repeat(40); 8].join("/"));
        put(&old, &deep, b"deep");
        let r = run(&root, &old);
        assert!(
            matches!(r.outcome, Outcome::Migrated { files: 4, .. }),
            "{:?}",
            r.outcome
        );
        assert_eq!(fs::read(long(&root.join(&deep))).unwrap(), b"deep");
        let _ = fs::remove_dir_all(long(&base_of(&root)));
    }

    #[test]
    fn log_lines_exist_for_every_skip() {
        assert!(Outcome::Root.line().is_none());
        let seen = Cell::new(0);
        for k in [
            Keep::BothHaveData,
            Keep::OldLocked,
            Keep::RootLocked,
            Keep::Link("l".into()),
            Keep::Mismatch("m".into()),
            Keep::Changed,
            Keep::Torn,
            Keep::Failed("e".into()),
        ] {
            assert!(Outcome::Old(k)
                .line()
                .unwrap()
                .starts_with("keeping the old data folder"));
            seen.set(seen.get() + 1);
        }
        assert_eq!(seen.get(), 8);
    }

    fn set_mtime(p: &Path, t: SystemTime) {
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(t).unwrap();
    }

    fn marker_time(root: &Path) -> SystemTime {
        fs::metadata(root.join(MARKER)).unwrap().modified().unwrap()
    }

    #[test]
    fn a_newer_old_folder_after_the_copy_is_noted_and_never_touched() {
        let (root, old) = setup("mig-newer");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        // An older Workbench saved a conversation in the old folder, later than the copy.
        put(
            &old,
            INDEX,
            br#"{"version":1,"conversations":[{"id":"n"}]}"#,
        );
        put(&old, "transcripts/new.jsonl", b"{\"y\":2}\n");
        set_mtime(
            &old.join(INDEX),
            marker_time(&root) + std::time::Duration::from_secs(60),
        );
        let (old_before, root_before) = (snapshot(&old), snapshot(&root));
        let index_time = fs::metadata(old.join(INDEX)).unwrap().modified().unwrap();
        for _ in 0..2 {
            // Every start says so.
            let r = run(&root, &old);
            assert_eq!(r.outcome, Outcome::RootOldNewer);
            assert!(r.outcome.uses_root());
            assert!(r.lock.is_some(), "the root is opened under its lock");
            assert_eq!(r.outcome.note(), Some(Note::OldNewer));
            assert!(r.outcome.line().unwrap().contains("changed after the copy"));
            drop(r);
        }
        // Not copied, not merged, not written, moved or deleted, and no lock file made there.
        assert_eq!(snapshot(&old), old_before);
        assert_eq!(snapshot(&root), root_before);
        assert_eq!(
            fs::metadata(old.join(INDEX)).unwrap().modified().unwrap(),
            index_time,
            "not touched"
        );
        assert!(!old.join(LOCK).exists());
        assert!(!root.join("transcripts/new.jsonl").exists());
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn an_old_folder_that_is_not_newer_says_nothing() {
        let (root, old) = setup("mig-notnewer");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let m = marker_time(&root);
        // Older than the marker, and inside the slack after it.
        for t in [
            m - std::time::Duration::from_secs(3600),
            m + std::time::Duration::from_secs(1),
        ] {
            set_mtime(&old.join(INDEX), t);
            let r = run(&root, &old);
            assert_eq!(r.outcome, Outcome::Root, "{t:?}");
            assert_eq!(r.outcome.note(), None);
        }
        // No list in the old folder at all.
        fs::remove_file(old.join(INDEX)).unwrap();
        let before = snapshot(&old);
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        assert_eq!(snapshot(&old), before);
        // An old folder that is gone altogether.
        fs::remove_dir_all(&old).unwrap();
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        assert!(!old.exists(), "not made again");
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_fresh_root_marked_with_no_old_data_notes_a_later_old_folder() {
        let base = scratch("mig-newer-fresh");
        let (root, old) = (base.join("r"), base.join("workbench"));
        fs::create_dir_all(&root).unwrap();
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        assert!(root.join(MARKER).exists());
        put(&old, INDEX, b"{}");
        set_mtime(
            &old.join(INDEX),
            marker_time(&root) + std::time::Duration::from_secs(60),
        );
        assert_eq!(run(&root, &old).outcome, Outcome::RootOldNewer);
        let _ = fs::remove_dir_all(&base);
    }

    fn marker_json(root: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(root.join(MARKER)).unwrap()).unwrap()
    }

    fn write_marker_json(root: &Path, v: &serde_json::Value) {
        fs::write(root.join(MARKER), serde_json::to_vec_pretty(v).unwrap()).unwrap();
    }

    #[test]
    fn the_marker_records_the_old_list() {
        let (root, old) = setup("mig-fp-rec");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let m = marker_json(&root);
        let body = fs::read(old.join(INDEX)).unwrap();
        assert_eq!(m["old_index"]["len"].as_u64().unwrap(), body.len() as u64);
        assert_eq!(
            m["old_index"]["sha256"].as_str().unwrap(),
            hex(Sha256::digest(&body).into())
        );
        let ms = modified_ms(&fs::metadata(old.join(INDEX)).unwrap());
        assert_eq!(m["old_index"]["modified_ms"].as_u64().unwrap(), ms);
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn fingerprint_normal_changed_clock_back_and_restored() {
        let (root, old) = setup("mig-fp");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let original = fs::read(old.join(INDEX)).unwrap();
        let t0 = fs::metadata(old.join(INDEX)).unwrap().modified().unwrap();
        // Normal: nothing changed.
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        // Changed after the move, same length, and the clock set back (an older date).
        let mut other = original.clone();
        let i = other.iter().position(|b| *b == b'[').unwrap();
        other[i] = b'{';
        fs::write(old.join(INDEX), &other).unwrap();
        set_mtime(
            &old.join(INDEX),
            t0 - std::time::Duration::from_secs(86_400),
        );
        let before = snapshot(&old);
        let r = run(&root, &old);
        assert_eq!(
            r.outcome,
            Outcome::RootOldNewer,
            "same length, earlier date"
        );
        assert_eq!(r.outcome.note(), Some(Note::OldNewer));
        drop(r);
        assert_eq!(snapshot(&old), before, "read-only");
        // A different length, clock back.
        fs::write(old.join(INDEX), b"{}").unwrap();
        set_mtime(
            &old.join(INDEX),
            t0 - std::time::Duration::from_secs(86_400),
        );
        assert_eq!(run(&root, &old).outcome, Outcome::RootOldNewer);
        // Restored identical content, with a much later date: no note.
        fs::write(old.join(INDEX), &original).unwrap();
        set_mtime(
            &old.join(INDEX),
            t0 + std::time::Duration::from_secs(86_400),
        );
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_marker_without_old_index_is_compared_by_dates_as_before() {
        let (root, old) = setup("mig-fp-old");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let mut m = marker_json(&root);
        m.as_object_mut().unwrap().remove("old_index");
        write_marker_json(&root, &m);
        // Changed, but dated before the marker: the old rule misses it.
        put(&old, INDEX, b"{\"changed\":true}");
        set_mtime(
            &old.join(INDEX),
            marker_time(&root) - std::time::Duration::from_secs(3600),
        );
        assert_eq!(run(&root, &old).outcome, Outcome::Root);
        set_mtime(
            &old.join(INDEX),
            marker_time(&root) + std::time::Duration::from_secs(60),
        );
        assert_eq!(run(&root, &old).outcome, Outcome::RootOldNewer);
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_tampered_old_index_is_ignored() {
        let (root, old) = setup("mig-fp-bad");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let good = marker_json(&root);
        let bads = [
            serde_json::json!("x"),
            serde_json::json!({"len": "1", "modified_ms": 1, "sha256": "0".repeat(64)}),
            serde_json::json!({"len": 1, "modified_ms": 1, "sha256": "zz"}),
            serde_json::json!({"len": 1, "modified_ms": 1}),
            serde_json::json!({"len": -1, "modified_ms": 1, "sha256": "0".repeat(64)}),
        ];
        for bad in bads {
            let mut m = good.clone();
            m["old_index"] = bad.clone();
            write_marker_json(&root, &m);
            // Dates decide: an old list dated before the marker says nothing, after it a note.
            set_mtime(
                &old.join(INDEX),
                marker_time(&root) - std::time::Duration::from_secs(3600),
            );
            assert_eq!(run(&root, &old).outcome, Outcome::Root, "{bad}");
            set_mtime(
                &old.join(INDEX),
                marker_time(&root) + std::time::Duration::from_secs(60),
            );
            assert_eq!(run(&root, &old).outcome, Outcome::RootOldNewer, "{bad}");
        }
        // A marker that is not JSON at all: dates as well.
        fs::write(root.join(MARKER), b"not json").unwrap();
        set_mtime(
            &old.join(INDEX),
            marker_time(&root) + std::time::Duration::from_secs(60),
        );
        assert_eq!(run(&root, &old).outcome, Outcome::RootOldNewer);
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_marker_date_that_cannot_be_read_is_an_error_not_a_note() {
        let (root, old) = setup("mig-newer-err");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        // The marker file's date can't be read (removed
        // between the check and the read): an error, which the caller logs and ignores.
        fs::remove_file(root.join(MARKER)).unwrap();
        assert!(old_is_newer(&long(&root), &long(&old)).is_err());
        let _ = fs::remove_dir_all(base_of(&root));
    }

    /// (#2007) The binary's start under a hub older than contract 1.48 (no root handed): the
    /// folder it resolves and the choice it makes, as the hub folder `base` and the lab flag say.
    fn older_hub_start(base: &Path, lab: bool) -> (Source, Choice) {
        let var = |k: &str| match k {
            "HIDEOUT_HOME" if !lab => Some(base.as_os_str().to_owned()),
            "HIDEOUT_CONFIG_DIR" if lab => Some(base.as_os_str().to_owned()),
            _ => None,
        };
        let (dir, source) =
            crate::store::data_dir_for_with(None, var, |p| p.is_file()).expect("a folder");
        match source {
            Source::OlderHubRoot => {
                let old = base.join("workbench");
                (source, choose(&dir, Some(&old)).0)
            }
            _ => (
                source,
                Choice::Open {
                    dir,
                    lock: None,
                    note: None,
                },
            ),
        }
    }
    use crate::store::Source;

    fn opened(c: &Choice) -> (PathBuf, Option<Note>) {
        match c {
            Choice::Open { dir, note, .. } => (dir.clone(), *note),
            Choice::Refuse(why) => panic!("{why}"),
        }
    }

    #[test]
    fn an_older_hub_finds_the_marked_root_and_notes_a_newer_old_folder() {
        for lab in [false, true] {
            let (root, old) = setup("mig-older-hub");
            let base = base_of(&root);
            let root = if lab {
                let lr = base.join("lab-app-data").join("hideout.workbench");
                fs::create_dir_all(lr.parent().unwrap()).unwrap();
                fs::rename(&root, &lr).unwrap();
                lr
            } else {
                root
            };
            assert!(run(&root, &old).outcome.uses_root());
            // Unchanged since the move: the root, no note.
            let (source, c) = older_hub_start(&base, lab);
            assert_eq!(source, Source::OlderHubRoot, "lab: {lab}");
            assert_eq!(opened(&c), (root.clone(), None), "lab: {lab}");
            drop(c); // the root's lock
                     // This older hub's run saved a conversation in the old folder after the move:
                     // the root is still the one opened, and note (b) says the old folder is newer.
            let before = snapshot(&old);
            fs::write(old.join(INDEX), br#"{"version":1,"conversations":[1]}"#).unwrap();
            let after = snapshot(&old);
            assert_ne!(before, after);
            let (_, c) = older_hub_start(&base, lab);
            assert_eq!(
                opened(&c),
                (root.clone(), Some(Note::OldNewer)),
                "lab: {lab}"
            );
            // Nothing was written in the old folder by the start.
            assert_eq!(snapshot(&old), after);
            assert!(!old.join("conversations.lock").exists());
            let _ = fs::remove_dir_all(&base);
        }
    }

    #[test]
    fn an_older_hub_without_a_marked_root_keeps_the_old_folder() {
        let (root, old) = setup("mig-older-hub-none");
        let base = base_of(&root);
        // Never moved (no marker): the guessed old folder, as before.
        let (source, c) = older_hub_start(&base, false);
        assert_eq!(source, Source::OlderHub);
        assert_eq!(opened(&c).0, old);
        // An unfinished copy: the root path is taken so the old folder is not written.
        put(&root, PARTIAL, b"x");
        let (source, _) = older_hub_start(&base, false);
        assert_eq!(source, Source::OlderHubRoot);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn the_lab_and_a_handed_root_still_win_over_a_marked_hub_root() {
        let (root, old) = setup("mig-older-hub-order");
        let base = base_of(&root);
        assert!(run(&root, &old).outcome.uses_root());
        let lab_dir = base.join("lab");
        let var = |k: &str| match k {
            "HIDEOUT_HOME" => Some(base.as_os_str().to_owned()),
            "FOXGLOVE_CONFIG_DIR" => Some(lab_dir.as_os_str().to_owned()),
            _ => None,
        };
        let got = crate::store::data_dir_for_with(None, var, |p| p.is_file());
        assert_eq!(got, Some((lab_dir.join("workbench"), Source::Lab)));
        let handed = base.join("handed");
        let var = |k: &str| (k == "HIDEOUT_HOME").then(|| base.as_os_str().to_owned());
        let got = crate::store::data_dir_for_with(Some(&handed), var, |p| p.is_file());
        assert_eq!(got, Some((handed, Source::Handed)));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn an_unfinished_copy_under_an_older_hub_runs_through_choose_and_open_store() {
        // The old folder has data: the copy is redone into the root, which is then used.
        let (root, _old) = setup("mig-older-hub-torn-data");
        let base = base_of(&root);
        put(&root, PARTIAL, b"x");
        put(&root, "transcripts/half.jsonl", b"x");
        let (source, c) = older_hub_start(&base, false);
        assert_eq!(source, Source::OlderHubRoot);
        assert_eq!(opened(&c), (root.clone(), None));
        assert!(root.join(MARKER).exists());
        assert!(root.join(INDEX).exists());
        assert!(!root.join(PARTIAL).exists());
        assert!(!root.join("transcripts/half.jsonl").exists());
        drop(c);
        let _ = fs::remove_dir_all(&base);
        // The old folder is empty: it is opened read-only and nothing is written anywhere.
        let (root, old) = setup("mig-older-hub-torn-empty");
        let base = base_of(&root);
        fs::remove_dir_all(&old).unwrap();
        fs::create_dir_all(&old).unwrap();
        put(&root, PARTIAL, b"x");
        put(&root, "transcripts/half.jsonl", b"x");
        let (root_before, old_before) = (snapshot(&root), snapshot(&old));
        let (source, c) = older_hub_start(&base, false);
        assert_eq!(source, Source::OlderHubRoot);
        let Choice::Open { dir, lock, note } = c else {
            panic!("expected the old folder to be opened");
        };
        assert_eq!((dir.clone(), note), (old.clone(), Some(Note::Torn)));
        let (_store, op) = open_store(&dir, lock, note, crate::store::replace_file);
        assert_eq!(op, crate::store::Opened::Unfinished);
        assert_eq!(snapshot(&old), old_before);
        assert_eq!(snapshot(&root), root_before);
        assert!(!root.join(MARKER).exists());
        assert!(!old.join("conversations.lock").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_note_per_outcome() {
        assert_eq!(Outcome::Root.note(), None);
        assert_eq!(Outcome::Migrated { files: 1, bytes: 1 }.note(), None);
        assert_eq!(Outcome::RootOldNewer.note(), Some(Note::OldNewer));
        for (k, n) in [
            (Keep::BothHaveData, Some(Note::Both)),
            (Keep::Torn, Some(Note::Torn)),
            (Keep::OldLocked, Some(Note::Kept)),
            (Keep::Link("l".into()), Some(Note::Kept)),
            (Keep::Mismatch("m".into()), Some(Note::Kept)),
            (Keep::Changed, Some(Note::Kept)),
            (Keep::Failed("e".into()), Some(Note::Kept)),
            // The Workbench opens nothing then: no page to note on.
            (Keep::RootLocked, None),
        ] {
            assert_eq!(Outcome::Old(k.clone()).note(), n, "{k:?}");
        }
    }

    #[test]
    fn choose_carries_the_note() {
        let note_of = |c: Choice| match c {
            Choice::Open { note, .. } => note,
            Choice::Refuse(w) => panic!("refused: {w}"),
        };
        // Both folders hold data.
        let (root, old) = setup("mig-choose-both");
        put(&root, INDEX, b"{}");
        assert_eq!(note_of(choose(&root, Some(&old)).0), Some(Note::Both));
        let _ = fs::remove_dir_all(base_of(&root));
        // The copy is skipped (the old folder is held): the old folder, nothing hidden.
        let (root, old) = setup("mig-choose-kept");
        let held = lock(&old).unwrap();
        assert_eq!(note_of(choose(&root, Some(&old)).0), Some(Note::Kept));
        drop(held);
        // Copied: nothing to say.
        assert_eq!(note_of(choose(&root, Some(&old)).0), None);
        // A newer old folder after the copy.
        put(&old, INDEX, b"{}");
        set_mtime(
            &old.join(INDEX),
            marker_time(&root) + std::time::Duration::from_secs(60),
        );
        assert_eq!(note_of(choose(&root, Some(&old)).0), Some(Note::OldNewer));
        let _ = fs::remove_dir_all(base_of(&root));
        // A torn copy with no source: the empty old folder opens, with its note.
        let (root, old) = setup("mig-choose-torn");
        let first = run_seam(&root, &old, &|s, _| s != Step::Copy(1));
        drop(first);
        fs::remove_dir_all(&old).unwrap();
        assert_eq!(note_of(choose(&root, Some(&old)).0), Some(Note::Torn));
        let _ = fs::remove_dir_all(base_of(&root));
    }

    /// Every file under `dir` with its bytes, sorted (a missing folder is empty).
    fn tree_of(dir: &Path) -> Vec<(String, Vec<u8>)> {
        fn walk1(d: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            let Ok(rd) = fs::read_dir(d) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let rel = p.strip_prefix(base).unwrap().display().to_string();
                if p.is_dir() {
                    out.push((format!("{rel}/"), Vec::new()));
                    walk1(&p, base, out);
                } else {
                    out.push((rel, fs::read(&p).unwrap_or_default()));
                }
            }
        }
        let mut out = Vec::new();
        walk1(dir, dir, &mut out);
        out.sort();
        out
    }

    #[test]
    fn a_torn_copy_opens_the_old_folder_read_only_and_a_write_changes_nothing() {
        use crate::store::{replace_file, tests::entry, Opened};
        for old_exists in [false, true] {
            let (root, old) = setup(&format!("mig-ro-{old_exists}"));
            let first = run_seam(&root, &old, &|s, _| s != Step::Copy(1));
            drop(first);
            fs::remove_dir_all(&old).unwrap();
            if old_exists {
                fs::create_dir_all(&old).unwrap();
            }
            let (root_before, old_before) = (tree_of(&root), tree_of(&old));
            assert!(root.join(PARTIAL).exists());
            // The start: the torn copy is refused, the old folder opens, read-only.
            let (choice, _) = choose(&root, Some(&old));
            let Choice::Open { dir, lock, note } = choice else {
                panic!("refused")
            };
            assert_eq!(dir, old);
            assert_eq!(note, Some(Note::Torn));
            let (mut store, opened) = open_store(&dir, lock, note, replace_file);
            assert_eq!(opened, Opened::Unfinished);
            assert!(!store.writable());
            // Writes are refused, whichever way they come.
            assert!(store
                .put(entry(
                    "c0000000000000000000000000000001",
                    "C:\\Dev",
                    "One",
                    1
                ))
                .is_err());
            assert!(store
                .append(
                    "c0000000000000000000000000000001",
                    &serde_json::json!({"t": "x"})
                )
                .is_err());
            assert!(store.save().is_err());
            drop(store);
            // The unfinished copy and the old folder are as they were (nothing made, no lock).
            assert_eq!(tree_of(&root), root_before);
            assert_eq!(tree_of(&old), old_before);
            assert_eq!(old.exists(), old_exists);
            // The next start sees the same state: nothing was wiped, nothing was written.
            let (choice, _) = choose(&root, Some(&old));
            let Choice::Open { note, .. } = choice else {
                panic!("refused")
            };
            assert_eq!(note, Some(Note::Torn));
            assert_eq!(tree_of(&root), root_before);
            let _ = fs::remove_dir_all(base_of(&root));
        }
    }

    #[test]
    fn a_start_that_is_not_torn_opens_writable() {
        use crate::store::{replace_file, tests::entry, Opened};
        // Copied: the root is the live folder.
        let (root, old) = setup("mig-rw-root");
        let (choice, _) = choose(&root, Some(&old));
        let Choice::Open {
            dir,
            lock: l0,
            note,
        } = choice
        else {
            panic!("refused")
        };
        assert_eq!(note, None);
        let (mut store, opened) = open_store(&dir, l0, note, replace_file);
        assert!(matches!(opened, Opened::Fresh | Opened::Read), "{opened:?}");
        assert!(store.writable());
        store
            .put(entry(
                "c0000000000000000000000000000001",
                "C:\\Dev",
                "One",
                1,
            ))
            .unwrap();
        drop(store);
        let _ = fs::remove_dir_all(base_of(&root));
        // Kept (the old folder is held): the old folder, writable once the hold is gone.
        let (root, old) = setup("mig-rw-kept");
        let held = lock(&old).unwrap();
        let (choice, _) = choose(&root, Some(&old));
        let Choice::Open { dir, lock: l, note } = choice else {
            panic!("refused")
        };
        assert_eq!(note, Some(Note::Kept));
        drop(held);
        let (store, opened) = open_store(&dir, l, note, replace_file);
        assert!(store.writable(), "{opened:?}");
        let _ = fs::remove_dir_all(base_of(&root));
    }

    #[test]
    fn a_date_that_cannot_be_read_gives_no_note_through_the_real_decision() {
        // The old "folder" is a file, so its list can't be looked at: not "not found".
        let (root, old) = setup("mig-newer-decide");
        assert!(matches!(run(&root, &old).outcome, Outcome::Migrated { .. }));
        let moved = old.with_file_name("workbench-moved");
        fs::rename(&old, &moved).unwrap();
        fs::write(&old, b"not a folder").unwrap();
        let before = fs::read(&old).unwrap();
        let r = run(&root, &old);
        // Either way the root is used and the page says nothing (the log has the error).
        assert_eq!(r.outcome, Outcome::Root);
        assert_eq!(r.outcome.note(), None);
        assert_eq!(fs::read(&old).unwrap(), before);
        let _ = fs::remove_dir_all(base_of(&root));
    }
}
