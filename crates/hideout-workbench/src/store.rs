//! The Workbench's conversation store (A3 plan §2.1): `conversations.json`, the index, written
//! atomically with one `.bak` kept, and one append-only transcript per conversation.
//!
//! - The folder is `%LOCALAPPDATA%\Hideout\workbench\`, or `<FOXGLOVE_CONFIG_DIR>\workbench\`
//!   when that is set (tests and the lab). It is never the user's own Claude folder.
//! - The index is `{"version":1,"conversations":[…],"pending_forget":[…]}`. A write goes to
//!   `.tmp`, is flushed to the disk, and replaces the index in one move (`MoveFileExW` with
//!   `REPLACE_EXISTING | WRITE_THROUGH`). The last good index is kept as `.bak` first, so a torn
//!   or broken index is read back from it. The app is the only writer.
//! - `transcripts\<id>.jsonl` holds one line per event, as received or sent; the page is drawn
//!   from it. A torn last line is skipped when read.
//! - No key, no child environment and no model server token is ever written here.
//!
//! Names (titles, folders) are untrusted plain text: they are kept as given and cleaned where
//! they are shown.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The index's format version. A newer one is never written over.
pub const VERSION: u32 = 1;
/// The index file.
pub const INDEX: &str = "conversations.json";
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Index {
    version: u32,
    #[serde(default)]
    conversations: Vec<Entry>,
    /// Engine copies whose delete must be tried again (S5). Kept as read.
    #[serde(default)]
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
    /// The index was missing or broken; the `.bak` was read instead.
    FromBackup,
    /// The index and the `.bak` were both broken: the index was moved aside to this file (never
    /// deleted) and the store starts empty.
    SetAside(PathBuf),
    /// The index is from a newer Workbench: it is never written over.
    Newer(u32),
    /// The index and the `.bak` were both broken and the index couldn't be moved aside: the
    /// store starts empty and is never written.
    Stuck,
}

/// The function that moves the written `.tmp` over the index; a test swaps it to tear a write.
pub type Replace = fn(&Path, &Path) -> io::Result<()>;

/// The store of one Workbench.
pub struct Store {
    dir: PathBuf,
    index: Index,
    /// The bytes of the last good index on disk, written to `.bak` before each replace.
    last_good: Option<Vec<u8>>,
    writable: bool,
    replace: Replace,
}

/// Milliseconds since 1970, UTC.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The Workbench's data folder: `<FOXGLOVE_CONFIG_DIR>\workbench` when that is set, else
/// `%LOCALAPPDATA%\Hideout\workbench`. `None` when neither is set.
pub fn data_dir() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = var("FOXGLOVE_CONFIG_DIR") {
        return Some(dir.join("workbench"));
    }
    var("LOCALAPPDATA").map(|d| d.join("Hideout").join("workbench"))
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

/// Replaces `to` with `from` in one move that reaches the disk before it returns.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let wide = |p: &Path| -> Vec<u16> {
            p.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        let (f, t) = (wide(from), wide(to));
        // SAFETY: both are NUL-terminated UTF-16 strings that live across the call.
        let ok = unsafe {
            MoveFileExW(
                f.as_ptr(),
                t.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
}

fn parse(bytes: &[u8]) -> Option<Index> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let version = v.get("version")?.as_u64()? as u32;
    if version > VERSION {
        // Only the version is known; the caller keeps it read-only.
        return Some(Index {
            version,
            ..Index::default()
        });
    }
    serde_json::from_value(v).ok()
}

/// Entries that can't be used are dropped when read: a bad or repeated id (it names files).
fn sane(mut index: Index) -> Index {
    let mut seen = std::collections::HashSet::new();
    index
        .conversations
        .retain(|e| id_ok(&e.id) && !e.folder.is_empty() && seen.insert(e.id.clone()));
    index
}

impl Store {
    /// Opens the store in `dir` (made when first written). See [`Opened`].
    pub fn open(dir: &Path) -> (Store, Opened) {
        Store::open_with(dir, replace_file)
    }

