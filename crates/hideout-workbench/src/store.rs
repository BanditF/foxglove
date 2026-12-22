//! The Workbench's conversation store (A3 plan §2.1): `conversations.json`, the index, written
//! atomically with one `.bak` kept, and one append-only transcript per conversation.
//!
//! - (F6 S4) The folder is `<FOXGLOVE_CONFIG_DIR>\workbench\` when that is set (tests, lab), else
//!   the data root the hub hands (`HIDEOUT_DATA_ROOT`, [`data_dir_for`]; the old folder is copied
//!   into it by `migrate`), else, for a hub older than contract 1.48, the hub's
//!   folder's `workbench\`: `HIDEOUT_CONFIG_DIR` (a lab hub), `HIDEOUT_HOME`, else
//!   `%LOCALAPPDATA%\Hideout` ([`hub_home_from`]). A Workbench started by any hub but the user's
//!   own never falls back to `%LOCALAPPDATA%`. It is never the user's own Claude folder.
//! - The index is `{"version":1,"conversations":[…],"pending_forget":[…]}`. A write goes to
//!   `.tmp`, is flushed to the disk, and replaces the index in one move (`MoveFileExW` with
//!   `REPLACE_EXISTING | WRITE_THROUGH`). A save keeps the last good index as `.bak` first (the
//!   `.bak` is one write behind); a delete and its settle write the new index to `.bak` first,
//!   then to the main file (so after them `.bak` equals the index, and after a crash between
//!   the two moves it can be one write ahead). Open reads the main file first and the `.bak`
//!   only when the main file is unreadable. That is safe: the main file is never newer than the
//!   `.bak` after a delete, and a `.bak` one write ahead holds the removal with its pending
//!   cleanup, never the deleted chat as live. If the main write of a delete fails, the `.bak`
//!   is put back, so a failed delete stays failed. Stale `.tmp` files go when the store opens.
//!   The app is the only writer.
//! - `transcripts\<id>.jsonl` holds one line per event, as received or sent; the page is drawn
//!   from it. A torn last line is skipped when read.
//! - No key, no child environment and no model server token is ever written here.
//!
//! Names (titles, folders) are untrusted plain text: they are kept as given and cleaned where
//! they are shown.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::transcript::Carried;

use crate::route_local::Memory;

/// The index's format version. A newer one is never written over.
pub const VERSION: u32 = 1;
/// The index file.
pub const INDEX: &str = "conversations.json";
/// Bytes of one transcript read at once, at most ([`Store::read_record`]).
pub const RECORD_BYTES: u64 = 96 * 1024 * 1024;
/// The transcripts folder.
pub const TRANSCRIPTS: &str = "transcripts";
/// The most characters of a title kept in the index (the list shows 60).
pub const TITLE_KEPT: usize = 200;

/// Where the title came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleFrom {
    /// The engine sent one (`session_info_update`).
    Engine,
    /// The first line of the first message.
    Message,
}

/// The model a conversation runs on: the route's pin and the name shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPin {
    pub pin: Option<String>,
    pub name: String,
}

/// One conversation in the index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// 32 lowercase hex digits: a valid child row id ([`id_ok`]).
    pub id: String,
    pub title: String,
    pub title_from: TitleFrom,
    /// The folder as the user picked it.
    pub folder: String,
    /// `local` or `key`.
    pub route: String,
    /// The engine's id (`claude-agent`) and version.
    pub engine: String,
    pub engine_version: String,
    pub model: ModelPin,
    /// The engine's own conversation id, once it gave one.
    pub session: Option<String>,
    /// The mode the user picked; none while in the safe mode.
    pub user_mode: Option<String>,
    /// Milliseconds since 1970 (UTC).
    pub created: u64,
    pub last_active: u64,
    /// (W3-3) The memory this conversation asks for, kept when it was made from the Engines
    /// default. Only Long is written: a missing (older) or unusable value is Everyday, what such
    /// a conversation had.
    #[serde(
        default,
        skip_serializing_if = "is_everyday",
        deserialize_with = "lenient_memory"
    )]
    pub memory: Memory,
    /// (G2) The role this conversation began with (a `[[role]]` id of the models file), kept for
    /// good like `route`. Only a role other than the first is written, so a conversation on the
    /// first role is byte for byte as before; a missing, unknown or odd value is the first role.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_name"
    )]
    pub role: Option<String>,
    /// (#1883) The workspace this conversation belongs to. None is the default workspace and
    /// is not written; a missing or odd value is the default.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_name"
    )]
    pub ws: Option<String>,
}

/// A kept role or workspace id, read leniently: anything but a short lowercase name is none (the
/// first role, the default workspace), so one odd value never drops its entry.
pub(crate) fn lenient_name<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_str()
        .filter(|r| {
            !r.is_empty()
                && r.len() <= crate::route_local::MAX_ROLE_LEN
                && r.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        })
        .map(str::to_string))
}

fn is_everyday(m: &Memory) -> bool {
    *m == Memory::Everyday
}

/// A kept memory choice, read leniently: anything but "long" is Everyday, so one odd value never
/// makes the whole index unreadable.
fn lenient_memory<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Memory, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v.as_str().and_then(Memory::from_word) {
        Some(m) => m,
        None => Memory::Everyday,
    })
}

impl Serialize for Memory {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.word())
    }
}

/// A deleted conversation whose cleanup isn't finished (S5): written into the index in the same
/// write that removes its entry, so a crash or a file in use leaves the cleanup to try again
/// (at the app's next start, and on Try again). Removed once everything went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    /// The conversation's id: it names its transcript and Undo folder.
    pub id: String,
    /// Its title, for the line that says a copy was kept.
    #[serde(default)]
    pub title: String,
    /// The folder as the user picked it (the engine's copy is keyed by it).
    pub folder: String,
    /// The engine's own conversation id, if it had one.
    pub session: Option<String>,
    /// When it was deleted, milliseconds since 1970 (UTC).
    #[serde(default)]
    pub since: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Index {
    version: u32,
    conversations: Vec<Entry>,
    /// Engine copies whose delete must be tried again (S5). Kept as read.
    pending_forget: Vec<Value>,
}

impl Default for Index {
    fn default() -> Index {
        Index {
            version: VERSION,
            conversations: Vec::new(),
            pending_forget: Vec::new(),
        }
    }
}

/// How the index was found when the store opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opened {
    /// No index yet.
    Fresh,
    /// The index, read.
    Read,
    /// The index couldn't be read and the `.bak` (one write behind, or equal to it after a delete or settle) was: the unread index was
    /// moved aside to this file, never deleted.
    FromBackup(PathBuf),
    /// Some entries couldn't be read and were left out; the index as it was is kept in this
    /// file, never deleted.
    Repaired { aside: PathBuf, dropped: usize },
    /// The index and the `.bak` were both unreadable: the index was moved aside to this file
    /// (never deleted) and the store starts empty.
    SetAside(PathBuf),
    /// The index is from a newer Workbench: it is never written over.
    Newer(u32),
    /// An index that couldn't be read couldn't be moved aside either: what could be read is
    /// shown, and nothing is written.
    Stuck,
    /// Another Workbench holds the store: it is read, never written.
    InUse,
    /// An unfinished copy sits in the new data root and this folder is the old one: it is read,
    /// never written, never locked or made. A file written here would make the next start copy
    /// over, and wipe, the unfinished copy.
    Unfinished,
}

