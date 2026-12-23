//! The authoritative event store's skeleton (design section 11: SQLite is the truth, derived
//! stores are rebuildable). Everything lives in one file, `conversations.sqlite3`, inside a
//! directory the caller gives; nothing here knows about AppData.

use rusqlite::{Connection, OptionalExtension};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The database file's name inside the caller's directory.
pub const DB_FILE: &str = "conversations.sqlite3";
/// The schema version this build writes and understands.
pub const SCHEMA_VERSION: i64 = 6;
/// The oldest schema whose builds may read a file this build wrote (#2151 item 5). A file whose
/// floor is above [`SCHEMA_VERSION`] is refused as newer even when its version is not. Builds
/// before v6 do not know the column and ignore it.
pub const READ_FLOOR: i64 = 6;
/// The read floor each schema version writes (`None` before the column existed). Every migration
/// must add a row here, so each decides its floor; the table test fails until it does.
#[cfg(test)]
const READ_FLOORS: [(i64, Option<i64>); 6] = [
    (1, None),
    (2, None),
    (3, None),
    (4, None),
    (5, None),
    (6, Some(READ_FLOOR)),
];

/// Migration 1 -> 2 (L1): conversation tables. Additive only; events and sent records are
/// append-only (triggers refuse UPDATE and DELETE; `wipe` removes the files instead).
const MIGRATION_V2: &str = "
CREATE TABLE conversations (
    id TEXT PRIMARY KEY,
    scope TEXT NOT NULL
);
CREATE TABLE events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL REFERENCES conversations(id),
    kind TEXT NOT NULL,
    node_id INTEGER NOT NULL,
    parent_id INTEGER,
    role TEXT NOT NULL,
    body TEXT NOT NULL,
    UNIQUE (conversation_id, node_id)
);
CREATE TABLE sent_turns (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL,
    turn_node INTEGER NOT NULL,
    record_version INTEGER NOT NULL,
    UNIQUE (seq, conversation_id),
    UNIQUE (conversation_id, turn_node),
    FOREIGN KEY (conversation_id, turn_node) REFERENCES events(conversation_id, node_id)
);
CREATE TABLE sent_refs (
    sent_seq INTEGER NOT NULL,
    conversation_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    node_id INTEGER NOT NULL,
    PRIMARY KEY (sent_seq, position),
    FOREIGN KEY (sent_seq, conversation_id) REFERENCES sent_turns(seq, conversation_id),
    FOREIGN KEY (conversation_id, node_id) REFERENCES events(conversation_id, node_id)
);
CREATE TABLE sent_delivery (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    sent_seq INTEGER NOT NULL REFERENCES sent_turns(seq),
    delivery TEXT NOT NULL,
    UNIQUE (sent_seq, delivery)
);
CREATE TRIGGER sent_delivery_no_update BEFORE UPDATE ON sent_delivery
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER sent_delivery_no_delete BEFORE DELETE ON sent_delivery
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER events_no_update BEFORE UPDATE ON events
    BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER events_no_delete BEFORE DELETE ON events
    BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER sent_turns_no_update BEFORE UPDATE ON sent_turns
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER sent_turns_no_delete BEFORE DELETE ON sent_turns
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER sent_refs_no_update BEFORE UPDATE ON sent_refs
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER sent_refs_no_delete BEFORE DELETE ON sent_refs
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
";
/// Migration 2 -> 3 (L3b of #2123): deliberate deletion. Events and sent records stay append-only
/// (UPDATE refused always, INSERT OR REPLACE refused), but a row may be DELETEd while a purge
/// grant for its conversation exists, and a grant can only be made for a tombstoned conversation.
/// A tombstone is an id only; it stays for good so a deleted id can never start or append again.
/// `conv_meta` (title, folder, model pin, times) holds the only mutable rows.
const MIGRATION_V3: &str = "
DROP TRIGGER sent_delivery_no_delete;
DROP TRIGGER events_no_delete;
DROP TRIGGER sent_turns_no_delete;
DROP TRIGGER sent_refs_no_delete;
CREATE TABLE tombstones (
    conversation_id TEXT PRIMARY KEY,
    at INTEGER NOT NULL
);
CREATE TABLE purge_grants (
    conversation_id TEXT PRIMARY KEY
);
CREATE TABLE conv_meta (
    conversation_id TEXT PRIMARY KEY REFERENCES conversations(id),
    title TEXT NOT NULL,
    folder TEXT,
    model TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TRIGGER tombstones_no_update BEFORE UPDATE ON tombstones
    BEGIN SELECT RAISE(ABORT, 'tombstones are permanent'); END;
CREATE TRIGGER tombstones_no_delete BEFORE DELETE ON tombstones
    BEGIN SELECT RAISE(ABORT, 'tombstones are permanent'); END;
CREATE TRIGGER purge_grants_no_update BEFORE UPDATE ON purge_grants
    BEGIN SELECT RAISE(ABORT, 'purge grants are not edited'); END;
CREATE TRIGGER purge_grants_need_tombstone BEFORE INSERT ON purge_grants
    WHEN NOT EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'a purge needs a tombstone first'); END;
