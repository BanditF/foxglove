//! The ownership record (SD2): `<data>\local-loads.json`, a small file of the models this app
//! loaded, so a Workbench that was killed or crashed does not leave its model on the graphics
//! card for the server's own TTL: the next one takes the leftovers over and lets them go on the
//! ordinary idle timer.
//!
//! What must hold:
//! - The file is the Workbench's own, in its own data folder, and nothing else is read or
//!   written. Every name and number in it is untrusted text: an entry is used only when its
//!   identifier is one this app could have given (`hideout-workbench-{pid}-{n}`, the pid in the
//!   name being the entry's), its model is one plain line, and its numbers are numbers.
//! - It is written atomically (a temporary file of this process's own, then one replace that
//!   reaches the disk; the old good file is kept as `.bak`), when a load is made and when one is
//!   gone, and removed when nothing is left. A write that fails is one log line and never stops
//!   the app.
//! - A damaged, too big or odd file (not a plain file, not JSON, not this version) is set aside as
//!   `local-loads.json.bad` (never deleted), with one log line, and nothing is adopted from it. A
//!   file that merely can't be read just now is left alone.
//! - Entries of another live process are kept as they were, and are never adopted.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{LocalSpec, Machine, Proc, MAX_ID};

/// The record's file name in the data folder.
pub const FILE: &str = "local-loads.json";
/// The most entries kept: a Workbench holds a few loads at a time.
pub const MAX_ENTRIES: usize = 32;
/// The file's format.
const VERSION: u64 = 1;

/// One load of ours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The name the load was given: `hideout-workbench-{pid}-{n}`.
    pub identifier: String,
    /// The server's id of the model.
    pub model: String,
    /// The context it was asked for.
    pub context: u64,
    /// Seconds since 1970 when it was loaded.
    pub loaded_at: u64,
    /// The process that owns the load, and when that process started (to tell a reused id).
    pub pid: u32,
    #[serde(default)]
    pub pid_started: Option<u64>,
    /// (#1883) The workspace the load was made for. None is the default workspace and is not
    /// written; a missing or odd value is the default.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::store::lenient_name"
    )]
    pub ws: Option<String>,
}

/// What reading the file found.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// No file.
    Missing,
    /// The entries that can be used, and how many were left out.
    Entries(Vec<Entry>, usize),
    /// The file is damaged or odd: it was set aside as this, and nothing can be adopted.
    SetAside(PathBuf),
    /// The file couldn't be read now (a lock, a permission): left alone, nothing adopted.
    Unreadable,
}

/// The record in memory and where it lives.
pub struct Record {
    path: PathBuf,
    /// Every entry this process knows of: its own loads and what it found at start.
    pub entries: Vec<Entry>,
    /// This process's pid and start time, read once.
    me: Option<(u32, Option<u64>)>,
    /// The file couldn't be read when it was last tried: it is never written until it has been
    /// read (a record that can't be read now may be fine, and holds leftovers).
    unreadable: bool,
}

impl Record {
    /// A record for the file `path`, with no entries and nothing read.
    pub fn new(path: PathBuf) -> Record {
        Record {
            path,
            entries: Vec::new(),
            me: None,
            unreadable: false,
        }
    }

    /// This process's pid and start time (None when it can't be read).
    pub fn me(&mut self, m: &dyn Machine) -> (u32, Option<u64>) {
        *self.me.get_or_insert_with(|| {
            let pid = std::process::id();
            let started = match m.process(pid) {
                Proc::Running { started } => Some(started),
                _ => None,
            };
            (pid, started)
        })
    }

    /// Reads the file once and keeps its usable entries in memory.
    pub fn open(&mut self, spec: &LocalSpec) -> Read {
        clear_stale_temporaries(&self.path);
        let got = read_file(&self.path, spec);
        self.unreadable = got == Read::Unreadable;
        if let Read::Entries(entries, left_out) = &got {
            self.entries = entries.clone();
            if *left_out > 0 {
                // What can't be used is not kept (a copy of the file was set aside as .bad
                // first): the file says what is true.
                self.save();
            }
        }
        got
    }