impl Opened {
    /// Whether the store may be written after opening like this.
    pub fn writable(&self) -> bool {
        !matches!(
            self,
            Opened::Newer(_) | Opened::Stuck | Opened::InUse | Opened::Unfinished
        )
    }
}

/// The function that moves the written `.tmp` over the index; a test swaps it to tear a write.
pub type Replace = fn(&Path, &Path) -> io::Result<()>;

/// A transcript as it was read ([`Store::read_record`]).
pub struct Record {
    /// Its events, oldest first.
    pub lines: Vec<Value>,
    /// What came before them, when the record is too long to read in full.
    pub before: Option<Box<Carried>>,
}

/// The store of one Workbench.
pub struct Store {
    dir: PathBuf,
    index: Index,
    /// The bytes of the last good index on disk, written to `.bak` before each replace.
    last_good: Option<Vec<u8>>,
    opened: Opened,
    replace: Replace,
    /// [`RECORD_BYTES`].
    record_limit: u64,
    /// `conversations.lock`, held with no sharing while the store is open: one writer.
    _lock: Option<File>,
}

/// Milliseconds since 1970, UTC.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The Workbench's data folder: `<FOXGLOVE_CONFIG_DIR>\workbench` (tests and the lab), else
/// `<hub folder>\workbench` ([`hub_home_from`]). `None` when none is set.
pub fn data_dir() -> Option<PathBuf> {
    data_dir_from(|k| std::env::var_os(k))
}

/// Where [`data_dir_for`] found the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `FOXGLOVE_CONFIG_DIR` (tests, lab): never migrated.
    Lab,
    /// The data root the hub handed.
    Handed,
    /// The hub's folder, guessed (a hub older than contract 1.48): never migrated.
    OlderHub,
    /// (#2007) A hub older than contract 1.48 that handed no root, but the root in its own
    /// folder (`app-data\hideout.workbench`, `lab-app-data` for a lab hub) holds the finished
    /// copy's marker or an unfinished copy. Opened like a handed root, so that the old folder
    /// is only compared with the copy (the page note) and the conversations are not hidden.
    OlderHubRoot,
}

/// [`data_dir_for`] with the process's environment (the one place the app's start reads it).
pub fn data_dir_for_env(handed: Option<&Path>) -> Option<(PathBuf, Source)> {
    data_dir_for_with(handed, |k| std::env::var_os(k), |p| p.is_file())
}