CREATE TRIGGER events_no_delete BEFORE DELETE ON events
    WHEN NOT EXISTS (SELECT 1 FROM purge_grants WHERE conversation_id = OLD.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER sent_turns_no_delete BEFORE DELETE ON sent_turns
    WHEN NOT EXISTS (SELECT 1 FROM purge_grants WHERE conversation_id = OLD.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER sent_refs_no_delete BEFORE DELETE ON sent_refs
    WHEN NOT EXISTS (SELECT 1 FROM purge_grants WHERE conversation_id = OLD.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER sent_delivery_no_delete BEFORE DELETE ON sent_delivery
    WHEN NOT EXISTS (
        SELECT 1 FROM purge_grants g JOIN sent_turns t ON t.conversation_id = g.conversation_id
        WHERE t.seq = OLD.sent_seq)
    BEGIN SELECT RAISE(ABORT, 'sent records are append-only'); END;
CREATE TRIGGER conversations_no_delete BEFORE DELETE ON conversations
    WHEN NOT EXISTS (SELECT 1 FROM purge_grants WHERE conversation_id = OLD.id)
    BEGIN SELECT RAISE(ABORT, 'conversations are only removed by a purge'); END;
CREATE TRIGGER conversations_not_tombstoned BEFORE INSERT ON conversations
    WHEN EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.id)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
CREATE TRIGGER events_not_tombstoned BEFORE INSERT ON events
    WHEN EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
CREATE TRIGGER sent_turns_not_tombstoned BEFORE INSERT ON sent_turns
    WHEN EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
CREATE TRIGGER sent_refs_not_tombstoned BEFORE INSERT ON sent_refs
    WHEN EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
CREATE TRIGGER sent_delivery_not_tombstoned BEFORE INSERT ON sent_delivery
    WHEN EXISTS (
        SELECT 1 FROM tombstones tb JOIN sent_turns t ON t.conversation_id = tb.conversation_id
        WHERE t.seq = NEW.sent_seq)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
CREATE TRIGGER conv_meta_not_tombstoned BEFORE INSERT ON conv_meta
    WHEN EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
";
/// Migration 3 -> 4 (L4 of #2123): the unknown-outcome guard (#2117) as inert data. One
/// append-only table of facts, one row each; what is open, cleared or stopped is read by folding
/// the rows in `seq` order (`guard.rs`), never by updating one. Nothing here is ever run: a row
/// names a step, it does not carry a command to execute. Rows follow the conversation's scope
/// (a Private chat writes none), refuse UPDATE always, DELETE only under a purge grant, and INSERT
/// once the conversation is tombstoned, exactly like `events`.
const MIGRATION_V4: &str = "
CREATE TABLE guard_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL REFERENCES conversations(id),
    kind TEXT NOT NULL CHECK (kind IN ('open', 'clear', 'unasked', 'stopped_guard', 'mode_back')),
    key TEXT,
    turn INTEGER,
    class TEXT,
    target TEXT,
    detail TEXT,
    why TEXT,
    back TEXT,
    name TEXT,
    FOREIGN KEY (conversation_id, turn) REFERENCES events(conversation_id, node_id)
);
CREATE TRIGGER guard_events_no_update BEFORE UPDATE ON guard_events
    BEGIN SELECT RAISE(ABORT, 'guard records are append-only'); END;
CREATE TRIGGER guard_events_no_delete BEFORE DELETE ON guard_events
    WHEN NOT EXISTS (SELECT 1 FROM purge_grants WHERE conversation_id = OLD.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'guard records are append-only'); END;
CREATE TRIGGER guard_events_not_tombstoned BEFORE INSERT ON guard_events
    WHEN EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
";
/// Migration 4 -> 5 (L3e of #2123): the link from a copied legacy conversation to its copy. One
/// row per legacy id (PRIMARY KEY), so a copy can never be made twice; the row is written in the
/// same transaction as the copy's rows, so there is no half copy that looks complete. It holds two
/// ids and a count, no text. Rows are never updated; one is removed only with its conversation
/// (the tombstone), so deleting the copy lets the original be copied again.
const MIGRATION_V5: &str = "
CREATE TABLE imports (
    legacy_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL UNIQUE REFERENCES conversations(id),
    at INTEGER NOT NULL,
    gaps INTEGER NOT NULL DEFAULT 0
);
CREATE TRIGGER imports_no_update BEFORE UPDATE ON imports
    BEGIN SELECT RAISE(ABORT, 'import links are not edited'); END;
CREATE TRIGGER imports_no_delete BEFORE DELETE ON imports
    WHEN NOT EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = OLD.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'an import link goes with its conversation'); END;
CREATE TRIGGER imports_not_tombstoned BEFORE INSERT ON imports
    WHEN EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = NEW.conversation_id)
    BEGIN SELECT RAISE(ABORT, 'conversation was deleted'); END;
";
/// Migration 5 -> 6 (#2151 item 5): the read floor. Additive only: one nullable column, filled in
/// the same transaction (by `open`) with [`READ_FLOOR`].
const MIGRATION_V6: &str = "ALTER TABLE schema_version ADD COLUMN read_floor INTEGER;";
/// Sidecar suffixes SQLite may leave beside the database (WAL mode and rollback journal).
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Io(io::Error),
    /// The file was written by a newer build; it is not modified.
    NewerSchema {
        found: i64,
        supported: i64,
    },
    /// The file is a non-empty database without our `schema_version` table: not ours, not modified.
    ForeignDatabase,
    /// WAL could not be turned on (the journal mode SQLite answered with is inside).
    NotWal(String),
    /// A graph rule was broken (for example a parent that does not exist).
    Graph(crate::graph::GraphError),
    /// Stored data this build cannot read as written (unknown role, missing node).
    Corrupt(String),
    /// The conversation's scope cannot be changed (unsaved turns exist, or it is unknown).
    ScopeBlocked(String),
    /// The conversation id was deleted (tombstoned); it cannot start, append or get metadata.
    Tombstoned(String),
    /// A purge was asked for an id with no tombstone: deletion is two steps, remove then purge.
    NotTombstoned(String),
    /// A guard record was refused (no key, or a clear or stop for a guard that was never opened).
    Guard(crate::guard::Refused),
    /// The WAL could not be truncated (a reader holds it); freed content may still sit in it.
    CheckpointBlocked,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "store: {e}"),
            StoreError::Io(e) => write!(f, "store file: {e}"),
            StoreError::ForeignDatabase => {
                write!(f, "store file is a database this layer did not create")
            }
            StoreError::NotWal(m) => write!(f, "store could not use WAL (journal mode {m})"),
            StoreError::Graph(e) => write!(f, "{e}"),
            StoreError::Corrupt(m) => write!(f, "store data: {m}"),
            StoreError::ScopeBlocked(m) => write!(f, "scope change refused: {m}"),
            StoreError::Tombstoned(id) => write!(f, "conversation {id} was deleted"),
            StoreError::NotTombstoned(id) => write!(f, "conversation {id} is not removed yet"),
            StoreError::Guard(r) => write!(f, "{r}"),
            StoreError::CheckpointBlocked => write!(f, "WAL checkpoint was blocked"),
            StoreError::NewerSchema { found, supported } => {
                write!(
                    f,
                    "store schema {found} is newer than this build ({supported})"
                )
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}
impl From<crate::graph::GraphError> for StoreError {
    fn from(e: crate::graph::GraphError) -> Self {
        StoreError::Graph(e)
    }
}
impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

/// Title, folder, model pin and times of one stored conversation (times are unix seconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvMeta {
    pub id: String,
    pub title: String,
    pub folder: Option<String>,
    pub model: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub use crate::reader::{Access, PageRefused, ReadError, ReadList, ReadRow, Reader};

pub struct Store {
    conn: Connection,
    dir: PathBuf,
}

/// How long a connection waits for another one's lock before failing. Small and fixed: L1 adds
/// more connections (writer plus readers), and a brief wait beats an instant `SQLITE_BUSY`.
pub(crate) const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(2000);

/// Turn WAL on and fail when SQLite answers with anything else (in-memory databases, some
/// filesystems), in release builds too.
fn ensure_wal(conn: &Connection) -> Result<(), StoreError> {
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        Ok(())
    } else {
        Err(StoreError::NotWal(mode))
    }
}

/// Read-only look at the file: `Ok(None)` for a brand-new empty database, `Ok(Some(version))` for
/// ours, `ForeignDatabase` for a non-empty one without our table. Writes nothing.
fn read_version(conn: &Connection) -> Result<Option<i64>, StoreError> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_version')",
        [],
        |r| r.get(0),
    )?;
    if has_table {
        let v: Option<i64> = conn
            .query_row("SELECT version FROM schema_version WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        return Ok(v);
    }
    let any: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master)", [], |r| {
        r.get(0)
    })?;
    if any {
        Err(StoreError::ForeignDatabase)
    } else {
        Ok(None)
    }
}

/// The read floor the file records, `None` when the column (v6) or the row is not there.
fn read_floor(conn: &Connection) -> Result<Option<i64>, StoreError> {
    let has_col: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('schema_version') WHERE name = 'read_floor')",
        [],
        |r| r.get(0),
    )?;
    if !has_col {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT read_floor FROM schema_version WHERE id = 1",
            [],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten())
}

