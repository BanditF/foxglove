//! A read-only reader of the chat-only conversation file (#2151 item 5, slice 5b). It exists so a
//! file saved by a NEWER Hideout can be read without ever being written: [`Store::open`] refuses
//! such a file, and a refusal that shows nothing helps nobody.
//!
//! The rules, from the plan:
//! - A separate type with no write method. Every read opens its own connection with
//!   `SQLITE_OPEN_READ_ONLY`, turns `query_only` on, runs in one read transaction and closes. It
//!   never migrates, checkpoints, truncates, resumes a purge or writes a tombstone, and it makes no
//!   file of its own: SQLite's `-shm` index on the hot-log path is the one exception (it holds page
//!   numbers and checksums, no message text).
//! - No `-wal` data and no `-journal`: `immutable=1`. SQLite then takes no lock and makes no
//!   sidecar. Afterwards it is checked that no log appeared and the main file did not move; if
//!   something did, the read is thrown away and done once more, and when it is still moving with
//!   no log to read it is "can't be read right now".
//! - A `-wal` with data: `mode=ro`, never immutable (immutable ignores the log, so a tombstone or
//!   the newest messages that live only there would be missed, and a deleted chat shown again).
//! - The log can't be opened (locked, denied) or a `-journal` with data exists: "can't be read right
//!   now". Nothing is shown, and there is never a fallback to immutable.
//! - A file that may be read is one whose version is not newer than ours, or is newer but records a
//!   read floor at or below ours. A floor above ours, or a newer version with no floor, is refused.
//! - Columns are always named, never `*`; each table is checked (`pragma_table_info`) before it is
//!   read. A missing column in what the list needs refuses the whole file, one in what a page
//!   needs refuses that page only. Extra columns and tables are ignored.
//! - A tombstoned conversation is never returned, also when the newer build still owes its
//!   clean-up (rows are still there) and also when its tombstone is only in the log. A page with an
//!   event kind or a role this build doesn't know is refused whole, never shown in part.
//!
//! A reader works on a file that is not newer too (so the layer above can use it for any state it
//! only holds for reading), but it must never be used to write: it has no way to.

use crate::convo::Conversation;
use crate::graph::{Graph, Role};
use crate::import::Link;
use crate::scope::ResolvedScope;
use crate::store::{
    file_len, read_state, sidecar, sqlite_uri, ConvMeta, StoreError, BUSY_TIMEOUT, DB_FILE,
    SCHEMA_VERSION,
};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Most conversations one list returns (the newest); the rest are counted in `left_out`.
pub const MAX_LIST_ROWS: usize = 2000;
/// Most messages one page may hold. A bigger one is refused whole, never cut.
pub const MAX_PAGE_NODES: usize = 10_000;
/// Most message bytes one page may hold.
pub const MAX_PAGE_BYTES: usize = 64 * 1024 * 1024;

/// What a read can say instead of an answer.
#[derive(Debug)]
pub enum ReadError {
    /// The file was saved by a newer build that says older builds must not read it (a floor above
    /// ours), or by one that records no floor at all. Nothing was read.
    Refused {
        found: i64,
        supported: i64,
    },
    /// The file can't be read right now: the log or the file is locked, held, still changing, or
    /// a rollback journal waits to be replayed. Nothing is shown; trying again later may work.
    Unreadable(String),
    /// A table the list needs lacks a column this build names (or is missing). The whole file is
    /// refused.
    Shape {
        table: &'static str,
        column: &'static str,
    },
    /// This one conversation can't be shown. Nothing else is affected.
    Page(PageRefused),
    /// A non-empty database that this layer did not create.
    Foreign,
    Sqlite(rusqlite::Error),
    Io(io::Error),
}

/// Why one conversation's page can't be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageRefused {
    /// An event kind other than `node` (a newer kind, for example a redaction).
    UnknownKind(String),
    /// A role this build does not know.
    UnknownRole(String),
    /// Nodes out of order, or a parent that is not an earlier node.
    OutOfOrder(i64),
    /// A table the page reads lacks a column.
    Shape {
        table: &'static str,
        column: &'static str,
    },
    /// More messages or bytes than a page may hold.
    TooLarge,
    /// A value that doesn't read as this build's type.
    BadRow,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Refused { found, supported } => write!(
                f,
                "store schema {found} may not be read by this build ({supported})"
            ),
            ReadError::Unreadable(m) => write!(f, "store can't be read right now: {m}"),
            ReadError::Shape { table, column } => {
                write!(f, "store table {table} has no column {column}")
            }
            ReadError::Page(p) => write!(f, "conversation can't be shown: {p:?}"),
            ReadError::Foreign => write!(f, "store file is a database this layer did not create"),
            ReadError::Sqlite(e) => write!(f, "store: {e}"),
            ReadError::Io(e) => write!(f, "store file: {e}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        ReadError::Io(e)
    }
}

impl From<StoreError> for ReadError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Sqlite(e) => e.into(),
            StoreError::Io(e) => ReadError::Io(e),
            StoreError::ForeignDatabase => ReadError::Foreign,
            other => ReadError::Unreadable(other.to_string()),
        }
    }
}

impl From<rusqlite::Error> for ReadError {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode as C;
        match e.sqlite_error_code() {
            // A lock, a held file, a log that can't be opened: later may work.
            Some(C::DatabaseBusy | C::DatabaseLocked | C::CannotOpen | C::SystemIoFailure) => {
                ReadError::Unreadable(e.to_string())
            }
            _ => ReadError::Sqlite(e),
        }
    }
}