    /// Reads the file again when it couldn't be read at start. The loads made meanwhile (they
    /// are this process's) are kept and written with what the file held.
    pub fn reopen(&mut self, spec: &LocalSpec) {
        if !self.unreadable {
            return;
        }
        let mine = std::mem::take(&mut self.entries);
        self.open(spec);
        if self.unreadable {
            self.entries = mine;
            return;
        }
        let had = !mine.is_empty();
        for e in mine {
            self.entries.retain(|x| x.identifier != e.identifier);
            self.entries.push(e);
        }
        if had {
            self.save();
        }
    }

    /// Notes a load of ours.
    pub fn add(&mut self, m: &dyn Machine, identifier: &str, model: &str, context: u64) {
        let (pid, pid_started) = self.me(m);
        self.entries.retain(|e| e.identifier != identifier);
        if self.entries.len() >= MAX_ENTRIES {
            // Oldest first: a record that long holds loads that were never let go.
            self.entries.remove(0);
        }
        self.entries.push(Entry {
            identifier: identifier.to_string(),
            model: model.to_string(),
            context,
            loaded_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            pid,
            pid_started,
            ws: None,
        });
    }

    /// Forgets a load that is gone. True when it was in the record.
    pub fn remove(&mut self, identifier: &str) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.identifier != identifier);
        self.entries.len() != n
    }

    /// Writes the record, or removes the file when it is empty. A failure is one log line.
    pub fn save(&self) {
        if self.unreadable {
            return;
        }
        if let Err(e) = write(&self.path, &self.entries) {
            log::warn!(
                "workbench: the record of loaded models ({FILE}) wasn't written ({})",
                e.kind()
            );
        }
    }
}

/// Whether `identifier` is a name this app could have given a load, and its process id: the
/// route's template with a number for `{pid}` and one for `{n}`.
pub fn identifier_pid(spec: &LocalSpec, identifier: &str) -> Option<u32> {
    let t = &spec.identifier;
    let (head, rest) = t.split_once("{pid}")?;
    let (mid, tail) = rest.split_once("{n}")?;
    let inner = identifier.strip_prefix(head)?.strip_suffix(tail)?;
    if mid.is_empty() {
        return None;
    }
    let (pid, n) = inner.split_once(mid)?;
    let digits = |s: &str, most: usize| {
        !s.is_empty() && s.len() <= most && s.chars().all(|c| c.is_ascii_digit())
    };
    if digits(pid, 10) && digits(n, 20) {
        pid.parse().ok()
    } else {
        None
    }
}

/// Whether `s` is one plain line, as a model id from the server is.
pub(crate) fn plain_id(s: &str) -> bool {
    !s.is_empty()
        && s.chars().count() <= MAX_ID
        && !s.starts_with('-')
        && !s
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || invisible(c))
}