/// The version and floor the file records (see [`read_version`], [`read_floor`]).
pub(crate) fn read_state(conn: &Connection) -> Result<(Option<i64>, Option<i64>), StoreError> {
    let v = read_version(conn)?;
    let f = if v.is_some() { read_floor(conn)? } else { None };
    Ok((v, f))
}

fn refuse_newer(state: (Option<i64>, Option<i64>)) -> Result<(), StoreError> {
    let (found, floor) = state;
    let newest = found.unwrap_or(0).max(floor.unwrap_or(0));
    if newest > SCHEMA_VERSION {
        return Err(StoreError::NewerSchema {
            found: newest,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(())
}

/// `file:` URI for a path with the characters SQLite reads as URI syntax escaped.
pub(crate) fn sqlite_uri(path: &Path, query: &str) -> String {
    // A relative path would otherwise become a root-relative URI.
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut p = abs.to_string_lossy().replace('\\', "/");
    if !p.starts_with('/') {
        p.insert(0, '/');
    }
    let mut out = String::from("file://");
    for ch in p.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3f"),
            ' ' => out.push_str("%20"),
            c => out.push(c),
        }
    }
    out.push('?');
    out.push_str(query);
    out
}

pub(crate) fn file_len(p: &Path) -> Option<u64> {
    fs::metadata(p).ok().map(|m| m.len())
}

pub(crate) fn sidecar(base: &Path, suffix: &str) -> PathBuf {
    let mut p = base.as_os_str().to_owned();
    p.push(suffix);
    PathBuf::from(p)
}

/// Look at the file's version and floor without ever opening it read-write (so no recovery, no
/// checkpoint, no deleted `-wal`, no migration can happen). `Ok((None, None))` for a missing or
/// empty file.
/// - No `-wal` data: read `immutable=1` (no lock, no sidecar created), checked afterwards that
///   nothing moved, tried a second time if something did. A hot `-journal` is not rolled back by
///   this (a read-only reader cannot), so the main file's version row is read as it lies: a file
///   that reads newer is refused and never reaches the read-write open; one that reads ours or
///   older is returned as such, and the read-write open that follows rolls the journal back like
///   it always did. A file that cannot be read this way is an error (nothing is assumed).
/// - `-wal` with data: `mode=ro`, so the log's commits are seen; SQLite may rebuild its `-shm`
///   index, but the main file and the log are not written (a read-only connection never
///   checkpoints or removes the log).
/// - Still moving with no log to read: `WouldBlock` ("can't be read right now"). `mode=ro` is not
///   tried then, because without a `-wal` it could create an empty `-wal` and `-shm`.
fn peek_state(file: &Path) -> Result<(Option<i64>, Option<i64>), StoreError> {
    if file_len(file).unwrap_or(0) == 0 {
        return Ok((None, None));
    }
    let wal = sidecar(file, "-wal");
    let journal = sidecar(file, "-journal");
    let has = |p: &Path| file_len(p).unwrap_or(0) > 0;
    let stamp = || {
        fs::metadata(file)
            .ok()
            .map(|m| (m.len(), m.modified().ok()))
    };
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
        | rusqlite::OpenFlags::SQLITE_OPEN_URI
        | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if !has(&wal) {
        for _ in 0..2 {
            let (before, journal_before) = (stamp(), has(&journal));
            let conn = Connection::open_with_flags(sqlite_uri(file, "immutable=1"), flags)?;
            let state = read_state(&conn);
            drop(conn);
            // A writer may have started meanwhile: only trust the read if nothing moved.
            if !has(&wal) && has(&journal) == journal_before && stamp() == before {
                return state;
            }
        }
        if !has(&wal) {
            return Err(StoreError::Io(io::Error::new(
                io::ErrorKind::WouldBlock,
                "store file is changing and cannot be read right now",
            )));
        }
    }
    let conn = Connection::open_with_flags(sqlite_uri(file, "mode=ro"), flags)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    read_state(&conn)
}

#[cfg(test)]
thread_local! {
    /// Test hook: read-write opens `Store::open` made on this thread.
    static RW_OPENS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

impl Store {
    /// Open (creating when absent) the store in `dir`, WAL on, schema version recorded.
    /// The file's version is read first, without writing; a newer or foreign file is refused
    /// before any pragma or table touches it. Then WAL and the per-connection pragmas are set and
    /// the table is created and filled in one immediate transaction (a concurrent open waits).
    pub fn open(dir: &Path) -> Result<Store, StoreError> {
        fs::create_dir_all(dir)?;
        let file = dir.join(DB_FILE);
        // Never open a file read-write before its version is known: a newer file (or one left
        // with an unfinished log) must not be recovered, checkpointed or migrated by us.
        refuse_newer(peek_state(&file)?)?;
        #[cfg(test)]
        RW_OPENS.with(|c| c.set(c.get() + 1));
        let conn = Connection::open(&file)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        refuse_newer(read_state(&conn)?)?;
        ensure_wal(&conn)?;
        // Per connection, so each is set on every open. synchronous stays at SQLite's default
        // (FULL), which is durable; WAL plus FULL fsyncs each commit. secure_delete zeroes
        // deleted content in the file, so a deleted turn does not linger in free pages.
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        // So INSERT OR REPLACE's implicit delete fires the append-only delete triggers.
        conn.pragma_update(None, "recursive_triggers", "ON")?;
        // Statement journals and temp tables stay in memory, so nothing spills to %TEMP%.
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        let tx =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
        // Re-read inside the lock: another process may have created or upgraded it meanwhile.
        let state = read_state(&tx)?;
        refuse_newer(state)?;
        let found = state.0;
        let mut version = found.unwrap_or(0);
        if version < 1 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS schema_version (
                     id INTEGER PRIMARY KEY CHECK (id = 1),
                     version INTEGER NOT NULL
                 );",
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO schema_version (id, version) VALUES (1, 1)",
                [],
            )?;
            version = 1;
        }
        if version < 2 {
            tx.execute_batch(MIGRATION_V2)?;
            tx.execute("UPDATE schema_version SET version = 2 WHERE id = 1", [])?;
        }
        if version < 3 {
            tx.execute_batch(MIGRATION_V3)?;
            tx.execute("UPDATE schema_version SET version = 3 WHERE id = 1", [])?;
        }
        if version < 4 {
            tx.execute_batch(MIGRATION_V4)?;
            tx.execute("UPDATE schema_version SET version = 4 WHERE id = 1", [])?;
        }
        if version < 5 {
            tx.execute_batch(MIGRATION_V5)?;
            tx.execute("UPDATE schema_version SET version = 5 WHERE id = 1", [])?;
        }
        if version < 6 {
            tx.execute_batch(MIGRATION_V6)?;
            tx.execute(
                "UPDATE schema_version SET version = 6, read_floor = ?1 WHERE id = 1",
                [READ_FLOOR],
            )?;
        }
        tx.commit()?;
        let store = Store {
            conn,
            dir: dir.to_path_buf(),
        };
        // Best effort: a purge that can't finish (a file in use, a full drive) never makes the
        // store unusable. It stays owed ([`Store::owed_purges`]) and runs again at the next open
        // and on `purge`.
        let _ = store.resume_purges_with(&|s, id| s.purge_rows(id));
        Ok(store)
    }

    /// The ids deleted (tombstoned) whose rows are still here: a purge that is owed.
    pub fn owed_purges(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT conversation_id FROM tombstones t WHERE
                EXISTS (SELECT 1 FROM conversations WHERE id = t.conversation_id)
             OR EXISTS (SELECT 1 FROM events WHERE conversation_id = t.conversation_id)
             OR EXISTS (SELECT 1 FROM sent_turns WHERE conversation_id = t.conversation_id)
             OR EXISTS (SELECT 1 FROM conv_meta WHERE conversation_id = t.conversation_id)
             ORDER BY conversation_id",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// An interrupted purge (tombstone, rows still there) runs again when the database opens. The
    /// WAL is then truncated once, best effort, and only when a purge ran or a tombstone exists
    /// while the WAL file still holds data (a purge that committed but died before its checkpoint
    /// leaves freed content there and no row to point at it). A blocked truncate never fails the
    /// open; the next `settle` or open tries again.
    fn resume_purges_with(
        &self,
        purge: &dyn Fn(&Store, &str) -> Result<bool, StoreError>,
    ) -> Result<(), StoreError> {
        let ids: Vec<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT conversation_id FROM tombstones t WHERE
                    EXISTS (SELECT 1 FROM conversations WHERE id = t.conversation_id)
                 OR EXISTS (SELECT 1 FROM events WHERE conversation_id = t.conversation_id)
                 OR EXISTS (SELECT 1 FROM sent_turns WHERE conversation_id = t.conversation_id)
                 OR EXISTS (SELECT 1 FROM conv_meta WHERE conversation_id = t.conversation_id)",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        // One id that can't be purged never keeps the others (or the WAL truncate) from running:
        // it stays owed, and the first failure is what is returned.
        let mut first: Option<StoreError> = None;
        for id in &ids {
            if let Err(e) = purge(self, id) {
                first.get_or_insert(e);
            }
        }
        let any: bool =
            self.conn
                .query_row("SELECT EXISTS (SELECT 1 FROM tombstones)", [], |r| r.get(0))?;
        let mut wal = self.dir.join(DB_FILE).into_os_string();
        wal.push("-wal");
        let wal_has_data = fs::metadata(PathBuf::from(wal)).is_ok_and(|m| m.len() > 0);
        if !ids.is_empty() || (any && wal_has_data) {
            let _ = self.checkpoint_truncate();
        }
        first.map_or(Ok(()), Err)
    }

    /// Best-effort log truncate after a purge, outside any write transaction of ours: a PASSIVE
    /// checkpoint first (it never waits for a reader or a writer, and does most of the copying),
    /// then TRUNCATE last, which is what zeroes the file. TRUNCATE holds the write lock while it
    /// waits for readers, so a Send on another connection waits for it at most `BUSY_TIMEOUT`;
    /// only after that does the Send fail (the layer's "drive couldn't be written" state). A
    /// blocked truncate is `CheckpointBlocked`: the rows are gone, the next settle or open tries
    /// again.
    fn checkpoint_truncate(&self) -> Result<(), StoreError> {
        let _: (i64, i64, i64) =
            self.conn
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
        let busy: i64 = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        if busy == 0 {
            Ok(())
        } else {
            Err(StoreError::CheckpointBlocked)
        }
    }

    pub(crate) fn immediate_tx(&self) -> Result<rusqlite::Transaction<'_>, StoreError> {
        Ok(rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?)
    }

    /// Remove step of a deletion, one transaction: write the tombstone (id only) and delete the
    /// conversation's title and folder at once. Idempotent. Content rows stay until `purge`.
    pub fn tombstone(&self, id: &str) -> Result<(), StoreError> {
        let tx = self.immediate_tx()?;
        tx.execute(
            "INSERT OR IGNORE INTO tombstones (conversation_id, at)
             VALUES (?1, CAST(strftime('%s', 'now') AS INTEGER))",
            [id],
        )?;
        tx.execute("DELETE FROM conv_meta WHERE conversation_id = ?1", [id])?;
        // The link to the original leaves with the title: the original can be copied again at
        // once, and no list shows it as copied.
        tx.execute("DELETE FROM imports WHERE conversation_id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn is_tombstoned(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = ?1)",
            [id],
            |r| r.get(0),
        )?)
    }

    /// Settle step of a deletion: under a purge grant (a row the delete triggers look for, made in
    /// the same transaction and removed before it commits) delete the conversation's event and sent
    /// rows, then truncate the WAL; `secure_delete` has zeroed the freed pages. Refused without a
    /// tombstone. Idempotent; the tombstone stays. `Err(CheckpointBlocked)` means the rows are
    /// already gone and only the WAL truncate was blocked (another connection holds a read
    /// transaction): call `purge` again to finish it. When no rows are left a retry skips the
    /// delete transaction and only tries the truncate.
    pub fn purge(&self, id: &str) -> Result<(), StoreError> {
        self.purge_rows(id)?;
        self.checkpoint_truncate()
    }

    /// The row-deleting half of `purge`; `Ok(true)` when it deleted something.
    fn purge_rows(&self, id: &str) -> Result<bool, StoreError> {
        if !self.is_tombstoned(id)? {
            return Err(StoreError::NotTombstoned(id.to_string()));
        }
        let left: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM conversations WHERE id = ?1)
                 OR EXISTS (SELECT 1 FROM events WHERE conversation_id = ?1)
                 OR EXISTS (SELECT 1 FROM sent_turns WHERE conversation_id = ?1)
                 OR EXISTS (SELECT 1 FROM conv_meta WHERE conversation_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if !left {
            return Ok(false);
        }
        let tx = self.immediate_tx()?;
        tx.execute(
            "INSERT OR IGNORE INTO purge_grants (conversation_id) VALUES (?1)",
            [id],
        )?;
        // Foreign-key order: children before parents.
        tx.execute("DELETE FROM guard_events WHERE conversation_id = ?1", [id])?;
        tx.execute("DELETE FROM imports WHERE conversation_id = ?1", [id])?;
        tx.execute(
            "DELETE FROM sent_delivery WHERE sent_seq IN
                 (SELECT seq FROM sent_turns WHERE conversation_id = ?1)",
            [id],
        )?;
        for table in ["sent_refs", "sent_turns", "events", "conv_meta"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE conversation_id = ?1"),
                [id],
            )?;
        }
        tx.execute("DELETE FROM conversations WHERE id = ?1", [id])?;
        tx.execute("DELETE FROM purge_grants WHERE conversation_id = ?1", [id])?;
        tx.commit()?;
        Ok(true)
    }

    /// Create or change a conversation's title, folder and model pin (the only mutable rows).
    pub fn set_meta(
        &self,
        id: &str,
        title: &str,
        folder: Option<&str>,
        model: Option<&str>,
    ) -> Result<(), StoreError> {
        if self.is_tombstoned(id)? {
            return Err(StoreError::Tombstoned(id.to_string()));
        }
        self.conn.execute(
            "INSERT INTO conv_meta (conversation_id, title, folder, model, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, CAST(strftime('%s', 'now') AS INTEGER),
                     CAST(strftime('%s', 'now') AS INTEGER))
             ON CONFLICT (conversation_id) DO UPDATE SET
                 title = excluded.title, folder = excluded.folder, model = excluded.model,
                 updated_at = excluded.updated_at",
            rusqlite::params![id, title, folder, model],
        )?;
        Ok(())
    }

    /// Metadata of every live (not removed) conversation, newest change first.
    pub fn list_meta(&self) -> Result<Vec<ConvMeta>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT conversation_id, title, folder, model, created_at, updated_at FROM conv_meta m
             WHERE NOT EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = m.conversation_id)
             ORDER BY updated_at DESC, conversation_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ConvMeta {
                id: r.get(0)?,
                title: r.get(1)?,
                folder: r.get(2)?,
                model: r.get(3)?,
                created_at: r.get(4)?,
                updated_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn schema_version(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT version FROM schema_version WHERE id = 1", [], |r| {
                r.get(0)
            })?)
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    /// Raw connection for the typed layer in this crate and for tests.
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Delete the database and every sidecar. The connection is closed first (which checkpoints
    /// and removes `-wal`/`-shm`), then each file is removed explicitly, so a crash leftover is
    /// swept too. Only the files this store owns are touched, never the directory.
    pub fn wipe(self) -> Result<(), StoreError> {
        let Store { conn, dir } = self;
        conn.close().map_err(|(_, e)| StoreError::Sqlite(e))?;
        wipe_files(&dir)?;
        Ok(())
    }
}