/// A value that doesn't read as the type this build expects makes the page unshowable, not the
/// whole read fail.
fn page_row(e: rusqlite::Error) -> ReadError {
    use rusqlite::Error as E;
    match e {
        E::FromSqlConversionFailure(..)
        | E::InvalidColumnType(..)
        | E::IntegralValueOutOfRange(..)
        | E::Utf8Error(..) => ReadError::Page(PageRefused::BadRow),
        e => e.into(),
    }
}

/// What the file says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    /// The schema version the file records.
    pub version: i64,
    /// The read floor the file records (`None` before v6).
    pub read_floor: Option<i64>,
    /// Written by a newer build than this one: it is read here but nothing in it is changed.
    pub newer: bool,
}

/// One conversation in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRow {
    /// Id, title, folder, model pin and times (`updated_at` is unix seconds).
    pub meta: ConvMeta,
    pub scope: ResolvedScope,
    /// How many messages (events of kind `node`) it holds.
    pub nodes: usize,
    /// The original this one is a copy of, when it is a chat-only copy.
    pub copy_of: Option<String>,
}

/// The list: newest change first, at most [`MAX_LIST_ROWS`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadList {
    pub rows: Vec<ReadRow>,
    /// Live conversations not in `rows`: over the cap, or with a value this build can't read.
    pub left_out: usize,
}

/// Read-only access to the store in a directory. Holds no connection and makes no file; each call
/// opens, reads in one transaction and closes (no polling: the caller reads on events).
#[derive(Debug, Clone)]
pub struct Reader {
    file: PathBuf,
}

/// Columns the list needs (store-level): any missing refuses the whole file.
const LIST_COLUMNS: [(&str, &[&str]); 5] = [
    ("tombstones", &["conversation_id"]),
    (
        "conv_meta",
        &[
            "conversation_id",
            "title",
            "folder",
            "model",
            "created_at",
            "updated_at",
        ],
    ),
    ("conversations", &["id", "scope"]),
    ("imports", &["legacy_id", "conversation_id", "at", "gaps"]),
    ("events", &["conversation_id", "kind"]),
];
/// Columns a page needs beyond those (page-level): any missing refuses that page only.
const PAGE_COLUMNS: (&str, &[&str]) = (
    "events",
    &[
        "seq",
        "conversation_id",
        "kind",
        "node_id",
        "parent_id",
        "role",
        "body",
    ],
);