    /// [`Store::open`] with another replace step (tests tear writes with it).
    pub fn open_with(dir: &Path, replace: Replace) -> (Store, Opened) {
        let main = dir.join(INDEX);
        let bak = dir.join(format!("{INDEX}.bak"));
        let read = |p: &Path| std::fs::read(p).ok();
        let mut store = Store {
            dir: dir.to_path_buf(),
            index: Index::default(),
            last_good: None,
            writable: true,
            replace,
        };
        let main_bytes = read(&main);
        let opened = match main_bytes.as_deref().map(|b| (b, parse(b))) {
            Some((b, Some(index))) => {
                store.last_good = Some(b.to_vec());
                store.take(index)
            }
            found => match read(&bak).and_then(|b| parse(&b).map(|i| (b, i))) {
                Some((b, index)) => {
                    store.last_good = Some(b);
                    match store.take(index) {
                        Opened::Read => Opened::FromBackup,
                        other => other,
                    }
                }
                None if found.is_none() => Opened::Fresh,
                None => {
                    let aside = dir.join(format!("{INDEX}.broken-{}", now_ms()));
                    match std::fs::rename(&main, &aside) {
                        Ok(()) => Opened::SetAside(aside),
                        Err(e) => {
                            log::warn!("workbench: the broken index can't be moved aside: {e}");
                            store.writable = false;
                            Opened::Stuck
                        }
                    }
                }
            },
        };
        (store, opened)
    }

    fn take(&mut self, index: Index) -> Opened {
        if index.version > VERSION {
            self.writable = false;
            let v = index.version;
            self.index = index;
            return Opened::Newer(v);
        }
        self.index = sane(index);
        Opened::Read
    }

    /// The store's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether writes are allowed (not a newer Workbench's index).
    pub fn writable(&self) -> bool {
        self.writable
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

    /// Writes the index: `.bak` from the last good index, then `.tmp`, flushed, moved over it.
    pub fn save(&mut self) -> io::Result<()> {
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the index is from a newer Workbench",
            ));
        }
        std::fs::create_dir_all(&self.dir)?;
        let mut bytes = serde_json::to_vec_pretty(&self.index).map_err(io::Error::other)?;
        bytes.push(b'\n');
        let main = self.dir.join(INDEX);
        if let Some(good) = &self.last_good {
            let tmp = self.dir.join(format!("{INDEX}.bak.tmp"));
            write_flushed(&tmp, good)?;
            (self.replace)(&tmp, &self.dir.join(format!("{INDEX}.bak")))?;
        }
        let tmp = self.dir.join(format!("{INDEX}.tmp"));
        write_flushed(&tmp, &bytes)?;
        (self.replace)(&tmp, &main)?;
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
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        f.write_all(&bytes)?;
        f.flush()
    }

    /// The events of `id`'s transcript, oldest first; a line that doesn't read (a torn last
    /// one) is skipped. `NotFound` when there is no transcript.
    pub fn read_transcript(&self, id: &str) -> io::Result<Vec<Value>> {
        if !id_ok(id) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no such conversation",
            ));
        }
        let text = std::fs::read_to_string(self.transcript(id))?;
        Ok(text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(Value::is_object)
            .collect())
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

fn write_flushed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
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
        }
    }

    fn id(n: u8) -> String {
        format!("{:032x}", n)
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
    fn a_torn_write_leaves_the_old_index() {
        let dir = scratch("torn");
        let (mut s, _) = Store::open(&dir);
        s.put(entry(&id(1), "C:\\a", "One", 1)).unwrap();
        let before = std::fs::read(dir.join(INDEX)).unwrap();
        let (mut s, _) = Store::open_with(&dir, torn);
        assert!(s.put(entry(&id(2), "C:\\b", "Two", 2)).is_err());
        assert_eq!(s.entries().len(), 1, "nothing changes in memory either");
        assert_eq!(std::fs::read(dir.join(INDEX)).unwrap(), before);
        let (s, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::Read);
        assert_eq!(s.entries().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_index_is_read_back_from_the_bak() {
        let dir = scratch("bak");
        let (mut s, _) = Store::open(&dir);
        s.put(entry(&id(1), "C:\\a", "One", 1)).unwrap();
        s.put(entry(&id(2), "C:\\b", "Two", 2)).unwrap();
        std::fs::write(dir.join(INDEX), b"{\"version\":1,\"conv").unwrap();
        let (mut s, opened) = Store::open(&dir);
        assert_eq!(opened, Opened::FromBackup);
        assert_eq!(s.entries().len(), 1, "the .bak is one write behind");
        // The next write keeps the good .bak, not the broken index.
        s.put(entry(&id(3), "C:\\c", "Three", 3)).unwrap();
        let bak: Value =
            serde_json::from_slice(&std::fs::read(dir.join(format!("{INDEX}.bak"))).unwrap())
                .unwrap();
        assert_eq!(bak["conversations"].as_array().unwrap().len(), 1);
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