/// Format characters that show nothing or reorder text (bidi controls, zero-width characters,
/// the byte-order mark, the soft hyphen): never part of an id.
fn invisible(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

/// One entry of the file, checked: None when anything about it is wrong.
fn entry_of(spec: &LocalSpec, v: &Value) -> Option<Entry> {
    let e: Entry = serde_json::from_value(v.clone()).ok()?;
    let ok = identifier_pid(spec, &e.identifier) == Some(e.pid)
        && plain_id(&e.model)
        && e.context > 0
        && e.pid > 0;
    ok.then_some(e)
}

/// Reads and checks the file; a damaged one is set aside.
fn read_file(path: &Path, spec: &LocalSpec) -> Read {
    let bytes = match crate::context::read_capped(path) {
        Ok(None) => return Read::Missing,
        Ok(Some(b)) => b,
        Err(e) if e.io.is_some() => {
            log::warn!(
                "workbench: the record of loaded models couldn't be read now; nothing is adopted"
            );
            return Read::Unreadable;
        }
        Err(e) => return set_aside(path, &e.to_string()),
    };
    let Ok(Value::Object(file)) = serde_json::from_slice::<Value>(&bytes) else {
        return set_aside(path, "it isn't a JSON object");
    };
    let loads = match (file.get("version"), file.get("loads")) {
        (Some(v), Some(Value::Array(a))) if v.as_u64() == Some(VERSION) => a,
        _ => return set_aside(path, "it isn't this version's format"),
    };
    let mut entries = Vec::new();
    let mut left_out = 0;
    let all = loads.len();
    for v in loads {
        match entry_of(spec, v) {
            Some(e)
                if entries.len() < MAX_ENTRIES
                    && !entries.iter().any(|x: &Entry| x.identifier == e.identifier) =>
            {
                entries.push(e)
            }
            _ => left_out += 1,
        }
    }
    if left_out > 0 {
        // Kept, not dropped: the file is rewritten without them, so a copy is set aside first.
        let kept = if all > 0 {
            put(&bad_name(path), &bytes).is_ok()
        } else {
            false
        };
        log::warn!(
            "workbench: {left_out} entries of the record of loaded models were left out{}",
            if kept {
                " (the file is kept as .bad)"
            } else {
                ""
            }
        );
    }
    Read::Entries(entries, left_out)
}

/// `<name>.bad`, or a numbered name when that is taken.
pub(super) fn bad_name(path: &Path) -> PathBuf {
    let base = path.to_string_lossy().into_owned();
    (0u32..)
        .map(|n| {
            if n == 0 {
                PathBuf::from(format!("{base}.bad"))
            } else {
                PathBuf::from(format!("{base}.bad-{n}"))
            }
        })
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("a free name")
}

/// Removes the temporary files a process that is gone left next to the record (a crash between
/// writing one and replacing the record). A process that can't be told is left alone.
fn clear_stale_temporaries(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for f in read.flatten() {
        let n = f.file_name();
        let Some(mid) = n
            .to_str()
            .and_then(|n| n.strip_prefix(name))
            .and_then(|r| r.strip_prefix('.'))
            .and_then(|r| r.strip_suffix(".tmp"))
        else {
            continue;
        };
        let pid = mid.split_once('-').and_then(|(p, n)| {
            n.chars()
                .all(|c| c.is_ascii_digit())
                .then(|| p.parse::<u32>().ok())?
        });
        if pid.is_some_and(|p| p != std::process::id() && super::proc::state(p) == Proc::Gone) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Writes `bytes` to `to` the way the record is written: a temporary file of this process's
/// own, flushed, then one replace.
pub(super) fn put(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    put_with(to, bytes, &crate::store::replace_file)
}

/// [`put`] with the replace step given (tests make it fail).
pub(super) fn put_with(
    to: &Path,
    bytes: &[u8],
    replace: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = PathBuf::from(format!("{}.{}-{n}.tmp", to.display(), std::process::id()));
    hideout_acl::write_temp_then(
        &tmp,
        |f| std::io::Write::write_all(f, bytes),
        |tmp| crate::search::replace_retrying(&replace, tmp, to),
    )
}

/// Renames a damaged file to `<name>.bad` (a numbered name when that is taken): never deleted.
fn set_aside(path: &Path, why: &str) -> Read {
    let to = bad_name(path);
    match std::fs::rename(path, &to) {
        Ok(()) => {
            log::warn!(
                "workbench: the record of loaded models is damaged ({why}); it is set aside as {} and nothing is adopted",
                to.display()
            );
            Read::SetAside(to)
        }
        Err(e) => {
            log::warn!(
                "workbench: the record of loaded models is damaged ({why}) and couldn't be set aside ({}); nothing is adopted",
                e.kind()
            );
            Read::Unreadable
        }
    }
}

/// The file's text for `entries`.
fn text(entries: &[Entry]) -> String {
    let mut s = serde_json::to_string_pretty(&json!({"version": VERSION, "loads": entries}))
        .unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s
}

/// Writes the file atomically, or removes it (and its `.bak`) when there is nothing to keep.
fn write(path: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let bak = PathBuf::from(format!("{}.bak", path.display()));
    if entries.is_empty() {
        for p in [path, bak.as_path()] {
            match std::fs::remove_file(p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // One copy of the file as it was.
    if let Ok(Some(old)) = crate::context::read_capped(path) {
        let _ = put(&bak, &old);
    }
    put(path, text(entries).as_bytes())
}