/// The first of `cols` the table lacks (or all of them when it is missing).
fn lacking(
    conn: &Connection,
    table: &'static str,
    cols: &[&'static str],
) -> Result<Option<&'static str>, ReadError> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let have: HashSet<String> = stmt
        .query_map([table], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(cols.iter().copied().find(|c| !have.contains(*c)))
}

impl Reader {
    /// A reader of the store in `dir`. Does nothing to the disk.
    pub fn new(dir: &Path) -> Reader {
        Reader {
            file: dir.join(DB_FILE),
        }
    }

    /// Runs `f` on a read-only connection chosen by the open rules, inside one read transaction,
    /// after the version, floor and list columns were checked. `Ok(None)`: there is no database
    /// (or nothing in it yet), and nothing was made.
    fn read<T>(
        &self,
        mut f: impl FnMut(&Connection) -> Result<T, ReadError>,
    ) -> Result<Option<T>, ReadError> {
        let file = self.file.as_path();
        if file_len(file).unwrap_or(0) == 0 {
            return Ok(None);
        }
        let wal = sidecar(file, "-wal");
        let journal = sidecar(file, "-journal");
        let has = |p: &Path| file_len(p).unwrap_or(0) > 0;
        // A rollback journal with data would have to be replayed; a reader can't, and what the
        // main file holds meanwhile may be half of a transaction.
        if has(&journal) {
            return Err(ReadError::Unreadable(
                "an unfinished rollback journal".into(),
            ));
        }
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
                let before = stamp();
                let conn = Connection::open_with_flags(sqlite_uri(file, "immutable=1"), flags)?;
                let out = guarded(&conn, &mut f);
                drop(conn);
                // A writer may have started meanwhile: trust the read only if nothing moved.
                if !has(&wal) && !has(&journal) && stamp() == before {
                    return out;
                }
            }
            if !has(&wal) {
                return Err(ReadError::Unreadable(
                    "the file is changing and has no log to read".into(),
                ));
            }
        }
        let conn = Connection::open_with_flags(sqlite_uri(file, "mode=ro"), flags)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        guarded(&conn, &mut f)
    }

    /// What the file says about its version and floor; `None` when there is no database. Errors as
    /// a list would, so a caller can ask this first and show the reason.
    pub fn access(&self) -> Result<Option<Access>, ReadError> {
        self.read(|conn| {
            let (v, floor) = read_state(conn)?;
            let version = v.unwrap_or(0);
            Ok(Access {
                version,
                read_floor: floor,
                newer: version > SCHEMA_VERSION,
            })
        })
    }

    /// The live conversations, newest change first. Tombstoned ones (also those the newer build
    /// still owes a clean-up, and those tombstoned only in the log) are not in it.
    pub fn list(&self) -> Result<ReadList, ReadError> {
        Ok(self
            .read(|conn| {
                let total: i64 = conn.query_row(
                    "SELECT count(*) FROM conv_meta m WHERE NOT EXISTS
                         (SELECT 1 FROM tombstones t WHERE t.conversation_id = m.conversation_id)",
                    [],
                    |r| r.get(0),
                )?;
                let mut stmt = conn.prepare(
                    "SELECT m.conversation_id, m.title, m.folder, m.model, m.created_at,
                            m.updated_at, c.scope,
                            (SELECT count(*) FROM events e
                              WHERE e.conversation_id = m.conversation_id AND e.kind = 'node'),
                            (SELECT i.legacy_id FROM imports i
                              WHERE i.conversation_id = m.conversation_id)
                     FROM conv_meta m LEFT JOIN conversations c ON c.id = m.conversation_id
                     WHERE NOT EXISTS
                         (SELECT 1 FROM tombstones t WHERE t.conversation_id = m.conversation_id)
                     ORDER BY m.updated_at DESC, m.conversation_id
                     LIMIT ?1",
                )?;
                let mut rows = stmt.query([MAX_LIST_ROWS as i64])?;
                let mut out = Vec::new();
                while let Some(r) = rows.next()? {
                    // A row whose values don't read as this build's types is left out and counted.
                    let row = (|| -> rusqlite::Result<ReadRow> {
                        Ok(ReadRow {
                            meta: ConvMeta {
                                id: r.get(0)?,
                                title: r.get(1)?,
                                folder: r.get(2)?,
                                model: r.get(3)?,
                                created_at: r.get(4)?,
                                updated_at: r.get(5)?,
                            },
                            scope: ResolvedScope::from_stored(&r.get::<_, String>(6)?),
                            nodes: usize::try_from(r.get::<_, i64>(7)?).unwrap_or(0),
                            copy_of: r.get(8)?,
                        })
                    })();
                    if let Ok(row) = row {
                        out.push(row);
                    }
                }
                let left_out = usize::try_from(total)
                    .unwrap_or(0)
                    .saturating_sub(out.len());
                Ok(ReadList {
                    rows: out,
                    left_out,
                })
            })?
            .unwrap_or_default())
    }

    /// The copies made so far, as links (those whose copy was deleted are not in it).
    pub fn links(&self) -> Result<Vec<Link>, ReadError> {
        Ok(self
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT legacy_id, conversation_id, at, gaps FROM imports i
                     WHERE NOT EXISTS
                         (SELECT 1 FROM tombstones t WHERE t.conversation_id = i.conversation_id)
                     ORDER BY at, legacy_id LIMIT ?1",
                )?;
                let mut rows = stmt.query([MAX_LIST_ROWS as i64])?;
                let mut out = Vec::new();
                while let Some(r) = rows.next()? {
                    let link = (|| -> rusqlite::Result<Link> {
                        Ok(Link {
                            legacy_id: r.get(0)?,
                            conversation_id: r.get(1)?,
                            at: r.get(2)?,
                            gaps: r.get::<_, i64>(3)?.max(0) as u32,
                        })
                    })();
                    if let Ok(l) = link {
                        out.push(l);
                    }
                }
                Ok(out)
            })?
            .unwrap_or_default())
    }

    /// The ids deleted (tombstoned) whose rows are still in the file: a clean-up the writing build
    /// still owes. Ids only; nothing is purged here. At most [`MAX_LIST_ROWS`], sorted.
    pub fn owed(&self) -> Result<Vec<String>, ReadError> {
        Ok(self
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT conversation_id FROM tombstones t WHERE
                        EXISTS (SELECT 1 FROM conversations WHERE id = t.conversation_id)
                     OR EXISTS (SELECT 1 FROM events WHERE conversation_id = t.conversation_id)
                     OR EXISTS (SELECT 1 FROM conv_meta WHERE conversation_id = t.conversation_id)
                     ORDER BY conversation_id LIMIT ?1",
                )?;
                let mut rows = stmt.query([MAX_LIST_ROWS as i64])?;
                let mut out = Vec::new();
                while let Some(r) = rows.next()? {
                    if let Ok(id) = r.get::<_, String>(0) {
                        out.push(id);
                    }
                }
                Ok(out)
            })?
            .unwrap_or_default())
    }

    /// One conversation's messages and scope, read-only: the same [`Conversation`] the layer's
    /// pages use, with no sent records and no guard facts (they only matter for sending) and not
    /// durable. `Ok(None)` for an unknown or tombstoned id. A page with an event kind or a role
    /// this build doesn't know, out of order, or too large is refused whole.
    pub fn open(&self, id: &str) -> Result<Option<Conversation>, ReadError> {
        Ok(self.read(|conn| open_page(conn, id))?.flatten())
    }
}

/// Runs `f` on `conn` inside one read transaction with `query_only` on, after the file's version,
/// floor and the list's columns are checked.
fn guarded<T>(
    conn: &Connection,
    f: &mut impl FnMut(&Connection) -> Result<T, ReadError>,
) -> Result<Option<T>, ReadError> {
    conn.pragma_update(None, "query_only", "ON")?;
    conn.execute_batch("BEGIN")?;
    let out = checked(conn, f);
    let _ = conn.execute_batch("END");
    out
}

fn checked<T>(
    conn: &Connection,
    f: &mut impl FnMut(&Connection) -> Result<T, ReadError>,
) -> Result<Option<T>, ReadError> {
    if let Some(column) = lacking(conn, "schema_version", &["id", "version"])? {
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table'
                            AND name = 'schema_version')",
            [],
            |r| r.get(0),
        )?;
        if !exists {
            // Not ours (an error), or nothing in it yet.
            read_state(conn)?;
            return Ok(None);
        }
        return Err(ReadError::Shape {
            table: "schema_version",
            column,
        });
    }
    let (found, floor) = read_state(conn)?;
    let Some(found) = found else {
        // A database with nothing in it yet.
        return Ok(None);
    };
    if floor.is_some_and(|f| f > SCHEMA_VERSION) || (found > SCHEMA_VERSION && floor.is_none()) {
        return Err(ReadError::Refused {
            found: found.max(floor.unwrap_or(0)),
            supported: SCHEMA_VERSION,
        });
    }
    for (table, cols) in LIST_COLUMNS {
        if let Some(column) = lacking(conn, table, cols)? {
            return Err(ReadError::Shape { table, column });
        }
    }
    f(conn).map(Some)
}

