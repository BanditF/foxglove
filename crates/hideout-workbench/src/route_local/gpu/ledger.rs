//! The resident file: what one app says it holds on the graphics card (plan G3a, section 1.1).
//!
//! The ledger is the set of resident files in the folder, one per app, each written only by its
//! own app (an atomic replace of the whole file). It records what is resident; it is never the
//! authority on what is free (that is the free reading, always).
//!
//! What must hold:
//! - **Own file only.** [`Own`] writes and removes `<owner>.json` and nothing else in the folder.
//!   [`scan`] only reads: it never writes, sets aside, renames or deletes any file, stale or bad.
//! - **Strict reader.** A file is used only when it is a plain file within the caps, valid JSON of
//!   this version, named for its own `owner`, with at most the entries cap of valid entries.
//!   Anything else is skipped whole (said once in the log), never read in part.
//! - **Unknown is never gone.** A file whose process can't be told (`Proc::Unknown`) is kept and
//!   its entries are *foreign*: counted through the free reading, never asked, never unloaded.
//!   A file is stale only when the process is gone, its start time differs, or the boot differs.
//! - **A missing reading is never 0.** A size that is not known is `None`; one that is an
//!   estimate says so (`mib_measured: false`).
//! - A write that fails is one log line and never stops the app.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::Caps;
use crate::route_local::{record, Machine, Proc};

/// The file's format.
pub const VERSION: u64 = 1;
/// The longest owner id.
pub const OWNER_MAX: usize = 48;
/// Seconds the boot time may differ between two readings of the same boot (the uptime clock and
/// the wall clock are read a moment apart).
pub const BOOT_SLACK_S: u64 = 60;
/// The largest card or main memory size (MiB) a file may say: 1 TiB, as the data's own bound.
pub const MIB_MAX: u64 = 1024 * 1024;
/// The largest context a file may say.
pub const CONTEXT_MAX: u64 = 1 << 30;
/// How many listed names a scan keeps per file it may read: stale files and junk names are looked
/// at (cheaply) without counting toward the cap, up to this many times the cap.
pub const LOOK_FACTOR: usize = 4;
/// The class of a model that serves no role of the data.
pub const OTHER: &str = "other";

/// What kind of program wrote a file. Words only ("another AI job"): an unknown value reads as
/// [`App::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Workbench,
    Thicket,
    Queue,
    Private,
    Other,
}

impl<'de> Deserialize<'de> for App {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<App, D::Error> {
        let s = String::deserialize(d)?;
        Ok(match s.as_str() {
            "workbench" => App::Workbench,
            "thicket" => App::Thicket,
            "queue" => App::Queue,
            "private" => App::Private,
            _ => App::Other,
        })
    }
}

impl App {
    /// The prefix of an owner id of this kind.
    fn prefix(self) -> &'static str {
        match self {
            App::Workbench => "wb",
            App::Thicket => "th",
            App::Queue => "q",
            App::Private => "pv",
            App::Other => "ot",
        }
    }
}

/// An owner id as the file name and the `owner` field say it: `[a-z0-9-]{1,48}`.
pub fn owner_ok(s: &str) -> bool {
    (1..=OWNER_MAX).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// This app's owner id: `<prefix>-<pid>-<start>` (`0` when the start time can't be read).
pub fn owner_id(app: App, pid: u32, started: Option<u64>) -> String {
    format!("{}-{pid}-{}", app.prefix(), started.unwrap_or(0))
}

fn class_ok(s: &str) -> bool {
    (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase())
}

/// One model an app holds on the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The model server's id (`lm-studio`).
    pub runtime: String,
    /// The name the load was given: the only thing its owner ever unloads by.
    pub instance: String,
    /// The server's id of the model (`private` for an app that doesn't say).
    pub model: String,
    /// The eviction class: a role id of the data, or [`OTHER`].
    pub class: String,
    /// The context it was loaded with.
    pub context: u64,
    /// How it sits on the card: `all-gpu`, or the data's name for a split.
    pub fit: String,
    /// Card memory in MiB: the measured number for this model, rung and fit mode, else an
    /// estimate; `None` when nothing is known (never 0 for unknown).
    pub mib: Option<u64>,
    /// `mib` was measured on this PC. An estimate never counts toward "fits".
    pub mib_measured: bool,
    /// Main memory in MiB for a split load; `None` when all on the card.
    #[serde(default)]
    pub ram_mib: Option<u64>,
    /// One of the owner's holds is on this model (a reply, a tool, a start, a wait for room).
    pub busy: bool,
    /// Seconds since 1970 when it was loaded.
    pub since: u64,
    /// Seconds since 1970 of its last use (a hold beginning or ending).
    pub last_use: u64,
}