/// (F6 S4) The data folder in order: `FOXGLOVE_CONFIG_DIR`, then the root the hub `handed`
/// (`Launch.data_root`, already checked by the SDK), then today's derivation.
pub fn data_dir_for(
    handed: Option<&Path>,
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<(PathBuf, Source)> {
    data_dir_for_with(handed, var, |p| p.is_file())
}

/// [`data_dir_for`] with `exists` saying whether a file is there. (#2007) With no handed root
/// (a hub older than contract 1.48), the hub's own `app-data\hideout.workbench` is used when
/// it holds `migrated.json` or an unfinished copy: the old `<hub>\workbench` is no longer the
/// live folder after the move, and opening it would hide what was saved in the root.
pub fn data_dir_for_with(
    handed: Option<&Path>,
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
    exists: impl Fn(&Path) -> bool,
) -> Option<(PathBuf, Source)> {
    if var("FOXGLOVE_CONFIG_DIR").is_some_and(|v| !v.is_empty()) {
        return data_dir_from(var).map(|d| (d, Source::Lab));
    }
    if let Some(root) = handed {
        return Some((root.to_path_buf(), Source::Handed));
    }
    if let Some(hub) = hub_home_from(&var) {
        let lab = var("HIDEOUT_CONFIG_DIR").is_some_and(|v| !v.is_empty());
        let base = if lab { "lab-app-data" } else { "app-data" };
        let root = hub.join(base).join(crate::service::ID);
        if exists(&root.join(crate::migrate::MARKER)) || exists(&root.join(crate::migrate::PARTIAL))
        {
            return Some((root, Source::OlderHubRoot));
        }
    }
    data_dir_from(var).map(|d| (d, Source::OlderHub))
}

/// (F6 S4) The folder a process that is not the hub's child (`recall`) must read, the way the
/// running app resolves it. `FOXGLOVE_CONFIG_DIR`; else the data root that holds
/// `migrated.json` (the marker means "the root is the live folder": a copy was finished, or
/// there was nothing to copy): the handed `HIDEOUT_DATA_ROOT`, else the hub's
/// `app-data\hideout.workbench` (`lab-app-data` for a lab hub, `HIDEOUT_CONFIG_DIR` set); else
/// the old `<hub>\workbench`. A handed root without the marker is not trusted: the app may have
/// stayed on the old folder (both have data, a torn copy, a lock, a link). `exists` says
/// whether a file is there.
pub fn live_data_dir_from(
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
    exists: impl Fn(&Path) -> bool,
) -> Option<(PathBuf, Source)> {
    if var("FOXGLOVE_CONFIG_DIR").is_some_and(|v| !v.is_empty()) {
        return data_dir_from(&var).map(|d| (d, Source::Lab));
    }
    let marked = |r: &Path| exists(&r.join(crate::migrate::MARKER));
    // (#2006) A root holding an unfinished copy: the app opens the old folder read-only, and
    // anything written there would make the next start wipe the copy. Nothing is written.
    let unfinished = |r: &Path| exists(&r.join(crate::migrate::PARTIAL)) && !marked(r);
    let handed = var("HIDEOUT_DATA_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| foxglove_plugin::hideout::check_data_root(p, &|_| false).is_ok());
    if handed.as_deref().is_some_and(unfinished) {
        return None;
    }
    if let Some(h) = handed.filter(|h| marked(h)) {
        return Some((h, Source::Handed));
    }
    let hub = hub_home_from(&var)?;
    let lab = var("HIDEOUT_CONFIG_DIR").is_some_and(|v| !v.is_empty());
    let id = crate::service::ID;
    if lab && unfinished(&hub.join("lab-app-data").join(id)) {
        return None;
    }
    if lab && marked(&hub.join("lab-app-data").join(id)) {
        return Some((hub.join("lab-app-data").join(id), Source::Handed));
    }
    let root = hub.join("app-data").join(id);
    if unfinished(&root) {
        return None;
    }
    if marked(&root) {
        return Some((root, Source::Handed));
    }
    Some((hub.join("workbench"), Source::OlderHub))
}

/// [`live_data_dir_from`] with the process's environment and file system.
pub fn live_data_dir() -> Option<(PathBuf, Source)> {
    live_data_dir_from(|k| std::env::var_os(k), |p| p.is_file())
}

/// [`data_dir`] with the variables from `var`.
pub fn data_dir_from(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(dir) = var("FOXGLOVE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join("workbench"));
    }
    hub_home_from(var).map(|h| h.join("workbench"))
}

/// The hub's own folder, found the way the hub finds it (contract §2.3). `None` when none of
/// the variables is set.
pub fn hub_home() -> Option<PathBuf> {
    hub_home_from(|k| std::env::var_os(k))
}

/// [`hub_home`] with the variables from `var`: `HIDEOUT_CONFIG_DIR` (a lab hub's scratch
/// profile, which the apps it starts inherit), else `HIDEOUT_HOME` (tests), else
/// `%LOCALAPPDATA%\Hideout`. (A3 S6) A lab hub's Workbench so never writes the user's folder.
///
/// A contained start (AppContainer) gets neither variable from its hub, so the last one would be
/// the user's folder even under a lab hub. The hub's pipe tells them apart: any hub folder but
/// the default one names its pipe with the folder's suffix (`.` and 16 hex digits, contract
/// §8.2), and a user name never holds a `.`. With such a pipe and no hub folder given, there is
/// no folder (`None`), never the user's.
pub fn hub_home_from(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let get = |k: &str| var(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    get("HIDEOUT_CONFIG_DIR")
        .or_else(|| get("HIDEOUT_HOME"))
        .or_else(|| {
            let pipe = var("HIDEOUT_PIPE").map(|p| p.to_string_lossy().into_owned());
            if pipe.as_deref().is_some_and(names_another_hub) {
                return None;
            }
            get("LOCALAPPDATA").map(|d| d.join("Hideout"))
        })
}

/// Whether a router pipe name carries a hub folder's suffix: it ends in `.` and 16 lower-case
/// hex digits (`hideout_router::server::folder_suffix`), which only a hub on another folder
/// than the default one has.
pub fn names_another_hub(pipe: &str) -> bool {
    let b = pipe.as_bytes();
    b.len() > 17
        && b[b.len() - 17] == b'.'
        && b[b.len() - 16..]
            .iter()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `id` names a conversation: 32 lowercase hex digits (also a valid child row id).
pub fn id_ok(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A new conversation id, 32 lowercase hex digits, that `taken` doesn't hold. The bits come
/// from the standard library's randomly keyed hasher, the time and a counter.
pub fn new_id(taken: impl Fn(&str) -> bool) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let half = || RandomState::new().hash_one((n, nanos, std::process::id()));
        let id = format!("{:016x}{:016x}", half(), half());
        if !taken(&id) {
            return id;
        }
    }
}

/// Replaces `to` with `from` in one move that reaches the disk before it returns: `from` is
/// flushed, a link at `to` is refused (one shared helper, #1827).
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    hideout_acl::replace_file(from, to)
}

/// What reading one index file found.
enum Parsed {
    /// Every entry read.
    Good(Index),
    /// Some entries couldn't be used and were left out: one that doesn't read, or a bad or
    /// repeated id (an id names files).
    Partial(Index, usize),
    Newer(u32),
    /// Not an index at all.
    Broken,
}

fn parse(bytes: &[u8]) -> Parsed {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return Parsed::Broken;
    };
    let Some(version) = v.get("version").and_then(Value::as_u64) else {
        return Parsed::Broken;
    };
    if version > u64::from(VERSION) {
        return Parsed::Newer(u32::try_from(version).unwrap_or(u32::MAX));
    }
    let list = |k: &str| match v.get(k) {
        None => Some(Vec::new()),
        Some(Value::Array(a)) => Some(a.clone()),
        Some(_) => None,
    };
    let (Some(list), Some(pending_forget)) = (list("conversations"), list("pending_forget")) else {
        return Parsed::Broken;
    };
    let mut seen = std::collections::HashSet::new();
    let mut dropped = 0;
    let mut conversations = Vec::new();
    for raw in list {
        match serde_json::from_value::<Entry>(raw) {
            Ok(e) if id_ok(&e.id) && !e.folder.is_empty() && seen.insert(e.id.clone()) => {
                conversations.push(e)
            }
            _ => dropped += 1,
        }
    }
    let index = Index {
        version: VERSION,
        conversations,
        pending_forget,
    };
    if dropped == 0 {
        Parsed::Good(index)
    } else {
        Parsed::Partial(index, dropped)
    }
}

/// `conversations.lock` in `dir`, opened with no sharing: `None` while another holds it.
pub(crate) fn lock(dir: &Path) -> Option<File> {
    let mut o = OpenOptions::new();
    o.create(true).truncate(false).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    o.open(dir.join("conversations.lock")).ok()
}

/// `conversations.lock` in `dir` taken as the store takes it, when the file is there (never
/// made): `Ok(None)` when there is none, an error while another Workbench holds it.
pub(crate) fn lock_if_present(dir: &Path) -> std::io::Result<Option<File>> {
    let path = dir.join("conversations.lock");
    if !path.exists() {
        return Ok(None);
    }
    let mut o = OpenOptions::new();
    o.write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    o.open(path).map(Some)
}

impl Store {
    /// Opens the store in `dir` (made if missing). See [`Opened`].
    pub fn open(dir: &Path) -> (Store, Opened) {
        Store::open_with(dir, replace_file)
    }

    /// [`Store::open`] with another replace step (tests tear writes with it).
    pub fn open_with(dir: &Path, replace: Replace) -> (Store, Opened) {
        Store::open_holding(dir, replace, None)
    }

    /// Opens the old folder read-only while an unfinished copy sits in the data root
    /// ([`Opened::Unfinished`]): what reads is listed; nothing is made, locked, moved or written.
    pub fn open_unfinished(dir: &Path, replace: Replace) -> (Store, Opened) {
        (
            Store::read_only(dir, replace, Opened::Unfinished),
            Opened::Unfinished,
        )
    }

    /// The index as it reads, never written: `why` says what is holding the store.
    fn read_only(dir: &Path, replace: Replace, why: Opened) -> Store {
        let read = |p: &Path| std::fs::read(p).ok();
        let bak = dir.join(format!("{INDEX}.bak"));
        let source = match read(&dir.join(INDEX)).as_deref().map(parse) {
            Some(Parsed::Good(i) | Parsed::Partial(i, _)) => Some(i),
            _ => match read(&bak).map(|b| parse(&b)) {
                Some(Parsed::Good(i) | Parsed::Partial(i, _)) => Some(i),
                _ => None,
            },
        };
        Store {
            dir: dir.to_path_buf(),
            index: source.unwrap_or_default(),
            last_good: None,
            opened: why,
            replace,
            record_limit: RECORD_BYTES,
            _lock: None,
        }
    }

    /// [`Store::open_with`] on a lock the caller already holds (`migrate` takes the folder's lock
    /// before it decides and keeps it up to here, so no other Workbench gets in between).
    pub fn open_holding(dir: &Path, replace: Replace, taken: Option<File>) -> (Store, Opened) {
        let _ = std::fs::create_dir_all(dir);
        let main = dir.join(INDEX);
        let bak = dir.join(format!("{INDEX}.bak"));
        let read = |p: &Path| std::fs::read(p).ok();
        let held = taken.or_else(|| lock(dir));
        let mut store = Store {
            dir: dir.to_path_buf(),
            index: Index::default(),
            last_good: None,
            opened: Opened::Fresh,
            replace,
            record_limit: RECORD_BYTES,
            _lock: None,
        };
        let main_bytes = read(&main);
        let main_parsed = main_bytes.as_deref().map(parse);
        // Another Workbench writes here: read what reads, move nothing, write nothing.
        if held.is_none() {
            let store = Store::read_only(dir, replace, Opened::InUse);
            return (store, Opened::InUse);
        }
        store._lock = held;
        // A write that stopped halfway leaves its temp file: it holds an index (titles, folders),
        // and no later write reads it. Gone before anything is read or written (L3a, #2123).
        for tmp in [format!("{INDEX}.tmp"), format!("{INDEX}.bak.tmp")] {
            let _ = std::fs::remove_file(dir.join(tmp));
        }
        // Moves the unreadable index aside (never deleted), or says why not.
        let aside = |store: &mut Store| -> Option<PathBuf> {
            let to = dir.join(format!("{INDEX}.broken-{}", now_ms()));
            match std::fs::rename(&main, &to) {
                Ok(()) => Some(to),
                Err(e) => {
                    log::warn!("workbench: an unreadable index can't be moved aside: {e}");
                    store.opened = Opened::Stuck;
                    None
                }
            }
        };
        let opened = match main_parsed {
            Some(Parsed::Good(i)) => {
                store.last_good = main_bytes;
                store.index = i;
                Opened::Read
            }
            Some(Parsed::Newer(v)) => Opened::Newer(v),
            Some(Parsed::Partial(i, dropped)) => {
                store.index = i;
                match aside(&mut store) {
                    Some(aside) => Opened::Repaired { aside, dropped },
                    None => Opened::Stuck,
                }
            }
            found => {
                let backup = read(&bak).map(|b| (parse(&b), b));
                match (found.is_some(), backup) {
                    (_, Some((Parsed::Newer(v), _))) => Opened::Newer(v),
                    (_, Some((Parsed::Good(i) | Parsed::Partial(i, _), b))) => {
                        store.index = i;
                        if found.is_none() {
                            store.last_good = Some(b);
                            Opened::Read
                        } else {
                            match aside(&mut store) {
                                Some(to) => {
                                    store.last_good = Some(b);
                                    Opened::FromBackup(to)
                                }
                                None => Opened::Stuck,
                            }
                        }
                    }
                    (false, _) => Opened::Fresh,
                    (true, _) => match aside(&mut store) {
                        Some(to) => Opened::SetAside(to),
                        None => Opened::Stuck,
                    },
                }
            }
        };
        store.opened = opened.clone();
        (store, opened)
    }

    /// The store's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether writes are allowed ([`Opened::writable`]).
    pub fn writable(&self) -> bool {
        self.opened.writable()
    }

    /// How the store was found when it opened.
    pub fn opened(&self) -> &Opened {
        &self.opened
    }

    pub fn entries(&self) -> &[Entry] {
        &self.index.conversations
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.index.conversations.iter().find(|e| e.id == id)
    }

    /// Adds `entry`, or replaces the one with its id, and writes the index. On failure nothing
    /// changes, in memory or on disk.
    pub fn put(&mut self, entry: Entry) -> io::Result<()> {
        if !id_ok(&entry.id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a conversation id",
            ));
        }
        let before = self.index.conversations.clone();
        match self
            .index
            .conversations
            .iter_mut()
            .find(|e| e.id == entry.id)
        {
            Some(e) => *e = entry,
            None => self.index.conversations.push(entry),
        }
        let saved = self.save();
        if saved.is_err() {
            self.index.conversations = before;
        }
        saved
    }

    /// The deleted conversations whose cleanup isn't finished, oldest first: those that read
    /// with a valid id (others are kept in the file as they are, never acted on).
    pub fn pending(&self) -> Vec<Pending> {
        self.index
            .pending_forget
            .iter()
            .filter_map(|v| serde_json::from_value::<Pending>(v.clone()).ok())
            .filter(|p| id_ok(&p.id) && !p.folder.is_empty())
            .collect()
    }

    /// Deletes conversation `id` from the index and records its cleanup as `pending`, in one
    /// write: the entry is never gone without its cleanup being on the disk. On failure nothing
    /// changes, in memory or on disk.
    pub fn remove(&mut self, id: &str, pending: Pending) -> io::Result<()> {
        let before = self.index.clone();
        self.index.conversations.retain(|e| e.id != id);
        self.index.pending_forget.retain(|v| v["id"] != id);
        self.index
            .pending_forget
            .push(serde_json::to_value(&pending).map_err(io::Error::other)?);
        let saved = self.save_bak_first();
        if saved.is_err() {
            self.index = before;
        }
        saved
    }

    /// Conversation `id`'s cleanup is finished: its pending record goes.
    pub fn settle(&mut self, id: &str) -> io::Result<()> {
        if !self.index.pending_forget.iter().any(|v| v["id"] == id) {
            return Ok(());
        }
        let before = self.index.pending_forget.clone();
        self.index.pending_forget.retain(|v| v["id"] != id);
        let saved = self.save_bak_first();
        if saved.is_err() {
            self.index.pending_forget = before;
        }
        saved
    }

    /// Writes the index: `.bak` from the last good index, then `.tmp`, flushed, moved over it.
    pub fn save(&mut self) -> io::Result<()> {
        self.write_index(false)
    }

    /// [`Store::save`] for a delete and its settle (L3a, #2123): the new index goes to `.bak`
    /// first, then to the main file, so neither copy lists a deleted conversation as live. A
    /// damaged main file then reads back from a `.bak` that already holds the removal and its
    /// pending record (or its settle), never the entry as it was.
    fn save_bak_first(&mut self) -> io::Result<()> {
        self.write_index(true)
    }

    fn write_index(&mut self, bak_first: bool) -> io::Result<()> {
        if !self.writable() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "this store is read only",
            ));
        }
        std::fs::create_dir_all(&self.dir)?;
        let mut bytes = serde_json::to_vec_pretty(&self.index).map_err(io::Error::other)?;
        bytes.push(b'\n');
        let main = self.dir.join(INDEX);
        let behind = if bak_first {
            Some(&bytes)
        } else {
            self.last_good.as_ref()
        };
        if let Some(good) = behind {
            let tmp = self.dir.join(format!("{INDEX}.bak.tmp"));
            write_flushed(&tmp, good)?;
            (self.replace)(&tmp, &self.dir.join(format!("{INDEX}.bak")))?;
        }
        let tmp = self.dir.join(format!("{INDEX}.tmp"));
        let wrote = write_flushed(&tmp, &bytes).and_then(|()| (self.replace)(&tmp, &main));
        if let Err(e) = wrote {
            if bak_first {
                // The main file stays as it was, so the failed delete (or settle) stays failed:
                // the `.bak` goes back to the last good index, best effort, so a later damaged
                // main file can't complete it.
                if let Some(good) = &self.last_good {
                    let tmp = self.dir.join(format!("{INDEX}.bak.tmp"));
                    let _ = write_flushed(&tmp, good).and_then(|()| {
                        (self.replace)(&tmp, &self.dir.join(format!("{INDEX}.bak")))
                    });
                }
            }
            return Err(e);
        }
        self.last_good = Some(bytes);
        Ok(())
    }

    /// The transcript file of conversation `id`.
    pub fn transcript(&self, id: &str) -> PathBuf {
        self.dir.join(TRANSCRIPTS).join(format!("{id}.jsonl"))
    }

    /// Appends one event to `id`'s transcript, with the time it happened (`at`).
    pub fn append(&self, id: &str, event: &Value) -> io::Result<()> {
        if !id_ok(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a conversation id",
            ));
        }
        if !self.writable() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "this store is read only",
            ));
        }
        let path = self.transcript(id);
        std::fs::create_dir_all(path.parent().expect("a transcripts folder"))?;
        let mut line = json!({"at": now_ms()});
        if let (Some(l), Some(e)) = (line.as_object_mut(), event.as_object()) {
            for (k, v) in e {
                l.insert(k.clone(), v.clone());
            }
        }
        let mut bytes = serde_json::to_vec(&line).map_err(io::Error::other)?;
        bytes.push(b'\n');
        let mut f = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        // A crash can leave a torn last line with no newline: the new line starts on a line of
        // its own, or it would fuse with the fragment and be lost with it (review 1764 S3).
        let len = f.metadata()?.len();
        if len > 0 {
            use std::io::{Read, Seek, SeekFrom};
            let mut last = [0u8; 1];
            f.seek(SeekFrom::Start(len - 1))?;
            f.read_exact(&mut last)?;
            if last[0] != b'\n' {
                bytes.insert(0, b'\n');
            }
        }
        f.write_all(&bytes)?;
        // What the user sent is on the disk before an index entry can point at it; the engine's
        // many lines are only flushed.
        if event["dir"] == "out" {
            f.sync_data()
        } else {
            f.flush()
        }
    }

    /// The events of `id`'s transcript that are read, oldest first ([`Store::read_record`]).
    pub fn read_transcript(&self, id: &str) -> io::Result<Vec<Value>> {
        Ok(self.read_record(id)?.lines)
    }

    /// The events of `id`'s transcript, oldest first; a line that doesn't read (a torn last
    /// one) is skipped. `NotFound` when there is no transcript.
    ///
    /// At most the newest [`RECORD_BYTES`] are kept, from the first message of the user's in
    /// them, so that a record of any size opens in bounded memory on the app's thread. What
    /// came before is read a line at a time for the little a page needs of it
    /// ([`Carried`]). The file is never changed.
    pub fn read_record(&self, id: &str) -> io::Result<Record> {
        let mut file = self.open_transcript(id)?;
        let len = file.metadata()?.len();
        let cut = len > self.record_limit;
        // From one byte before, so that a line starting right at the limit is kept.
        let mut at = if cut { len - self.record_limit - 1 } else { 0 };
        file.seek(SeekFrom::Start(at))?;
        let mut reader = io::BufReader::new(file);
        if cut {
            at += reader.skip_until(b'\n')? as u64;
        }
        let (mut lines, mut starts) = (Vec::new(), Vec::new());
        each_line(reader, |raw| {
            if let Some(v) = event(raw) {
                lines.push(v);
                starts.push(at);
            }
            at += raw.len() as u64;
        })?;
        if !cut {
            return Ok(Record {
                lines,
                before: None,
            });
        }
        let first = lines
            .iter()
            .position(|l| l["dir"] == "out" && l["kind"] == "prompt")
            .unwrap_or(0);
        let end = starts.get(first).copied().unwrap_or(at);
        lines.drain(..first);
        let mut before = Box::<Carried>::default();
        let head = io::Read::take(self.open_transcript(id)?, end);
        each_line(io::BufReader::new(head), |raw| before.line(raw))?;
        Ok(Record {
            lines,
            before: Some(before),
        })
    }

    /// What [`crate::transcript::missing`] compares a replayed history with, from the whole
    /// record: of each update, only its kind, its text and its step's id, so that the record's
    /// pictures are not held.
    pub fn replay_marks(&self, id: &str) -> io::Result<Vec<Value>> {
        let reader = io::BufReader::new(self.open_transcript(id)?);
        let mut marks = Vec::new();
        each_line(reader, |raw| {
            let Some(v) = event(raw) else {
                return;
            };
            if v["kind"] != "update" && v["kind"] != "recovered" {
                return;
            }
            // Read, never taken from: a step's `content` is a list (its diffs), which a
            // mutable index would panic on.
            let u = &v["update"];
            marks.push(json!({"kind": "update", "update": {
                "sessionUpdate": u["sessionUpdate"].clone(),
                "content": {"text": u["content"]["text"].clone()},
                "toolCallId": u["toolCallId"].clone(),
            }}));
        })?;
        Ok(marks)
    }

    fn open_transcript(&self, id: &str) -> io::Result<std::fs::File> {
        if !id_ok(id) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no such conversation",
            ));
        }
        std::fs::File::open(self.transcript(id))
    }

    /// A smaller [`RECORD_BYTES`] (for tests).
    #[doc(hidden)]
    pub fn set_record_limit(&mut self, bytes: u64) {
        self.record_limit = bytes;
    }

    /// Removes `id`'s transcript; for a conversation that was never saved.
    pub fn drop_transcript(&self, id: &str) -> io::Result<()> {
        if !id_ok(id) {
            return Ok(());
        }
        match std::fs::remove_file(self.transcript(id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// A line of a transcript, if it reads as an event.
fn event(raw: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(raw)
        .ok()
        .filter(Value::is_object)
}

/// The lines of a transcript, one held at a time.
fn each_line(mut reader: impl io::BufRead, mut f: impl FnMut(&[u8])) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        f(&line);
    }
}

fn write_flushed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    hideout_acl::write_temp(path, bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A scratch folder next to the test binary, inside the target folder (never %TEMP%).
    pub(crate) fn scratch(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("hideout-workbench-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn replay_marks_read_a_step_update_whose_content_is_a_list() {
        let root = scratch("marks-list");
        let st = Store::open(&root).0;
        let id = "1a1b2c3d4e5f60718293a4b5c6d7e8f9";
        st.append(
            id,
            &json!({"dir": "in", "kind": "update", "update": {
                "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "in_progress",
                "content": [{"type": "diff", "path": "a.txt", "oldText": null, "newText": "x"}]}}),
        )
        .unwrap();
        let marks = st.replay_marks(id).unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0]["update"]["toolCallId"], "t1");
        assert!(marks[0]["update"]["content"]["text"].is_null());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_transcript_past_the_limit_is_read_from_a_message_of_the_users() {
        let root = scratch("record");
        let mut st = Store::open(&root).0;
        let id = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
        let events = [
            json!({"dir": "out", "kind": "prompt", "text": "one"}),
            json!({"dir": "in", "kind": "update", "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "first answer"}}}),
            json!({"dir": "out", "kind": "prompt", "text": "two"}),
            json!({"dir": "in", "kind": "ended"}),
        ];
        for e in &events {
            st.append(id, e).unwrap();
        }
        let text = std::fs::read_to_string(st.transcript(id)).unwrap();
        let lens: Vec<u64> = text.split_inclusive('\n').map(|l| l.len() as u64).collect();
        assert_eq!(lens.len(), 4);
        let kinds = |st: &Store| {
            let Record { lines, before } = st.read_record(id).unwrap();
            let cut = before.is_some();
            let kinds: Vec<String> = lines
                .iter()
                .map(|l| l["kind"].as_str().unwrap().to_string())
                .collect();
            (kinds, cut)
        };
        st.set_record_limit(text.len() as u64);
        assert_eq!(kinds(&st).0.len(), 4);
        assert!(!kinds(&st).1);
        // A line that starts right at the limit is kept; one byte less, and it is not.
        st.set_record_limit(lens[2] + lens[3]);
        assert_eq!(kinds(&st), (vec!["prompt".into(), "ended".into()], true));
        st.set_record_limit(lens[2] + lens[3] - 1);
        assert_eq!(kinds(&st), (vec!["ended".into()], true));
        // One line over the limit on its own: nothing, and said to be cut.
        st.set_record_limit(1);
        assert_eq!(kinds(&st), (Vec::new(), true));
        // What a replay is compared with still covers the whole record.
        let replayed = [events[1]["update"].clone()];
        let marks = st.replay_marks(id).unwrap();
        assert!(crate::transcript::missing(&marks, &replayed).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The index is saved from a folder deeper than the 260 characters `MoveFileExW` stops at.
    #[cfg(windows)]
    #[test]
    fn a_save_works_in_a_folder_past_260_characters() {
        let root = scratch("deep");
        let mut deep = root.clone();
        while deep.to_str().unwrap().len() < 300 {
            deep = deep.join("a-folder-with-a-long-name");
        }
        let mut st = Store::open(&deep).0;
        st.put(entry(
            "0a1b2c3d4e5f60718293a4b5c6d7e8f9",
            "C:/work",
            "deep",
            1,
        ))
        .unwrap();
        assert!(deep.join(INDEX).is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    pub(crate) fn entry(id: &str, folder: &str, title: &str, at: u64) -> Entry {
        Entry {
            id: id.into(),
            title: title.into(),
            title_from: TitleFrom::Message,
            folder: folder.into(),
            route: "local".into(),
            engine: "claude-agent".into(),
            engine_version: "0.115.1".into(),
            model: ModelPin {
                pin: Some("default".into()),
                name: "qwen/qwen4-35b-a3b".into(),
            },
            session: None,
            user_mode: None,
            created: at,
            last_active: at,
            memory: Memory::Everyday,
            role: None,
            ws: None,
        }
    }

    fn id(n: u8) -> String {
        format!("{:032x}", n)
    }

    /// (#1883) The workspace id is additive: an entry without one is the default workspace and
    /// is written as before; one with an id keeps it; an odd value never drops the entry.
    #[test]
    fn a_workspace_id_is_optional_kept_and_read_leniently() {
        let dir = scratch("ws");
        let mut old = serde_json::to_value(entry(&id(1), "C:/work", "old", 1)).unwrap();
        assert!(
            old.get("ws").is_none(),
            "the default workspace writes nothing"
        );
        let mut new = old.clone();
        new["id"] = json!(id(2));
        new["ws"] = json!("art_2-b");
        let mut odd = old.clone();
        odd["id"] = json!(id(3));
        odd["ws"] = json!({"nested": 1});
        old["title"] = json!("older");
        std::fs::write(
            dir.join(INDEX),
            json!({"version": 1, "conversations": [old, new, odd], "pending_forget": []})
                .to_string(),
        )
        .unwrap();
        let (mut s, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::Read);
        assert_eq!(s.entries().len(), 3);
        // Written again and read back.
        let first = s.get(&id(1)).cloned().unwrap();
        s.put(first).unwrap();
        drop(s);
        let raw: Value = serde_json::from_slice(&std::fs::read(dir.join(INDEX)).unwrap()).unwrap();
        let rows = raw["conversations"].as_array().unwrap();
        let of = |n: u8| rows.iter().find(|r| r["id"] == json!(id(n))).unwrap();
        assert!(of(1).get("ws").is_none());
        assert_eq!(of(2)["ws"], "art_2-b");
        assert!(of(3).get("ws").is_none(), "an odd value is the default");
        let (s, _) = Store::open(&dir);
        let again = serde_json::to_value(s.get(&id(2)).unwrap()).unwrap();
        assert_eq!(again["ws"], "art_2-b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_store_round_trips_with_its_version() {
        let dir = scratch("round");
        let (mut s, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::Fresh);
        let mut a = entry(&id(1), "C:\\dev\\fox den", "Fix the \u{202E}build", 10);
        a.session = Some("0b0e1c4e-1111-4222-8333-944455556666".into());
        s.put(a.clone()).unwrap();
        s.put(entry(&id(2), "C:\\dev\\x", "Second", 20)).unwrap();
        drop(s);
        let (s2, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::Read);
        assert_eq!(s2.entries().len(), 2);
        assert_eq!(s2.get(&id(1)), Some(&a), "kept as given, the title too");
        let raw: Value = serde_json::from_slice(&std::fs::read(dir.join(INDEX)).unwrap()).unwrap();
        assert_eq!(raw["version"], 1);
        assert_eq!(raw["pending_forget"], json!([]));
        assert_eq!(raw["conversations"][0]["title_from"], "message");
        assert!(!dir.join(format!("{INDEX}.tmp")).exists());
        // The .bak holds the index before the last write.
        let bak: Value =
            serde_json::from_slice(&std::fs::read(dir.join(format!("{INDEX}.bak"))).unwrap())
                .unwrap();
        assert_eq!(bak["conversations"].as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn torn(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::other("the power went"))
    }

    #[test]
    fn a_delete_writes_its_cleanup_in_the_same_write_and_settles_it() {
        let dir = scratch("pending");
        let (mut s, _) = Store::open(&dir);
        let mut a = entry(&id(1), "C:\\dev\\fox den", "One", 1);
        a.session = Some("0b0e1c4e-1111-4222-8333-944455556666".into());
        s.put(a.clone()).unwrap();
        s.put(entry(&id(2), "C:\\dev\\x", "Two", 2)).unwrap();
        let p = Pending {
            id: a.id.clone(),
            title: a.title.clone(),
            folder: a.folder.clone(),
            session: a.session.clone(),
            since: 5,
        };
        s.remove(&a.id, p.clone()).unwrap();
        assert!(s.get(&a.id).is_none());
        assert_eq!(s.pending(), vec![p.clone()]);
        drop(s);
        // Read back after a restart: the entry gone, the cleanup still to do.
        let (mut s, _) = Store::open(&dir);
        assert_eq!(s.entries().len(), 1);
        assert_eq!(s.pending(), vec![p.clone()]);
        s.settle(&a.id).unwrap();
        assert!(s.pending().is_empty());
        drop(s);
        let (s, _) = Store::open(&dir);
        assert!(s.pending().is_empty());
        drop(s);
        // A torn write removes nothing: the entry and its files stay as they were.
        let (mut s, _) = Store::open_with(&dir, torn);
        let two = s.get(&id(2)).cloned().unwrap();
        let p2 = Pending {
            id: two.id.clone(),
            title: two.title.clone(),
            folder: two.folder.clone(),
            session: None,
            since: 6,
        };
        assert!(s.remove(&two.id, p2).is_err());
        assert_eq!(s.get(&two.id), Some(&two));
        assert!(s.pending().is_empty());
        // A record that doesn't read, or names no conversation, is never acted on.
        s.index
            .pending_forget
            .push(json!({"id": "../x", "folder": "C:\\a"}));
        s.index.pending_forget.push(json!({"session": "x"}));
        assert!(s.pending().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_torn_write_leaves_the_old_index() {
        let dir = scratch("torn");
        let (mut s, _) = Store::open(&dir);
        s.put(entry(&id(1), "C:\\a", "One", 1)).unwrap();
        let before = std::fs::read(dir.join(INDEX)).unwrap();
        drop(s);
        let (mut s, opened) = Store::open_with(&dir, torn);
        assert_eq!(opened, Opened::Read);
        assert!(s.put(entry(&id(2), "C:\\b", "Two", 2)).is_err());
        assert_eq!(s.entries().len(), 1, "nothing changes in memory either");
        assert_eq!(std::fs::read(dir.join(INDEX)).unwrap(), before);
        drop(s);
        let (s, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::Read);
        assert_eq!(s.entries().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The files named `conversations.json.broken-*` in `dir`, read.
    fn set_aside(dir: &Path) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{INDEX}.broken-"))
            {
                out.push(std::fs::read(e.path()).unwrap());
            }
        }
        out
    }

    #[test]
    fn a_broken_index_is_read_back_from_the_bak_and_kept() {
        let dir = scratch("bak");
        let (mut s, _) = Store::open(&dir);
        s.put(entry(&id(1), "C:\\a", "One", 1)).unwrap();
        s.put(entry(&id(2), "C:\\b", "Two", 2)).unwrap();
        drop(s);
        let broken = b"{\"version\":1,\"conv".to_vec();
        std::fs::write(dir.join(INDEX), &broken).unwrap();
        let (mut s, opened) = Store::open(&dir);
        let Opened::FromBackup(aside) = opened else {
            panic!("{opened:?}")
        };
        assert_eq!(s.entries().len(), 1, "the .bak is one write behind");
        // The next write keeps the good .bak, and the broken bytes stay where they were moved.
        s.put(entry(&id(3), "C:\\c", "Three", 3)).unwrap();
        assert_eq!(std::fs::read(&aside).unwrap(), broken);
        assert_eq!(set_aside(&dir), vec![broken.clone()]);
        let bak: Value =
            serde_json::from_slice(&std::fs::read(dir.join(format!("{INDEX}.bak"))).unwrap())
                .unwrap();
        assert_eq!(bak["conversations"].as_array().unwrap().len(), 1);
        drop(s);
        // Both broken: the index is moved aside, never deleted, and the store starts empty.
        std::fs::write(dir.join(INDEX), b"nope").unwrap();
        std::fs::write(dir.join(format!("{INDEX}.bak")), b"nope").unwrap();
        let (s, opened) = Store::open(&dir);
        let Opened::SetAside(aside) = opened else {
            panic!("{opened:?}")
        };
        assert_eq!(std::fs::read(aside).unwrap(), b"nope");
        assert!(s.entries().is_empty() && s.writable());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_bad_entry_drops_only_itself_and_its_text_is_kept() {
        let dir = scratch("partial");
        let good = entry(&id(1), "C:\\a", "One", 1);
        let index = json!({"version": 1, "conversations": [
            good, {"id": id(2), "title": "hand edited", "title_from": "someone"}],
            "pending_forget": [{"session": "x"}]});
        let raw = serde_json::to_vec(&index).unwrap();
        std::fs::write(dir.join(INDEX), &raw).unwrap();
        let (mut s, opened) = Store::open(&dir);
        let Opened::Repaired { aside, dropped } = opened else {
            panic!("{opened:?}")
        };
        assert_eq!(dropped, 1);
        assert_eq!(s.entries(), [good]);
        s.put(entry(&id(3), "C:\\c", "Three", 3)).unwrap();
        assert_eq!(
            std::fs::read(aside).unwrap(),
            raw,
            "the hand-edited entry's text is kept"
        );
        let now: Value = serde_json::from_slice(&std::fs::read(dir.join(INDEX)).unwrap()).unwrap();
        assert_eq!(now["pending_forget"], json!([{"session": "x"}]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_after_a_torn_one_starts_on_its_own() {
        let dir = scratch("torn-line");
        let (store, _) = Store::open(&dir);
        let c = id(7);
        store
            .append(&c, &json!({"dir": "out", "kind": "prompt", "text": "One"}))
            .unwrap();
        store
            .append(&c, &json!({"dir": "in", "kind": "update", "update": {}}))
            .unwrap();
        // A crash tore the last line.
        let path = store.transcript(&c);
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.truncate(text.len() - 9);
        std::fs::write(&path, &text).unwrap();
        store
            .append(&c, &json!({"dir": "out", "kind": "prompt", "text": "Two"}))
            .unwrap();
        let lines = store.read_transcript(&c).unwrap();
        let texts: Vec<&str> = lines.iter().filter_map(|l| l["text"].as_str()).collect();
        assert_eq!(texts, ["One", "Two"]);
        assert_eq!(lines.len(), 2, "the torn line alone is lost");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_workbench_reads_and_never_writes() {
        let dir = scratch("lock");
        let (mut first, _) = Store::open(&dir);
        first.put(entry(&id(1), "C:\\a", "One", 1)).unwrap();
        let (mut second, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::InUse);
        assert_eq!(second.entries().len(), 1);
        assert!(second.put(entry(&id(2), "C:\\b", "Two", 2)).is_err());
        drop(second);
        first.put(entry(&id(3), "C:\\c", "Three", 3)).unwrap();
        drop(first);
        assert_eq!(Store::open(&dir).0.entries().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_data_folder_follows_the_lab_and_the_hub_home() {
        let with = |pairs: &'static [(&'static str, &'static str)]| {
            data_dir_from(move |k| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| std::ffi::OsString::from(v))
            })
        };
        let all: &[(&str, &str)] = &[
            ("FOXGLOVE_CONFIG_DIR", "C:\\lab\\fox"),
            ("HIDEOUT_HOME", "C:\\lab\\hub"),
            ("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local"),
        ];
        assert_eq!(with(all), Some(PathBuf::from("C:\\lab\\fox\\workbench")));
        assert_eq!(
            with(&all[1..]),
            Some(PathBuf::from("C:\\lab\\hub\\workbench"))
        );
        assert_eq!(
            with(&all[2..]),
            Some(PathBuf::from(
                "C:\\Users\\u\\AppData\\Local\\Hideout\\workbench"
            ))
        );
        assert_eq!(
            with(&[("HIDEOUT_HOME", ""), ("LOCALAPPDATA", "C:\\L")]),
            Some(PathBuf::from("C:\\L\\Hideout\\workbench"))
        );
        assert_eq!(with(&[]), None);
        // (A3 S6) A lab hub's scratch profile: its Workbench follows HIDEOUT_CONFIG_DIR, before
        // HIDEOUT_HOME, and never goes into the user's LOCALAPPDATA.
        let lab: &[(&str, &str)] = &[
            ("HIDEOUT_CONFIG_DIR", "C:\\scratch\\hub"),
            ("HIDEOUT_HOME", "C:\\lab\\hub"),
            ("LOCALAPPDATA", "C:\\L"),
        ];
        assert_eq!(
            with(lab),
            Some(PathBuf::from("C:\\scratch\\hub\\workbench"))
        );
        assert_eq!(
            with(&[
                ("FOXGLOVE_CONFIG_DIR", "C:\\lab\\fox"),
                ("HIDEOUT_CONFIG_DIR", "C:\\scratch\\hub"),
            ]),
            Some(PathBuf::from("C:\\lab\\fox\\workbench"))
        );
        // A contained start (no HIDEOUT_CONFIG_DIR) from a hub on another folder: its pipe has
        // the folder's suffix, so there is no folder rather than the user's.
        const LAB_PIPE: &str = r"\\.\pipe\hideout-u.0123456789abcdef";
        assert_eq!(
            with(&[("HIDEOUT_PIPE", LAB_PIPE), ("LOCALAPPDATA", "C:\\L")]),
            None
        );
        assert_eq!(
            with(&[
                ("HIDEOUT_PIPE", LAB_PIPE),
                ("HIDEOUT_CONFIG_DIR", "C:\\scratch\\hub"),
            ]),
            Some(PathBuf::from("C:\\scratch\\hub\\workbench"))
        );
        // The user's own hub's pipe has no suffix.
        assert_eq!(
            with(&[
                ("HIDEOUT_PIPE", r"\\.\pipe\hideout-u"),
                ("LOCALAPPDATA", "C:\\L")
            ]),
            Some(PathBuf::from("C:\\L\\Hideout\\workbench"))
        );
        assert!(names_another_hub(LAB_PIPE));
        assert!(!names_another_hub(r"\\.\pipe\hideout-u_0123456789abcdef"));
        assert!(!names_another_hub(r"\\.\pipe\hideout-u.0123456789ABCDEF"));
        assert!(!names_another_hub(".0123456789abcdef"));
    }

    #[test]
    fn the_data_folder_order_is_lab_then_handed_then_the_old_derivation() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| std::ffi::OsString::from(v))
            }
        };
        let root = Path::new(r"C:\hubpp-data\hideout.workbench");
        let hub: &[(&str, &str)] = &[("HIDEOUT_HOME", r"C:\hub")];
        let lab: &[(&str, &str)] = &[
            ("FOXGLOVE_CONFIG_DIR", r"C:\lab"),
            ("HIDEOUT_HOME", r"C:\hub"),
        ];
        assert_eq!(
            data_dir_for(Some(root), env(lab)),
            Some((PathBuf::from(r"C:\lab\workbench"), Source::Lab))
        );
        assert_eq!(
            data_dir_for(Some(root), env(hub)),
            Some((root.to_path_buf(), Source::Handed))
        );
        assert_eq!(
            data_dir_for(None, env(hub)),
            Some((PathBuf::from(r"C:\hub\workbench"), Source::OlderHub))
        );
        assert_eq!(data_dir_for(None, env(&[])), None);
        // A handed root needs no other variable at all.
        assert_eq!(
            data_dir_for(Some(root), env(&[])),
            Some((root.to_path_buf(), Source::Handed))
        );
        // An empty lab variable is unset.
        assert_eq!(
            data_dir_for(Some(root), env(&[("FOXGLOVE_CONFIG_DIR", "")])).map(|d| d.1),
            Some(Source::Handed)
        );
    }

    #[test]
    fn readers_without_a_hub_follow_the_marker() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| std::ffi::OsString::from(v))
            }
        };
        let hub: &[(&str, &str)] = &[("HIDEOUT_HOME", r"C:\hub")];
        let root = PathBuf::from(r"C:\hub\app-data\hideout.workbench");
        let (no, yes) = (|_: &Path| false, |p: &Path| p.ends_with("migrated.json"));
        assert_eq!(
            live_data_dir_from(env(hub), no),
            Some((PathBuf::from(r"C:\hub\workbench"), Source::OlderHub))
        );
        assert_eq!(
            live_data_dir_from(env(hub), yes),
            Some((root.clone(), Source::Handed))
        );
        let lab: &[(&str, &str)] = &[
            ("FOXGLOVE_CONFIG_DIR", r"C:\lab"),
            ("HIDEOUT_HOME", r"C:\hub"),
        ];
        assert_eq!(
            live_data_dir_from(env(lab), yes),
            Some((PathBuf::from(r"C:\lab\workbench"), Source::Lab))
        );
        // A handed root counts only with the marker; without it the old folder (the app may
        // have stayed on it).
        let handed: &[(&str, &str)] = &[
            ("HIDEOUT_DATA_ROOT", r"C:\x\root"),
            ("HIDEOUT_HOME", r"C:\hub"),
        ];
        assert_eq!(
            live_data_dir_from(env(handed), yes),
            Some((PathBuf::from(r"C:\x\root"), Source::Handed))
        );
        assert_eq!(
            live_data_dir_from(env(handed), no),
            Some((PathBuf::from(r"C:\hub\workbench"), Source::OlderHub))
        );
        // (#2006) A root with an unfinished copy and no marker: no folder at all, so nothing
        // (the recall command) writes into the old folder beside it.
        let partial = |p: &Path| p.ends_with(crate::migrate::PARTIAL);
        let handed_torn: &[(&str, &str)] = &[
            ("HIDEOUT_DATA_ROOT", r"C:\x\root"),
            ("HIDEOUT_HOME", r"C:\hub"),
        ];
        let lab_torn: &[(&str, &str)] = &[("HIDEOUT_CONFIG_DIR", r"C:\scratch\hub")];
        for vars in [handed_torn, hub, lab_torn] {
            assert_eq!(live_data_dir_from(env(vars), partial), None, "{vars:?}");
        }
        // Finished (the marker is there too) is the root, as before.
        let both = |p: &Path| p.ends_with(crate::migrate::PARTIAL) || p.ends_with("migrated.json");
        assert_eq!(
            live_data_dir_from(env(hub), both).map(|d| d.1),
            Some(Source::Handed)
        );
        // A bad handed value is ignored, as the SDK ignores it.
        let bad: &[(&str, &str)] = &[("HIDEOUT_DATA_ROOT", r"..\x"), ("HIDEOUT_HOME", r"C:\hub")];
        assert_eq!(live_data_dir_from(env(bad), yes).map(|d| d.0), Some(root));
        // A lab hub's modules keep their roots in lab-app-data.
        let labhub: &[(&str, &str)] = &[("HIDEOUT_CONFIG_DIR", r"C:\scratch\hub")];
        assert_eq!(
            live_data_dir_from(env(labhub), yes),
            Some((
                PathBuf::from(r"C:\scratch\hub\lab-app-data\hideout.workbench"),
                Source::Handed
            ))
        );
    }

    #[test]
    fn a_newer_index_is_never_written_over() {
        let dir = scratch("newer");
        std::fs::write(dir.join(INDEX), b"{\"version\":2,\"things\":[]}").unwrap();
        let (mut s, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::Newer(2));
        assert!(s.put(entry(&id(1), "C:\\a", "One", 1)).is_err());
        assert_eq!(
            std::fs::read(dir.join(INDEX)).unwrap(),
            b"{\"version\":2,\"things\":[]}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ids_are_valid_rows_and_bad_ones_are_dropped() {
        for _ in 0..200 {
            let id = new_id(|_| false);
            assert!(id_ok(&id), "{id}");
            assert!(foxglove_plugin_row_id_ok(&id), "{id}");
        }
        let a = new_id(|_| false);
        let b = new_id(|x| x == a);
        assert_ne!(a, b);
        for bad in [
            "",
            "ABCDEF0123456789abcdef0123456789",
            "..\\..\\x",
            &"a".repeat(33),
        ] {
            assert!(!id_ok(bad), "{bad}");
        }
        let dir = scratch("ids");
        let good = entry(&id(1), "C:\\a", "One", 1);
        let mut evil = entry(&id(2), "C:\\a", "Evil", 2);
        evil.id = "..\\..\\evil".into();
        let index = json!({"version": 1, "conversations": [good, evil, good]});
        std::fs::write(dir.join(INDEX), serde_json::to_vec(&index).unwrap()).unwrap();
        let (s, _) = Store::open(&dir);
        assert_eq!(s.entries().len(), 1);
        assert!(s.append("..\\x", &json!({})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The contract's rule for a row id: 1 to 64 of a-z, 0-9 and -.
    fn foxglove_plugin_row_id_ok(id: &str) -> bool {
        (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }

    #[test]
    fn a_transcript_appends_and_skips_a_torn_line() {
        let dir = scratch("transcript");
        let (s, _) = Store::open(&dir);
        let i = id(7);
        assert_eq!(
            s.read_transcript(&i).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        s.append(&i, &json!({"dir": "out", "kind": "prompt", "text": "hi"}))
            .unwrap();
        s.append(
            &i,
            &json!({"dir": "out", "kind": "prompt", "text": "again"}),
        )
        .unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(s.transcript(&i))
            .unwrap();
        f.write_all(b"{\"dir\":\"in\",\"ki").unwrap();
        let lines = s.read_transcript(&i).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["text"], "again");
        assert!(lines[0]["at"].as_u64().unwrap() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
