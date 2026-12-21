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
pub const SCHEMA_VERSION: i64 = 1;
/// Sidecar suffixes SQLite may leave beside the database (WAL mode and rollback journal).
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Io(io::Error),
    /// The file was written by a newer build; it is left untouched.
    NewerSchema {
        found: i64,
        supported: i64,
    },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "store: {e}"),
            StoreError::Io(e) => write!(f, "store file: {e}"),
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
impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

pub struct Store {
    conn: Connection,
    dir: PathBuf,
}

impl Store {
    /// Open (creating when absent) the store in `dir`, WAL on, schema version recorded.
    pub fn open(dir: &Path) -> Result<Store, StoreError> {
        fs::create_dir_all(dir)?;
        let conn = Connection::open(dir.join(DB_FILE))?;
        // `journal_mode` answers with a row, so it is read, not executed.
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        debug_assert!(mode.eq_ignore_ascii_case("wal"));
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 version INTEGER NOT NULL
             );",
        )?;
        let found: Option<i64> = conn
            .query_row("SELECT version FROM schema_version WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        match found {
            None => {
                conn.execute(
                    "INSERT INTO schema_version (id, version) VALUES (1, ?1)",
                    [SCHEMA_VERSION],
                )?;
            }
            Some(v) if v > SCHEMA_VERSION => {
                return Err(StoreError::NewerSchema {
                    found: v,
                    supported: SCHEMA_VERSION,
                });
            }
            Some(_) => {}
        }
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

    /// Raw connection for the skeleton's round-trip test; L1 replaces it with typed methods.
    pub fn connection(&self) -> &Connection {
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

/// Remove the database file and its sidecars from `dir`; absent files are fine (idempotent).
pub fn wipe_files(dir: &Path) -> io::Result<()> {
    let base = dir.join(DB_FILE);
    let mut all = vec![base.clone()];
    for s in SIDECARS {
        let mut p = base.clone().into_os_string();
        p.push(s);
        all.push(PathBuf::from(p));
    }
    for p in all {
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("hideout-converse-{name}-{}", std::process::id()));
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
        drop(s);
        match Store::open(&dir) {
            Err(StoreError::NewerSchema { found: 99, .. }) => {}
            other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
        }
        wipe_files(&dir).unwrap();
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
    fn wiped_bytes_are_not_left_in_the_directory() {
        let dir = scratch("bytes");
        let s = Store::open(&dir).unwrap();
        s.connection()
            .execute("CREATE TABLE t (v TEXT)", [])
            .unwrap();
        s.connection()
            .execute("INSERT INTO t VALUES ('synthetic-title-d41d8cd9')", [])
            .unwrap();
        s.wipe().unwrap();
        for e in fs::read_dir(&dir).unwrap() {
            let b = fs::read(e.unwrap().path()).unwrap();
            assert!(!b.windows(24).any(|w| w == b"synthetic-title-d41d8cd9"));
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