impl Entry {
    fn valid(&self) -> bool {
        (1..=32).contains(&self.runtime.len())
            && self
                .runtime
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && record::plain_id(&self.instance)
            && record::plain_id(&self.model)
            && class_ok(&self.class)
            && self.context > 0
            && !self.fit.is_empty()
            && self.fit.len() <= 32
            && self
                .fit
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            // A "measured" claim without a number, or with 0, is no measurement.
            && (!self.mib_measured || self.mib.is_some_and(|m| m > 0))
            && self.mib.is_none_or(|m| m <= MIB_MAX)
            && self.ram_mib.is_none_or(|m| m <= MIB_MAX)
            && self.context <= CONTEXT_MAX
    }
}

/// The file as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub version: u64,
    pub owner: String,
    pub app: App,
    pub pid: u32,
    #[serde(default)]
    pub pid_started: Option<u64>,
    /// The boot time in seconds since 1970 (None when it can't be read).
    #[serde(default)]
    pub boot: Option<u64>,
    /// This owner runs a request watcher (later slices). False now.
    pub answers: bool,
    pub entries: Vec<Entry>,
}

/// Whether the owner of a file could be told to be running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    /// The process runs, with the start time the file names.
    Running,
    /// The process can't be told: kept, and its entries are foreign.
    Unknown,
}

/// One other (or our own) app's file that passed every check and is not stale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resident {
    pub owner: String,
    pub app: App,
    pub pid: u32,
    pub answers: bool,
    pub entries: Vec<Entry>,
    /// Counted through the free reading only: never asked, never unloaded.
    pub foreign: bool,
}

/// What reading the folder found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// The files that can be used, by owner id.
    pub residents: Vec<Resident>,
    /// The owners whose files are stale (ignored; a later slice's lock holder deletes them).
    pub stale: Vec<String>,
    /// Files skipped as bad (too big, not JSON, another version, a name that isn't the owner,
    /// an entry that isn't valid).
    pub skipped: usize,
    /// More files were in the folder than the cap lets a reader look at.
    pub over_cap: bool,
}

/// Reads the folder: every `<owner>.json`, checked. Never writes. A missing or unreadable folder
/// is an empty scan. `boot` is this PC's boot time as the caller reads it (None: no boot check).
pub fn scan(dir: &Path, caps: Caps, m: &dyn Machine, boot: Option<u64>) -> Scan {
    let mut out = Scan::default();
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    // Only names that can be an owner's file are kept, and only the first `files_max *
    // LOOK_FACTOR` of them in name order (a bounded set: a folder of millions of names costs no
    // more than the cap). The order is the name's, not the disk's, so the cap keeps the same files.
    let keep = caps.files_max.saturating_mul(LOOK_FACTOR);
    let mut names: BTreeSet<(String, PathBuf)> = BTreeSet::new();
    for e in read.flatten() {
        let name = e.file_name();
        let Some(owner) = name
            .to_str()
            .and_then(|n| n.strip_suffix(".json"))
            .filter(|o| owner_ok(o))
        else {
            // Another kind of file or a folder (requests, replies, a temporary file): not ours.
            continue;
        };
        names.insert((owner.to_string(), e.path()));
        if names.len() > keep {
            names.pop_last();
            out.over_cap = true;
        }
    }
    // Live files count toward the cap; stale ones (a dead run's leftovers, never deleted by a
    // reader) do not, so leftovers can't push real files out.
    let mut live_files = 0usize;
    for (owner, path) in names {
        if live_files >= caps.files_max {
            out.over_cap = true;
            break;
        }
        match read_one(&path, &owner, caps) {
            Err(why) => {
                said_once(&path, why);
                out.skipped += 1;
            }
            Ok(file) => match live(&file, m, boot) {
                None => out.stale.push(owner),
                Some(l) => {
                    live_files += 1;
                    out.residents.push(Resident {
                        owner,
                        app: file.app,
                        pid: file.pid,
                        answers: file.answers,
                        entries: file.entries,
                        foreign: l == Live::Unknown,
                    });
                }
            },
        }
    }
    out
}

