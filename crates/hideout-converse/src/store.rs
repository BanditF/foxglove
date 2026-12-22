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
pub const SCHEMA_VERSION: i64 = 5;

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

pub struct Store {
    conn: Connection,
    dir: PathBuf,
}

/// How long a connection waits for another one's lock before failing. Small and fixed: L1 adds
/// more connections (writer plus readers), and a brief wait beats an instant `SQLITE_BUSY`.
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(2000);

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

fn refuse_newer(found: Option<i64>) -> Result<(), StoreError> {
    match found {
        Some(v) if v > SCHEMA_VERSION => Err(StoreError::NewerSchema {
            found: v,
            supported: SCHEMA_VERSION,
        }),
        _ => Ok(()),
    }
}

impl Store {
    /// Open (creating when absent) the store in `dir`, WAL on, schema version recorded.
    /// The file's version is read first, without writing; a newer or foreign file is refused
    /// before any pragma or table touches it. Then WAL and the per-connection pragmas are set and
    /// the table is created and filled in one immediate transaction (a concurrent open waits).
    pub fn open(dir: &Path) -> Result<Store, StoreError> {
        fs::create_dir_all(dir)?;
        let conn = Connection::open(dir.join(DB_FILE))?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        refuse_newer(read_version(&conn)?)?;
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
        let found = read_version(&tx)?;
        refuse_newer(found)?;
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
