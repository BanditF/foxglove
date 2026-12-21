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
pub const SCHEMA_VERSION: i64 = 2;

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
        tx.commit()?;
        Ok(Store {
            conn,
            dir: dir.to_path_buf(),
        })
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
        assert_eq!(s.schema_version().unwrap(), 2);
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