/// One file, strictly. The error is words for the log.
fn read_one(path: &Path, owner: &str, caps: Caps) -> Result<File, &'static str> {
    let bytes = match crate::context::read_capped_to(path, caps.file_max_bytes) {
        Ok(Some(b)) => b,
        Ok(None) => return Err("it is gone"),
        Err(_) => return Err("it can't be read as a plain file within the size cap"),
    };
    let file: File = serde_json::from_slice(&bytes).map_err(|_| "it isn't this format")?;
    if file.version != VERSION {
        return Err("it is another version");
    }
    if file.owner != owner {
        return Err("its owner isn't its file name");
    }
    if file.pid == 0 {
        return Err("it names no process");
    }
    if file.entries.len() > caps.entries_max {
        return Err("it lists too many entries");
    }
    let mut seen = BTreeSet::new();
    if !file
        .entries
        .iter()
        .all(|e| e.valid() && seen.insert(e.instance.as_str()))
    {
        return Err("an entry isn't valid");
    }
    Ok(file)
}

/// Whether the file's owner is running: None when stale (gone, another start of that process id,
/// another boot), else whether it could be told.
fn live(f: &File, m: &dyn Machine, boot: Option<u64>) -> Option<Live> {
    if let (Some(mine), Some(theirs)) = (boot, f.boot) {
        if mine.abs_diff(theirs) > BOOT_SLACK_S {
            return None;
        }
    }
    match m.process(f.pid) {
        Proc::Gone => None,
        Proc::Running { started } => match f.pid_started {
            Some(s) if s != started => None,
            Some(_) => Some(Live::Running),
            // No start time to compare: a running process id proves nothing about this file's
            // owner (a reused id, or a file that borrows one). Kept, but foreign.
            None => Some(Live::Unknown),
        },
        Proc::Unknown => Some(Live::Unknown),
    }
}

/// Says why a file was skipped, once per file for this run.
fn said_once(path: &Path, why: &str) {
    static SAID: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() < 256 && said.insert(path.to_path_buf()) {
        log::warn!(
            "workbench: a graphics-card file ({}) is skipped: {why}",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("?")
        );
    }
}

/// The clock, in seconds since 1970 (a test gives its own).
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The system clock.
pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    })
}

/// This app's own file, in memory and on disk. Cheap to clone: the clones share one state, so the
/// route (loads) and the warm-up (holds) write the same file.
#[derive(Clone)]
pub struct Own {
    inner: Arc<Mutex<State>>,
    clock: Clock,
}

struct State {
    path: PathBuf,
    file: File,
    caps: Caps,
    /// The newest busy order applied (an older one that arrives late is ignored).
    seq: u64,
    /// The classes busy as of that order: a load made under a hold is written busy.
    busy: BTreeSet<String>,
    /// Every role each held instance serves (its `class` is only the first): a hold through any
    /// of them makes it busy. Not part of the file.
    roles: std::collections::BTreeMap<String, BTreeSet<String>>,
}

impl State {
    /// Whether an entry is busy under the busy set `busy` (`""` is every entry).
    fn busy_for(&self, e: &Entry) -> bool {
        self.busy.contains("")
            || self.busy.contains(&e.class)
            || self
                .roles
                .get(&e.instance)
                .is_some_and(|r| r.iter().any(|x| self.busy.contains(x)))
    }
}