/// Remove the sidecars first and the database last, so a failure part-way never leaves sidecars
/// without their database to be mistaken for state. Keeps going past errors and returns the
/// first one; absent files are fine (idempotent). Must not be called while a connection to the
/// store is open (use `Store::wipe`, which closes it first): on Windows an open file cannot be
/// deleted, and a live WAL would be rewritten.
pub fn wipe_files(dir: &Path) -> io::Result<()> {
    let base = dir.join(DB_FILE);
    let mut all = Vec::new();
    for s in SIDECARS {
        let mut p = base.clone().into_os_string();
        p.push(s);
        all.push(PathBuf::from(p));
    }
    all.push(base);
    let mut first = None;
    for p in all {
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    first.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_over_an_existing_event_is_refused() {
        let dir = scratch("replace");
        let s = Store::open(&dir).unwrap();
        let c = s.connection();
        c.execute("INSERT INTO conversations VALUES ('c', 'standard')", [])
            .unwrap();
        c.execute(
            "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
             VALUES ('c', 'node', 0, NULL, 'user', 'orig')",
            [],
        )
        .unwrap();
        assert!(c
            .execute(
                "INSERT OR REPLACE INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('c', 'node', 0, NULL, 'user', 'changed')",
                [],
            )
            .is_err());
        let b: String = c
            .query_row("SELECT body FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(b, "orig");
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_version_1_file_is_migrated_additively() {
        let dir = scratch("migrate-v1");
        fs::create_dir_all(&dir).unwrap();
        {
            let c = Connection::open(dir.join(DB_FILE)).unwrap();
            c.execute_batch(
                "CREATE TABLE schema_version (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL);
                 INSERT INTO schema_version VALUES (1, 1);
                 CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('kept-v1-row');",
            )
            .unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        let v: String = s
            .connection()
            .query_row("SELECT v FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "kept-v1-row");
        let n: i64 = s
            .connection()
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn v2_to_v3_keeps_rows_update_still_refused() {
        let dir = scratch("v2-to-v3");
        fs::create_dir_all(&dir).unwrap();
        {
            let c = Connection::open(dir.join(DB_FILE)).unwrap();
            c.execute_batch(
                "CREATE TABLE schema_version (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL);
                 INSERT INTO schema_version VALUES (1, 2);",
            )
            .unwrap();
            c.execute_batch(MIGRATION_V2).unwrap();
            c.execute_batch(
                "INSERT INTO conversations VALUES ('c', 'standard');
                 INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                     VALUES ('c', 'node', 0, NULL, 'user', 'kept-v2-row');",
            )
            .unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        let c = s.connection();
        let body: String = c
            .query_row("SELECT body FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "kept-v2-row");
        for t in ["tombstones", "purge_grants", "conv_meta", "guard_events"] {
            c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        }
        assert!(c.execute("UPDATE events SET body = 'x'", []).is_err());
        assert!(c.execute("DELETE FROM events", []).is_err());
        assert!(c
            .execute(
                "INSERT OR REPLACE INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('c', 'node', 0, NULL, 'user', 'changed')",
                [],
            )
            .is_err());
        // Even with a tombstone, rows stay without a grant; tombstones cannot be edited or removed.
        s.tombstone("c").unwrap();
        assert!(c.execute("DELETE FROM events", []).is_err());
        assert!(c.execute("UPDATE tombstones SET at = 0", []).is_err());
        assert!(c.execute("DELETE FROM tombstones", []).is_err());
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn v3_to_v4_keeps_rows_and_adds_the_guard_table() {
        let dir = scratch("v3-to-v4");
        fs::create_dir_all(&dir).unwrap();
        {
            let c = Connection::open(dir.join(DB_FILE)).unwrap();
            c.execute_batch(
                "CREATE TABLE schema_version (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL);
                 INSERT INTO schema_version VALUES (1, 3);",
            )
            .unwrap();
            c.execute_batch(MIGRATION_V2).unwrap();
            c.execute_batch(MIGRATION_V3).unwrap();
            c.execute_batch(
                "INSERT INTO conversations VALUES ('c', 'standard');
                 INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                     VALUES ('c', 'node', 0, NULL, 'user', 'kept-v3-row');",
            )
            .unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        let c = s.connection();
        let body: String = c
            .query_row("SELECT body FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "kept-v3-row");
        c.execute(
            "INSERT INTO guard_events (conversation_id, kind, key, turn) VALUES ('c', 'open', 'k', 0)",
            [],
        )
        .unwrap();
        assert!(c.execute("UPDATE guard_events SET key = 'x'", []).is_err());
        assert!(c.execute("DELETE FROM guard_events", []).is_err());
        assert!(c
            .execute(
                "INSERT INTO guard_events (conversation_id, kind) VALUES ('c', 'run')",
                []
            )
            .is_err());
        s.tombstone("c").unwrap();
        assert!(c
            .execute(
                "INSERT INTO guard_events (conversation_id, kind, key) VALUES ('c', 'open', 'k2')",
                []
            )
            .is_err());
        s.purge("c").unwrap();
        let n: i64 = c
            .query_row("SELECT count(*) FROM guard_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn delete_without_tombstone_refused() {
        let dir = scratch("no-tombstone");
        let s = Store::open(&dir).unwrap();
        let c = s.connection();
        c.execute_batch(
            "INSERT INTO conversations VALUES ('c', 'standard');
             INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('c', 'node', 0, NULL, 'user', 'stay');",
        )
        .unwrap();
        assert!(matches!(s.purge("c"), Err(StoreError::NotTombstoned(_))));
        assert!(c
            .execute("INSERT INTO purge_grants VALUES ('c')", [])
            .is_err());
        for sql in ["DELETE FROM events", "DELETE FROM conversations"] {
            assert!(c.execute(sql, []).is_err(), "{sql}");
        }
        let n: i64 = c
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn newer_schema_opens_read_only() {
        // A file from a newer build is refused and not touched (no read-write open, no migration);
        // it stays readable by a plain read-only connection.
        let dir = scratch("newer-v4");
        let s = Store::open(&dir).unwrap();
        let v = SCHEMA_VERSION + 1;
        s.connection()
            .execute("UPDATE schema_version SET version = ?1", [v])
            .unwrap();
        s.checkpoint_for_test();
        drop(s);
        let file = dir.join(DB_FILE);
        let before = fs::read(&file).unwrap();
        match Store::open(&dir) {
            Err(StoreError::NewerSchema { found, supported }) => {
                assert_eq!((found, supported), (v, SCHEMA_VERSION));
            }
            other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
        }
        assert!(before == fs::read(&file).unwrap());
        let ro =
            Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let n: i64 = ro
            .query_row("SELECT count(*) FROM conversations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        drop(ro);
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A file a newer build left after a crash: version `version` (and `floor`, when given) in the
    /// main file, then more rows that live only in an unfinished `-wal`. The files are copied while
    /// the writer still holds the database open, so the copy has a hot log and nothing folded it
    /// into the main file.
    fn newer_file_with_hot_wal(name: &str, version: i64, floor: Option<i64>) -> PathBuf {
        let src = scratch(&format!("{name}-src"));
        let dir = scratch(name);
        let s = Store::open(&src).unwrap();
        s.connection()
            .execute("UPDATE schema_version SET version = ?1", [version])
            .unwrap();
        if let Some(f) = floor {
            s.connection()
                .execute("UPDATE schema_version SET read_floor = ?1", [f])
                .unwrap();
        }
        s.checkpoint_for_test();
        s.connection()
            .query_row("PRAGMA wal_autocheckpoint = 0", [], |_| Ok(()))
            .unwrap();
        s.connection()
            .execute_batch(
                "INSERT INTO conversations VALUES ('later', 'standard');
                 INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                     VALUES ('later', 'node', 0, NULL, 'user', 'zq-hot-wal-marker');",
            )
            .unwrap();
        fs::create_dir_all(&dir).unwrap();
        for suffix in ["", "-wal", "-shm"] {
            fs::copy(
                src.join(format!("{DB_FILE}{suffix}")),
                dir.join(format!("{DB_FILE}{suffix}")),
            )
            .unwrap();
        }
        drop(s);
        let _ = wipe_files(&src);
        let _ = fs::remove_dir_all(&src);
        dir
    }

    /// Every file in the directory with its bytes, by name.
    fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        names(dir)
            .into_iter()
            .map(|n| {
                let b = fs::read(dir.join(&n)).unwrap();
                (n, b)
            })
            .collect()
    }

    fn bytes_of<'a>(snap: &'a [(String, Vec<u8>)], suffix: &str) -> &'a [u8] {
        let want = format!("{DB_FILE}{suffix}");
        &snap.iter().find(|(n, _)| *n == want).unwrap().1
    }

    #[test]
    fn refused_open_with_hot_wal_changes_no_byte() {
        let dir = newer_file_with_hot_wal("newer-hot-wal", 99, None);
        let before = snapshot(&dir);
        // Positive control: the log has the unfinished rows, the main file does not.
        assert!(bytes_of(&before, "-wal").len() > 4096);
        assert!(contains(bytes_of(&before, "-wal"), b"zq-hot-wal-marker"));
        assert!(!contains(bytes_of(&before, ""), b"zq-hot-wal-marker"));
        let opens = rw_opens();
        let result = Store::open(&dir);
        assert_eq!(
            rw_opens(),
            opens,
            "a read-write open came before the refusal"
        );
        match result {
            Err(StoreError::NewerSchema {
                found: 99,
                supported,
            }) => {
                assert_eq!(supported, SCHEMA_VERSION)
            }
            other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
        }
        let after = snapshot(&dir);
        assert_eq!(
            before.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            after.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            "a file was created or deleted"
        );
        assert!(
            bytes_of(&before, "") == bytes_of(&after, ""),
            "main file changed"
        );
        assert!(
            bytes_of(&before, "-wal") == bytes_of(&after, "-wal"),
            "-wal changed"
        );
        // SQLite may rebuild its wal-index (-shm: page numbers and checksums, no text) to read
        // the log; it must hold no message text.
        assert!(!contains(bytes_of(&after, "-shm"), b"zq-hot-wal-marker"));
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refused_open_of_a_clean_file_creates_no_sidecar() {
        let dir = scratch("newer-clean");
        let s = Store::open(&dir).unwrap();
        s.connection()
            .execute("UPDATE schema_version SET version = 99", [])
            .unwrap();
        s.checkpoint_for_test();
        drop(s);
        // The last connection removed the sidecars; keep only the main file.
        assert_eq!(names(&dir), vec![DB_FILE.to_string()]);
        let before = snapshot(&dir);
        let opens = rw_opens();
        assert!(matches!(
            Store::open(&dir),
            Err(StoreError::NewerSchema { found: 99, .. })
        ));
        // Bites on the old order: a read-write open of a WAL file creates `-wal`/`-shm` while it
        // is open (and removes them on close), so the file set alone proves nothing. The refusal
        // must come before any read-write open.
        assert_eq!(
            rw_opens(),
            opens,
            "a read-write open came before the refusal"
        );
        assert!(before == snapshot(&dir));
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_path_with_space_hash_and_percent_opens_read_only() {
        let base = scratch("newer-odd-path");
        let dir = base.join("a b#c%d");
        let s = Store::open(&dir).unwrap();
        s.connection()
            .execute("UPDATE schema_version SET version = 99", [])
            .unwrap();
        s.checkpoint_for_test();
        drop(s);
        assert!(matches!(
            Store::open(&dir),
            Err(StoreError::NewerSchema { found: 99, .. })
        ));
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_uri_escapes_what_sqlite_reads_as_syntax() {
        let u = sqlite_uri(Path::new("C:\\x y\\a#b%c?d\\f.db"), "mode=ro");
        assert_eq!(u, "file:///C:/x%20y/a%23b%25c%3fd/f.db?mode=ro");
        #[cfg(not(windows))]
        assert_eq!(
            sqlite_uri(Path::new("/tmp/a b"), "immutable=1"),
            "file:///tmp/a%20b?immutable=1"
        );
    }

    #[test]
    fn a_missing_short_or_garbage_file_behaves_as_before() {
        // Missing: a new store is made. Garbage: the SQLite error, file untouched.
        let dir = scratch("garbage");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(DB_FILE),
            b"this is not a database at all, just some text",
        )
        .unwrap();
        let before = snapshot(&dir);
        assert!(matches!(Store::open(&dir), Err(StoreError::Sqlite(_))));
        assert!(before == snapshot(&dir));
        fs::write(dir.join(DB_FILE), b"").unwrap();
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_floor_decided_for_every_version() {
        // Every schema version has a decided floor (None before the column existed), the table is
        // contiguous, and this build writes the floor its own row says.
        assert_eq!(READ_FLOORS.len() as i64, SCHEMA_VERSION);
        for (i, (v, floor)) in READ_FLOORS.iter().enumerate() {
            assert_eq!(*v, i as i64 + 1);
            if let Some(f) = floor {
                assert!(*f <= *v && *f >= 1, "floor {f} of version {v}");
            }
        }
        assert_eq!(READ_FLOORS[SCHEMA_VERSION as usize - 1].1, Some(READ_FLOOR));
        assert!(READ_FLOORS[..5].iter().all(|(_, f)| f.is_none()));
    }

    #[test]
    fn v5_to_v6_adds_the_floor_and_keeps_every_row() {
        let dir = scratch("v5-to-v6");
        fs::create_dir_all(&dir).unwrap();
        {
            let c = Connection::open(dir.join(DB_FILE)).unwrap();
            c.execute_batch(
                "CREATE TABLE schema_version (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL);
                 INSERT INTO schema_version VALUES (1, 2);",
            )
            .unwrap();
            c.execute_batch(MIGRATION_V2).unwrap();
            c.execute_batch(MIGRATION_V3).unwrap();
            c.execute_batch(MIGRATION_V4).unwrap();
            c.execute_batch(MIGRATION_V5).unwrap();
            c.execute_batch(
                "UPDATE schema_version SET version = 5;
                 INSERT INTO conversations VALUES ('c', 'standard');
                 INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                     VALUES ('c', 'node', 0, NULL, 'user', 'kept-v5-row');",
            )
            .unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), 6);
        let (v, f): (i64, i64) = s
            .connection()
            .query_row(
                "SELECT version, read_floor FROM schema_version WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((v, f), (SCHEMA_VERSION, READ_FLOOR));
        let body: String = s
            .connection()
            .query_row("SELECT body FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "kept-v5-row");
        // An older build's query (version only, by name) is unaffected by the new column.
        let old: i64 = s
            .connection()
            .query_row("SELECT version FROM schema_version WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(old, SCHEMA_VERSION);
        // Opening again changes nothing (the floor is not rewritten).
        drop(s);
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_floor_above_this_build_is_refused_even_with_our_version() {
        let dir = scratch("floor-above");
        let s = Store::open(&dir).unwrap();
        s.connection()
            .execute(
                "UPDATE schema_version SET read_floor = ?1",
                [SCHEMA_VERSION + 1],
            )
            .unwrap();
        s.checkpoint_for_test();
        drop(s);
        let before = snapshot(&dir);
        match Store::open(&dir) {
            Err(StoreError::NewerSchema { found, supported }) => {
                assert_eq!((found, supported), (SCHEMA_VERSION + 1, SCHEMA_VERSION));
            }
            other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
        }
        assert!(before == snapshot(&dir));
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_floor_at_or_below_this_build_or_none_does_not_refuse() {
        for (name, set) in [
            ("floor-same", "UPDATE schema_version SET read_floor = 6"),
            ("floor-lower", "UPDATE schema_version SET read_floor = 1"),
            ("floor-null", "UPDATE schema_version SET read_floor = NULL"),
        ] {
            let dir = scratch(name);
            let s = Store::open(&dir).unwrap();
            s.connection().execute(set, []).unwrap();
            drop(s);
            let s = Store::open(&dir).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
            s.wipe().unwrap();
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_relative_path_becomes_an_absolute_uri() {
        let rel = Path::new("some-rel-dir").join(DB_FILE);
        let abs = std::path::absolute(&rel).unwrap();
        let u = sqlite_uri(&rel, "immutable=1");
        assert_eq!(u, sqlite_uri(&abs, "immutable=1"));
        assert!(!u.starts_with("file:///some-rel-dir"), "{u}");
    }

    /// A rollback-journal database (version row `version`) with a transaction in flight: the main
    /// file holds half-written pages and the `-journal` the originals, copied while the writer
    /// still has the transaction open, so the copy has a hot journal.
    fn hot_journal_file(name: &str, version: i64) -> PathBuf {
        let src = scratch(&format!("{name}-src"));
        let dir = scratch(name);
        fs::create_dir_all(&src).unwrap();
        let file = src.join(DB_FILE);
        let c = Connection::open(&file).unwrap();
        c.execute_batch(
            "PRAGMA journal_mode = DELETE;
             CREATE TABLE schema_version (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL);
             CREATE TABLE t (v TEXT);
             INSERT INTO t VALUES ('zq-original-row');",
        )
        .unwrap();
        c.execute("INSERT INTO schema_version VALUES (1, ?1)", [version])
            .unwrap();
        c.execute_batch("PRAGMA synchronous = OFF; PRAGMA cache_size = 1; BEGIN;")
            .unwrap();
        for _ in 0..200 {
            c.execute("INSERT INTO t VALUES (?1)", ["zq-partial-row".repeat(150)])
                .unwrap();
        }
        c.execute(
            "UPDATE t SET v = 'zq-changed-row' WHERE v = 'zq-original-row'",
            [],
        )
        .unwrap();
        fs::create_dir_all(&dir).unwrap();
        for suffix in ["", "-journal"] {
            fs::copy(
                src.join(format!("{DB_FILE}{suffix}")),
                dir.join(format!("{DB_FILE}{suffix}")),
            )
            .unwrap();
        }
        drop(c);
        let _ = wipe_files(&src);
        let _ = fs::remove_dir_all(&src);
        dir
    }

    #[test]
    fn a_hot_journal_on_an_older_file_still_opens_and_rolls_back() {
        let dir = hot_journal_file("journal-older", 1);
        // Positive controls: a hot journal, and the half-written pages are in the main file.
        assert!(file_len(&sidecar(&dir.join(DB_FILE), "-journal")).unwrap_or(0) > 0);
        assert!(contains(
            &fs::read(dir.join(DB_FILE)).unwrap(),
            b"zq-partial-row"
        ));
        let s = Store::open(&dir).unwrap();
        let rows: Vec<String> = {
            let mut stmt = s.connection().prepare("SELECT v FROM t").unwrap();
            let rows = stmt.query_map([], |r| r.get(0)).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            rows,
            ["zq-original-row"],
            "the unfinished transaction rolled back"
        );
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_hot_journal_on_a_newer_looking_file_is_never_written() {
        let dir = hot_journal_file("journal-newer", 99);
        let before = snapshot(&dir);
        assert!(bytes_of(&before, "-journal").len() > 512);
        let opens = rw_opens();
        assert!(matches!(
            Store::open(&dir),
            Err(StoreError::NewerSchema { found: 99, .. })
        ));
        assert_eq!(
            rw_opens(),
            opens,
            "a read-write open came before the refusal"
        );
        assert!(
            before == snapshot(&dir),
            "the refusal wrote or removed a file"
        );
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_hot_wal_with_a_floor_above_ours_is_refused_and_left_alone() {
        let dir = newer_file_with_hot_wal("floor-hot", SCHEMA_VERSION, Some(SCHEMA_VERSION + 3));
        let before = snapshot(&dir);
        let opens = rw_opens();
        assert!(matches!(
            Store::open(&dir),
            Err(StoreError::NewerSchema { .. })
        ));
        assert_eq!(
            rw_opens(),
            opens,
            "a read-write open came before the refusal"
        );
        let after = snapshot(&dir);
        assert!(bytes_of(&before, "") == bytes_of(&after, ""));
        assert!(bytes_of(&before, "-wal") == bytes_of(&after, "-wal"));
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Read-write opens `Store::open` made on this thread so far.
    fn rw_opens() -> u32 {
        RW_OPENS.with(|c| c.get())
    }

    fn scratch(name: &str) -> PathBuf {
        let d = crate::scratch::temp_dir().join(format!("hideout-converse-{name}"));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn one_failed_purge_doesnt_keep_the_others_or_the_truncate() {
        let dir = scratch("resume-one-fails");
        let s = Store::open(&dir).unwrap();
        for id in ["a", "b"] {
            s.connection()
                .execute_batch(&format!(
                    "INSERT INTO conversations VALUES ('{id}', 'standard');
                     INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                         VALUES ('{id}', 'node', 0, NULL, 'user', 'zz-marker-{id}');"
                ))
                .unwrap();
            s.tombstone(id).unwrap();
        }
        let r = s.resume_purges_with(&|s, id| {
            if id == "a" {
                Err(StoreError::Corrupt("injected".into()))
            } else {
                s.purge_rows(id)
            }
        });
        assert!(r.is_err());
        assert_eq!(s.owed_purges().unwrap(), ["a"]);
        let wal = dir.join(format!("{DB_FILE}-wal"));
        assert_eq!(fs::metadata(&wal).map_or(0, |m| m.len()), 0, "truncated");
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unfinished_purge_is_owed_and_never_stops_the_open() {
        let dir = scratch("owed-purge");
        let s = Store::open(&dir).unwrap();
        s.connection()
            .execute_batch(
                "INSERT INTO conversations VALUES ('c', 'standard');
                 INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                     VALUES ('c', 'node', 0, NULL, 'user', 'stay');",
            )
            .unwrap();
        assert!(s.owed_purges().unwrap().is_empty());
        s.tombstone("c").unwrap();
        assert_eq!(s.owed_purges().unwrap(), ["c"]);
        s.purge("c").unwrap();
        assert!(s.owed_purges().unwrap().is_empty());
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opens_in_wal_with_a_schema_version_and_round_trips() {
        let dir = scratch("roundtrip");
        {
            let s = Store::open(&dir).unwrap();
            assert_eq!(s.journal_mode().unwrap().to_lowercase(), "wal");
            assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
            let c = s.connection();
            c.execute("CREATE TABLE t (k TEXT PRIMARY KEY, v TEXT NOT NULL)", [])
                .unwrap();
            c.execute("INSERT INTO t VALUES ('a', 'unique-marker-9f3')", [])
                .unwrap();
        }
        let s = Store::open(&dir).unwrap();
        let v: String = s
            .connection()
            .query_row("SELECT v FROM t WHERE k = 'a'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "unique-marker-9f3");
        assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_newer_schema_is_refused_and_left_alone() {
        let dir = scratch("newer");
        let s = Store::open(&dir).unwrap();
        s.connection()
            .execute("UPDATE schema_version SET version = 99", [])
            .unwrap();
        s.checkpoint_for_test();
        drop(s);
        let file = dir.join(DB_FILE);
        let before = (
            fs::read(&file).unwrap(),
            fs::metadata(&file).unwrap().modified().unwrap(),
        );
        let sidecars_before = names(&dir);
        match Store::open(&dir) {
            Err(StoreError::NewerSchema { found: 99, .. }) => {}
            other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
        }
        let after = (
            fs::read(&file).unwrap(),
            fs::metadata(&file).unwrap().modified().unwrap(),
        );
        assert!(before == after, "refused open changed the file");
        assert_eq!(sidecars_before, names(&dir));
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_non_empty_database_without_our_table_is_refused_and_left_alone() {
        let dir = scratch("foreign");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(DB_FILE);
        {
            let c = Connection::open(&file).unwrap();
            c.execute("CREATE TABLE other (x TEXT)", []).unwrap();
            c.execute("INSERT INTO other VALUES ('theirs')", [])
                .unwrap();
        }
        let before = (
            fs::read(&file).unwrap(),
            fs::metadata(&file).unwrap().modified().unwrap(),
        );
        assert!(matches!(
            Store::open(&dir),
            Err(StoreError::ForeignDatabase)
        ));
        let after = (
            fs::read(&file).unwrap(),
            fs::metadata(&file).unwrap().modified().unwrap(),
        );
        assert!(before == after);
        assert_eq!(names(&dir), vec![DB_FILE.to_string()]);
        wipe_files(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wal_is_required_and_checked_in_release_too() {
        // An in-memory database cannot use WAL: SQLite answers "memory".
        let mem = Connection::open_in_memory().unwrap();
        match ensure_wal(&mem) {
            Err(StoreError::NotWal(m)) => assert_eq!(m, "memory"),
            other => panic!("expected NotWal, got {:?}", other.map(|_| ())),
        }
        let dir = scratch("wal-ok");
        let s = Store::open(&dir).unwrap();
        assert!(ensure_wal(s.connection()).is_ok());
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pragmas_are_set_on_every_open() {
        let dir = scratch("pragmas");
        drop(Store::open(&dir).unwrap());
        let s = Store::open(&dir).unwrap();
        let get = |name: &str| -> i64 {
            s.connection()
                .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(get("foreign_keys"), 1);
        assert_eq!(get("secure_delete"), 1);
        assert_eq!(get("temp_store"), 2); // MEMORY
        assert_eq!(get("synchronous"), 2); // FULL, the default, durable
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wipe_leaves_no_database_or_sidecar_files() {
        let dir = scratch("wipe");
        let s = Store::open(&dir).unwrap();
        s.connection()
            .execute("CREATE TABLE t (v TEXT)", [])
            .unwrap();
        s.connection()
            .execute("INSERT INTO t VALUES ('wipe-marker-77c1')", [])
            .unwrap();
        // WAL mode: the live connection holds -wal and -shm beside the database.
        assert!(
            names(&dir).iter().any(|n| n.ends_with("-wal")),
            "{:?}",
            names(&dir)
        );
        s.wipe().unwrap();
        assert_eq!(names(&dir), Vec::<String>::new());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wipe_files_sweeps_crash_leftovers_and_is_idempotent() {
        let dir = scratch("sweep");
        fs::create_dir_all(&dir).unwrap();
        for n in [
            DB_FILE,
            "conversations.sqlite3-wal",
            "conversations.sqlite3-shm",
            "conversations.sqlite3-journal",
        ] {
            fs::write(dir.join(n), b"left over").unwrap();
        }
        fs::write(dir.join("keep.txt"), b"not ours").unwrap();
        wipe_files(&dir).unwrap();
        wipe_files(&dir).unwrap();
        assert_eq!(names(&dir), vec!["keep.txt".to_string()]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_deleted_row_is_zeroed_in_the_database_file() {
        let dir = scratch("secure-delete");
        let s = Store::open(&dir).unwrap();
        let marker = "synthetic-title-d41d8cd9-secure";
        s.connection()
            .execute("CREATE TABLE t (v TEXT)", [])
            .unwrap();
        s.connection()
            .execute("INSERT INTO t VALUES (?1)", [marker])
            .unwrap();
        s.checkpoint_for_test();
        // Positive control: the marker is in the file before the delete.
        assert!(contains(
            &fs::read(dir.join(DB_FILE)).unwrap(),
            marker.as_bytes()
        ));
        s.connection().execute("DELETE FROM t", []).unwrap();
        s.checkpoint_for_test();
        assert!(!contains(
            &fs::read(dir.join(DB_FILE)).unwrap(),
            marker.as_bytes()
        ));
        s.wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    impl Store {
        /// Test helper: fold the WAL into the database file.
        fn checkpoint_for_test(&self) {
            self.conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .unwrap();
        }
    }
}