fn open_page(conn: &Connection, id: &str) -> Result<Option<Conversation>, ReadError> {
    let tombstoned: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = ?1)",
        [id],
        |r| r.get(0),
    )?;
    if tombstoned {
        return Ok(None);
    }
    let raw: Option<String> = conn
        .query_row("SELECT scope FROM conversations WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(page_row)?;
    let Some(raw) = raw else { return Ok(None) };
    let (table, cols) = PAGE_COLUMNS;
    if let Some(column) = lacking(conn, table, cols)? {
        return Err(ReadError::Page(PageRefused::Shape { table, column }));
    }
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM events WHERE conversation_id = ?1",
        [id],
        |r| r.get(0),
    )?;
    if usize::try_from(count).map_or(true, |n| n > MAX_PAGE_NODES) {
        return Err(ReadError::Page(PageRefused::TooLarge));
    }
    let mut stmt = conn.prepare(
        "SELECT kind, node_id, parent_id, role, body FROM events
         WHERE conversation_id = ?1 ORDER BY seq",
    )?;
    let mut rows = stmt.query([id])?;
    let mut graph = Graph::new();
    let mut bytes = 0usize;
    while let Some(r) = rows.next()? {
        let (kind, node, parent, role, body) = (|| -> rusqlite::Result<_> {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })()
        .map_err(page_row)?;
        if kind != "node" {
            return Err(ReadError::Page(PageRefused::UnknownKind(kind)));
        }
        let Some(role) = Role::parse(&role) else {
            return Err(ReadError::Page(PageRefused::UnknownRole(role)));
        };
        if node < 0 || node as u64 != graph.next_id() {
            return Err(ReadError::Page(PageRefused::OutOfOrder(node)));
        }
        bytes = bytes.saturating_add(body.len());
        if bytes > MAX_PAGE_BYTES {
            return Err(ReadError::Page(PageRefused::TooLarge));
        }
        let parent = match parent {
            None => None,
            Some(p) if p >= 0 => Some(p as u64),
            Some(_) => return Err(ReadError::Page(PageRefused::OutOfOrder(node))),
        };
        graph
            .push(parent, role, body)
            .map_err(|_| ReadError::Page(PageRefused::OutOfOrder(node)))?;
    }
    Ok(Some(Conversation::from_read_only(
        id,
        ResolvedScope::from_stored(&raw),
        graph,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{wipe_files, Store};
    use std::time::SystemTime;

    /// Text in a message of conversation `a`, and in a table the build does not know.
    const MARKER: &str = "zq-reader-message-5b1f0c9e";
    const LATER: &str = "zq-reader-later-table-77d2e1a4";
    /// Text in the log only (a message that lives in no main file).
    const HOT: &str = "zq-reader-hot-log-3c8a6b10";

    fn scratch(name: &str) -> PathBuf {
        let d = crate::scratch::temp_dir().join(format!("hideout-reader-{name}"));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// What to build: a file saved by a build with schema `version` and read floor `floor`.
    struct Fixture {
        name: &'static str,
        version: i64,
        floor: Option<i64>,
        /// Run in the main file (before it is folded in), after the base rows.
        main_sql: &'static str,
        /// Run after that, left only in the unfinished log (the files are copied while the
        /// writer still holds the database, so nothing folds the log in).
        hot_sql: &'static str,
    }

    impl Fixture {
        fn newer(name: &'static str) -> Fixture {
            Fixture {
                name,
                version: SCHEMA_VERSION + 1,
                floor: Some(SCHEMA_VERSION),
                main_sql: "",
                hot_sql: "",
            }
        }

        fn build(&self) -> PathBuf {
            let src = scratch(&format!("{}-src", self.name));
            let s = Store::open(&src).unwrap();
            let c = s.connection();
            c.execute_batch(&format!(
                "INSERT INTO conversations VALUES ('a', 'standard'), ('b', 'standard'),
                                                 ('c', 'standard');
                 INSERT INTO conv_meta VALUES ('a', 'Alpha', NULL, 'm1', 10, 300),
                                              ('b', 'Beta', 'work', NULL, 20, 200),
                                              ('c', 'Copy of old', NULL, NULL, 30, 100);
                 INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body) VALUES
                     ('a', 'node', 0, NULL, 'user', 'hello {MARKER}'),
                     ('a', 'node', 1, 0, 'assistant', 'hi'),
                     ('b', 'node', 0, NULL, 'user', 'beta text'),
                     ('b', 'node', 1, 0, 'assistant', 'beta reply'),
                     ('c', 'node', 0, NULL, 'user', 'copied');
                 INSERT INTO imports VALUES ('old-1', 'c', 50, 2);
                 ALTER TABLE conv_meta ADD COLUMN colour TEXT;
                 UPDATE conv_meta SET colour = 'red';
                 CREATE TABLE later_things (v TEXT);
                 INSERT INTO later_things VALUES ('{LATER}');"
            ))
            .unwrap();
            if !self.main_sql.is_empty() {
                c.execute_batch(self.main_sql).unwrap();
            }
            c.execute(
                "UPDATE schema_version SET version = ?1, read_floor = ?2",
                rusqlite::params![self.version, self.floor],
            )
            .unwrap();
            let _: (i64, i64, i64) = c
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap();
            if self.hot_sql.is_empty() {
                drop(s);
                assert_eq!(names(&src), [DB_FILE], "a clean file has no sidecar");
                return src;
            }
            s.connection()
                .query_row("PRAGMA wal_autocheckpoint = 0", [], |_| Ok(()))
                .unwrap();
            s.connection().execute_batch(self.hot_sql).unwrap();
            let dir = scratch(self.name);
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
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// Every file with its bytes and modified time.
    type Snap = Vec<(String, Vec<u8>, Option<SystemTime>)>;

    fn snap(dir: &Path) -> Snap {
        names(dir)
            .into_iter()
            .map(|n| {
                let p = dir.join(&n);
                (
                    n,
                    fs::read(&p).unwrap(),
                    fs::metadata(&p).unwrap().modified().ok(),
                )
            })
            .collect()
    }

    fn part<'a>(s: &'a Snap, suffix: &str) -> &'a (String, Vec<u8>, Option<SystemTime>) {
        let want = format!("{DB_FILE}{suffix}");
        s.iter().find(|(n, ..)| *n == want).unwrap()
    }

    /// The main file and the log are byte-identical (and not touched); the files are the same,
    /// except that `-shm` may be new on the hot-log path, and it holds no message text.
    fn same_but_shm(before: &Snap, after: &Snap) {
        for suffix in ["", "-wal"] {
            if before
                .iter()
                .any(|(n, ..)| *n == format!("{DB_FILE}{suffix}"))
            {
                assert!(
                    part(before, suffix) == part(after, suffix),
                    "{DB_FILE}{suffix} changed"
                );
            }
        }
        let keep = |s: &Snap| -> Vec<String> {
            s.iter()
                .map(|(n, ..)| n.clone())
                .filter(|n| !n.ends_with("-shm"))
                .collect()
        };
        assert_eq!(keep(before), keep(after), "a file was made or removed");
        if let Some((_, shm, _)) = after.iter().find(|(n, ..)| n.ends_with("-shm")) {
            for m in [MARKER, LATER, HOT] {
                assert!(!contains(shm, m.as_bytes()), "-shm holds message text");
            }
        }
    }

    fn all_calls(r: &Reader) -> Vec<String> {
        let list = r.list().unwrap();
        let mut out: Vec<String> = list.rows.iter().map(|x| x.meta.id.clone()).collect();
        for id in ["a", "b", "c", "later", "zz"] {
            if r.open(id).unwrap().is_some() {
                out.push(format!("open:{id}"));
            }
        }
        out.extend(
            r.links()
                .unwrap()
                .into_iter()
                .map(|l| format!("link:{}", l.conversation_id)),
        );
        out.extend(r.owed().unwrap().into_iter().map(|o| format!("owed:{o}")));
        r.access().unwrap();
        out
    }

    fn clean(dir: &Path) {
        let _ = wipe_files(dir);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn clean_newer_reads_immutable_no_byte_no_new_file() {
        let dir = Fixture::newer("clean-newer").build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        let got = all_calls(&r);
        assert_eq!(
            got,
            ["a", "b", "c", "open:a", "open:b", "open:c", "link:c"],
            "{got:?}"
        );
        let after = snap(&dir);
        // Positive control: the extra table and column are in the file, and no read touched them.
        assert!(contains(&before[0].1, LATER.as_bytes()));
        assert!(before == after, "a clean read changed or made a file");
        let acc = r.access().unwrap().unwrap();
        assert_eq!(
            acc,
            Access {
                version: SCHEMA_VERSION + 1,
                read_floor: Some(SCHEMA_VERSION),
                newer: true
            }
        );
        clean(&dir);
    }

    #[test]
    fn list_and_page_have_what_the_workbench_pages_use() {
        let dir = Fixture::newer("shapes").build();
        let r = Reader::new(&dir);
        let list = r.list().unwrap();
        assert_eq!(list.left_out, 0);
        let ids: Vec<_> = list.rows.iter().map(|x| x.meta.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"], "newest change first");
        let a = &list.rows[0];
        assert_eq!(a.meta.title, "Alpha");
        assert_eq!(a.meta.updated_at, 300);
        assert_eq!(a.meta.model.as_deref(), Some("m1"));
        assert_eq!(a.scope, ResolvedScope::Known(crate::scope::Scope::Standard));
        assert_eq!(a.nodes, 2);
        assert_eq!(a.copy_of, None);
        assert_eq!(list.rows[1].meta.folder.as_deref(), Some("work"));
        assert_eq!(list.rows[2].copy_of.as_deref(), Some("old-1"));
        let convo = r.open("a").unwrap().unwrap();
        assert_eq!(convo.id(), "a");
        assert!(!convo.is_durable(), "a read-only page never writes");
        assert!(convo.sent().is_empty() && convo.guards().is_empty());
        let nodes = convo.graph().nodes();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].role, Role::User);
        assert!(nodes[0].text.contains(MARKER));
        assert_eq!(nodes[1].parent, Some(0));
        let links = r.links().unwrap();
        assert_eq!(
            links,
            [Link {
                legacy_id: "old-1".into(),
                conversation_id: "c".into(),
                at: 50,
                gaps: 2
            }]
        );
        assert!(r.open("nope").unwrap().is_none());
        clean(&dir);
    }

    #[test]
    fn hot_wal_reads_log_rows_db_and_wal_unchanged() {
        let mut fx = Fixture::newer("hot-wal");
        fx.hot_sql = "INSERT INTO conversations VALUES ('later', 'standard');
             INSERT INTO conv_meta VALUES ('later', 'Later', NULL, NULL, 40, 400, 'blue');
             INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES ('later', 'node', 0, NULL, 'user', 'zq-reader-hot-log-3c8a6b10');";
        let dir = fx.build();
        let before = snap(&dir);
        // Positive controls: the rows are only in the log.
        assert!(part(&before, "-wal").1.len() > 4096);
        assert!(contains(&part(&before, "-wal").1, HOT.as_bytes()));
        assert!(!contains(&part(&before, "").1, HOT.as_bytes()));
        let r = Reader::new(&dir);
        let got = all_calls(&r);
        assert_eq!(
            got,
            [
                "later",
                "a",
                "b",
                "c",
                "open:a",
                "open:b",
                "open:c",
                "open:later",
                "link:c"
            ],
            "{got:?}"
        );
        let page = r.open("later").unwrap().unwrap();
        assert_eq!(page.graph().nodes()[0].text, HOT);
        same_but_shm(&before, &snap(&dir));
        clean(&dir);
    }

    #[test]
    fn hot_wal_with_no_shm_makes_only_the_shm() {
        let mut fx = Fixture::newer("hot-wal-noshm");
        fx.hot_sql = "UPDATE conv_meta SET title = 'Alpha 2' WHERE conversation_id = 'a'";
        let dir = fx.build();
        let _ = fs::remove_file(dir.join(format!("{DB_FILE}-shm")));
        let before = snap(&dir);
        let list = Reader::new(&dir).list().unwrap();
        assert_eq!(
            list.rows
                .iter()
                .find(|x| x.meta.id == "a")
                .unwrap()
                .meta
                .title,
            "Alpha 2"
        );
        let after = snap(&dir);
        same_but_shm(&before, &after);
        assert!(after.iter().all(|(n, ..)| n.starts_with(DB_FILE)));
        clean(&dir);
    }

    #[test]
    fn tombstone_only_in_wal_is_hidden() {
        let mut fx = Fixture::newer("tomb-wal");
        fx.hot_sql = "INSERT INTO tombstones (conversation_id, at) VALUES ('b', 99)";
        let dir = fx.build();
        let before = snap(&dir);
        // Positive control: the main file alone would still show it.
        assert!(!contains(
            &part(&before, "").1,
            b"tombstones (conversation_id, at)"
        ));
        let r = Reader::new(&dir);
        let ids: Vec<_> = r
            .list()
            .unwrap()
            .rows
            .into_iter()
            .map(|x| x.meta.id)
            .collect();
        assert_eq!(ids, ["a", "c"]);
        assert!(
            r.open("b").unwrap().is_none(),
            "a deleted chat can't be opened by id"
        );
        assert_eq!(
            r.owed().unwrap(),
            ["b"],
            "its clean-up is owed, counted by id"
        );
        same_but_shm(&before, &snap(&dir));
        // The same file without its log still shows b: that is what the log changes.
        let bare = scratch("tomb-wal-bare");
        fs::create_dir_all(&bare).unwrap();
        fs::copy(dir.join(DB_FILE), bare.join(DB_FILE)).unwrap();
        assert_eq!(Reader::new(&bare).list().unwrap().rows.len(), 3);
        clean(&bare);
        clean(&dir);
    }

    #[test]
    fn newer_pending_purge_hidden_unopenable_counted() {
        let mut fx = Fixture::newer("pending-purge");
        // A newer build's delete: the mark is there, the rows and the title still are.
        fx.main_sql = "INSERT INTO tombstones (conversation_id, at) VALUES ('a', 5),
                                                                          ('gone', 6);
                       INSERT INTO tombstones (conversation_id, at) VALUES ('c', 7);";
        let dir = fx.build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        let ids: Vec<_> = r
            .list()
            .unwrap()
            .rows
            .into_iter()
            .map(|x| x.meta.id)
            .collect();
        assert_eq!(ids, ["b"]);
        assert!(r.open("a").unwrap().is_none());
        assert!(r.open("c").unwrap().is_none());
        assert!(r.links().unwrap().is_empty(), "a deleted copy has no link");
        // 'gone' has no rows left: nothing is owed for it.
        assert_eq!(r.owed().unwrap(), ["a", "c"]);
        assert!(before == snap(&dir));
        clean(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn wal_unreadable_refused_no_immutable_fallback() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut fx = Fixture::newer("wal-held");
        fx.hot_sql = "UPDATE conv_meta SET title = 'Alpha 2' WHERE conversation_id = 'a'";
        let dir = fx.build();
        let _ = fs::remove_file(dir.join(format!("{DB_FILE}-shm")));
        let before = snap(&dir);
        // An exclusive handle on the log: nothing else can open it.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join(format!("{DB_FILE}-wal")))
            .unwrap();
        let r = Reader::new(&dir);
        for res in [
            r.list().map(|_| ()),
            r.links().map(|_| ()),
            r.owed().map(|_| ()),
            r.open("a").map(|_| ()),
        ] {
            assert!(matches!(res, Err(ReadError::Unreadable(_))), "{res:?}");
        }
        drop(held);
        // Nothing was shown from the main file's older rows, and nothing was changed.
        let after = snap(&dir);
        same_but_shm(&before, &after);
        clean(&dir);
    }

    #[test]
    fn hot_journal_refused() {
        let dir = Fixture::newer("hot-journal").build();
        fs::write(dir.join(format!("{DB_FILE}-journal")), vec![7u8; 1024]).unwrap();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        assert!(matches!(r.list(), Err(ReadError::Unreadable(_))));
        assert!(matches!(r.open("a"), Err(ReadError::Unreadable(_))));
        assert!(before == snap(&dir));
        clean(&dir);
    }

    #[test]
    fn floor_above_ours_refused() {
        let mut fx = Fixture::newer("floor-above");
        fx.floor = Some(SCHEMA_VERSION + 1);
        let dir = fx.build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        for res in [
            r.list().map(|_| ()),
            r.owed().map(|_| ()),
            r.open("a").map(|_| ()),
        ] {
            assert!(
                matches!(res, Err(ReadError::Refused { found, supported })
                    if found == SCHEMA_VERSION + 1 && supported == SCHEMA_VERSION),
                "{res:?}"
            );
        }
        assert!(before == snap(&dir));
        clean(&dir);
    }

    #[test]
    fn floor_above_ours_with_our_version_refused() {
        let mut fx = Fixture::newer("floor-above-same");
        fx.version = SCHEMA_VERSION;
        fx.floor = Some(SCHEMA_VERSION + 2);
        let dir = fx.build();
        assert!(matches!(
            Reader::new(&dir).list(),
            Err(ReadError::Refused { .. })
        ));
        clean(&dir);
    }

    #[test]
    fn floor_missing_on_a_newer_file_refused() {
        let mut fx = Fixture::newer("floor-missing");
        fx.floor = None;
        let dir = fx.build();
        assert!(matches!(
            Reader::new(&dir).list(),
            Err(ReadError::Refused { .. })
        ));
        clean(&dir);
    }

    #[test]
    fn missing_list_column_refuses_store() {
        let mut fx = Fixture::newer("no-title");
        fx.main_sql = "ALTER TABLE conv_meta DROP COLUMN title";
        let dir = fx.build();
        let r = Reader::new(&dir);
        for res in [
            r.list().map(|_| ()),
            r.open("a").map(|_| ()),
            r.owed().map(|_| ()),
        ] {
            assert!(
                matches!(
                    res,
                    Err(ReadError::Shape {
                        table: "conv_meta",
                        column: "title"
                    })
                ),
                "{res:?}"
            );
        }
        clean(&dir);
    }

    #[test]
    fn missing_table_refuses_store() {
        let mut fx = Fixture::newer("no-imports");
        fx.main_sql = "DROP TABLE imports";
        let dir = fx.build();
        assert!(matches!(
            Reader::new(&dir).links(),
            Err(ReadError::Shape {
                table: "imports",
                column: "legacy_id"
            })
        ));
        clean(&dir);
    }

    #[test]
    fn missing_events_column_refuses_page_only() {
        let mut fx = Fixture::newer("no-body");
        fx.main_sql = "ALTER TABLE events DROP COLUMN body";
        let dir = fx.build();
        let r = Reader::new(&dir);
        // The list does not read the body: it still works.
        assert_eq!(r.list().unwrap().rows.len(), 3);
        assert!(matches!(
            r.open("a"),
            Err(ReadError::Page(PageRefused::Shape {
                table: "events",
                column: "body"
            }))
        ));
        clean(&dir);
    }

    #[test]
    fn unknown_event_kind_refuses_page() {
        let mut fx = Fixture::newer("kind");
        fx.main_sql = "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                       VALUES ('a', 'redaction', 2, 1, 'user', 'x')";
        let dir = fx.build();
        let r = Reader::new(&dir);
        assert!(matches!(
            r.open("a"),
            Err(ReadError::Page(PageRefused::UnknownKind(k))) if k == "redaction"
        ));
        // Only that page; and the list counts messages by their known kind.
        assert!(r.open("b").unwrap().is_some());
        assert_eq!(r.list().unwrap().rows[0].nodes, 2);
        clean(&dir);
    }

    #[test]
    fn unknown_role_refuses_page() {
        let mut fx = Fixture::newer("role");
        fx.main_sql = "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                       VALUES ('b', 'node', 2, 1, 'narrator', 'x')";
        let dir = fx.build();
        let r = Reader::new(&dir);
        assert!(matches!(
            r.open("b"),
            Err(ReadError::Page(PageRefused::UnknownRole(k))) if k == "narrator"
        ));
        assert!(r.open("a").unwrap().is_some());
        clean(&dir);
    }

    #[test]
    fn nodes_out_of_order_or_bad_parent_refuse_page() {
        let mut fx = Fixture::newer("order");
        fx.main_sql = "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                           VALUES ('a', 'node', 5, 1, 'user', 'x');
                       INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                           VALUES ('b', 'node', 2, 9, 'user', 'x');";
        let dir = fx.build();
        let r = Reader::new(&dir);
        assert!(matches!(
            r.open("a"),
            Err(ReadError::Page(PageRefused::OutOfOrder(5)))
        ));
        assert!(matches!(
            r.open("b"),
            Err(ReadError::Page(PageRefused::OutOfOrder(2)))
        ));
        assert!(r.open("c").unwrap().is_some());
        clean(&dir);
    }

    #[test]
    fn query_only_refuses_insert() {
        let dir = Fixture::newer("query-only").build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        let res = r.read(|conn| {
            let a = conn.execute("INSERT INTO tombstones VALUES ('a', 1)", []);
            let b = conn.execute_batch("DELETE FROM events");
            let c = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
            Ok((a.is_err(), b.is_err(), c))
        });
        let (a, b, _c) = res.unwrap().unwrap();
        assert!(a && b, "a write got through query_only");
        assert!(before == snap(&dir));
        clean(&dir);
    }

    #[test]
    fn path_with_space_and_hash_opens() {
        let src = Fixture::newer("odd-path-src").build();
        let dir = crate::scratch::temp_dir().join("hideout reader #5b 100%");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(src.join(DB_FILE), dir.join(DB_FILE)).unwrap();
        let before = snap(&dir);
        assert_eq!(Reader::new(&dir).list().unwrap().rows.len(), 3);
        assert!(before == snap(&dir));
        clean(&src);
        clean(&dir);
    }

    #[test]
    fn a_file_that_is_not_newer_reads_too_and_stays_unchanged() {
        let mut fx = Fixture::newer("not-newer");
        fx.version = SCHEMA_VERSION;
        fx.floor = Some(SCHEMA_VERSION);
        let dir = fx.build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        assert!(!r.access().unwrap().unwrap().newer);
        assert_eq!(all_calls(&r).len(), 7);
        assert!(before == snap(&dir));
        // And with the Store holding it open and writing (a live writer, a log with data).
        let live = scratch("not-newer-live");
        let s = Store::open(&live).unwrap();
        s.connection()
            .execute_batch("INSERT INTO conversations VALUES ('x', 'standard')")
            .unwrap();
        s.set_meta("x", "Live", None, None).unwrap();
        let rows = Reader::new(&live).list().unwrap().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].meta.title, "Live");
        drop(s);
        clean(&live);
        clean(&dir);
    }

    #[test]
    fn a_writer_holding_its_lock_does_not_stop_a_read() {
        let mut fx = Fixture::newer("writer-lock");
        fx.version = SCHEMA_VERSION;
        let dir = fx.build();
        let held = crate::import::hold_write_lock_for_tests(&dir).unwrap();
        let r = Reader::new(&dir);
        let ids: Vec<_> = r
            .list()
            .unwrap()
            .rows
            .into_iter()
            .map(|x| x.meta.id)
            .collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert!(r.open("a").unwrap().is_some());
        drop(held);
        clean(&dir);
    }

    #[test]
    fn huge_lists_and_pages_are_bounded() {
        let mut fx = Fixture::newer("huge");
        fx.main_sql = "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 2099)
                       INSERT INTO conversations SELECT 'k' || i, 'standard' FROM n;
                       WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 2099)
                       INSERT INTO conv_meta (conversation_id, title, folder, model, created_at, updated_at)
                           SELECT 'k' || i, 't', NULL, NULL, 1, 1000 + i FROM n;
                       INSERT INTO conversations VALUES ('big', 'standard');
                       WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 10000)
                       INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                           SELECT 'big', 'node', i, CASE WHEN i = 0 THEN NULL ELSE i - 1 END,
                                  'user', 'x' FROM n;";
        let dir = fx.build();
        let r = Reader::new(&dir);
        let list = r.list().unwrap();
        assert_eq!(list.rows.len(), MAX_LIST_ROWS);
        assert_eq!(list.left_out, 3 + 2100 - MAX_LIST_ROWS);
        // Newest change first, so the oldest are the ones left out.
        assert_eq!(list.rows[0].meta.id, "k2099");
        assert!(list.rows.iter().all(|x| x.meta.id.starts_with('k')));
        assert!(matches!(
            r.open("big"),
            Err(ReadError::Page(PageRefused::TooLarge))
        ));
        assert!(r.open("a").unwrap().is_some());
        clean(&dir);
    }

    #[test]
    fn a_row_that_does_not_read_as_our_types_is_left_out_and_counted() {
        let mut fx = Fixture::newer("badrow");
        fx.main_sql = "UPDATE conv_meta SET title = X'ff00fe' WHERE conversation_id = 'b'";
        let dir = fx.build();
        let r = Reader::new(&dir);
        let list = r.list().unwrap();
        let ids: Vec<_> = list.rows.iter().map(|x| x.meta.id.as_str()).collect();
        assert_eq!(ids, ["a", "c"]);
        assert_eq!(list.left_out, 1);
        clean(&dir);
    }

    #[test]
    fn no_database_is_empty_and_makes_nothing() {
        let dir = scratch("none");
        let r = Reader::new(&dir);
        assert!(r.list().unwrap().rows.is_empty());
        assert!(r.links().unwrap().is_empty());
        assert!(r.owed().unwrap().is_empty());
        assert!(r.open("a").unwrap().is_none());
        assert!(r.access().unwrap().is_none());
        assert!(!dir.exists(), "reading made a folder");
        // An empty file is no database yet either, and stays empty.
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(DB_FILE), b"").unwrap();
        assert!(r.list().unwrap().rows.is_empty());
        assert_eq!(names(&dir), [DB_FILE]);
        clean(&dir);
    }

    #[test]
    fn a_foreign_database_is_refused_and_unchanged() {
        let dir = scratch("foreign");
        fs::create_dir_all(&dir).unwrap();
        let c = Connection::open(dir.join(DB_FILE)).unwrap();
        c.execute_batch("CREATE TABLE other (v TEXT)").unwrap();
        drop(c);
        let before = snap(&dir);
        assert!(matches!(Reader::new(&dir).list(), Err(ReadError::Foreign)));
        assert!(before == snap(&dir));
        clean(&dir);
    }
}