impl Own {
    /// This app's file in `dir`, as `app` with process `pid` (started at `started`, on the PC
    /// booted at `boot`). Nothing is written until an entry is.
    pub fn new(
        dir: &Path,
        caps: Caps,
        app: App,
        who: (u32, Option<u64>),
        boot: Option<u64>,
    ) -> Own {
        let (pid, started) = who;
        let owner = owner_id(app, pid, started);
        Own {
            inner: Arc::new(Mutex::new(State {
                path: dir.join(format!("{owner}.json")),
                file: File {
                    version: VERSION,
                    owner,
                    app,
                    pid,
                    pid_started: started,
                    boot,
                    answers: false,
                    entries: Vec::new(),
                },
                caps,
                seq: 0,
                busy: BTreeSet::new(),
                roles: Default::default(),
            })),
            clock: system_clock(),
        }
    }

    /// The same with another clock (tests).
    pub fn with_clock(mut self, clock: Clock) -> Own {
        self.clock = clock;
        self
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// This app's owner id.
    pub fn owner(&self) -> String {
        self.state().file.owner.clone()
    }

    /// The file's path.
    pub fn path(&self) -> PathBuf {
        self.state().path.clone()
    }

    /// The seconds since 1970 now, on this file's clock.
    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// The entries held now.
    pub fn entries(&self) -> Vec<Entry> {
        self.state().file.entries.clone()
    }

    /// Notes a load (replacing one of the same instance) and writes the file. An entry that isn't
    /// valid is not written (one log line). Past the entries cap the oldest goes.
    pub fn put(&self, e: Entry) {
        self.put_roles(e, Vec::new());
    }

    /// [`Own::put`] for a model that serves `roles` (its class is the first): a hold through any
    /// of them makes it busy. The entry is written busy when a hold is already on it.
    pub fn put_roles(&self, mut e: Entry, roles: Vec<String>) {
        let mut s = self.state();
        if !e.valid() {
            log::warn!("workbench: a graphics-card entry wasn't valid and isn't written");
            return;
        }
        s.file.entries.retain(|x| x.instance != e.instance);
        while s.file.entries.len() >= s.caps.entries_max {
            let gone = s.file.entries.remove(0);
            s.roles.remove(&gone.instance);
        }
        s.roles
            .insert(e.instance.clone(), roles.into_iter().collect());
        e.busy = s.busy_for(&e);
        s.file.entries.push(e);
        s.save();
    }

    /// Forgets a load that is gone; the file is removed with its last entry. True when it was
    /// held.
    pub fn remove(&self, instance: &str) -> bool {
        let mut s = self.state();
        let n = s.file.entries.len();
        s.file.entries.retain(|x| x.instance != instance);
        s.roles.remove(instance);
        let had = s.file.entries.len() != n;
        if had {
            s.save();
        }
        had
    }

    /// Tells which classes are busy now (an entry is busy when its class is listed, or `""` is:
    /// the data names no roles). `seq` orders the calls: an older one is ignored. The file is
    /// rewritten only when an entry's flag changed; `last_use` moves with it.
    pub fn set_busy(&self, busy: &BTreeSet<String>, seq: u64) {
        let now = self.now();
        let mut s = self.state();
        if seq < s.seq {
            return;
        }
        s.seq = seq;
        s.busy = busy.clone();
        let mut changed = false;
        let mut entries = std::mem::take(&mut s.file.entries);
        for e in &mut entries {
            let b = s.busy_for(e);
            if e.busy != b {
                e.busy = b;
                e.last_use = now;
                changed = true;
            }
        }
        s.file.entries = entries;
        if changed {
            s.save();
        }
    }
}

impl State {
    /// Writes the file, or removes it when nothing is held. Only this app's own path is ever
    /// touched.
    fn save(&self) {
        let r = if self.file.entries.is_empty() {
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            self.write()
        };
        if let Err(e) = r {
            log::warn!(
                "workbench: this app's graphics-card file wasn't written ({})",
                e.kind()
            );
        }
    }

    fn write(&self) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = serde_json::to_string_pretty(&self.file)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        text.push('\n');
        record::put(&self.path, text.as_bytes())
    }
}
