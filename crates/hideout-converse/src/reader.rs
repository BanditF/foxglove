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
//!   The log is looked at again right before the open and right after the read: if it is gone
//!   (the newer build closed cleanly and folded it in) the read goes back to the immutable path.
//!   One window cannot be closed: the log may vanish between that last look and SQLite's own
//!   open, and a `mode=ro` open then leaves an empty `-wal` and a new `-shm` (no message text, the
//!   main file untouched). A reader has no way to ask SQLite not to.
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
//! - A page comes back as a [`ReadOnlyConversation`], a type of its own: it cannot be handed to the
//!   [`crate::convo::Recorder`] (no append, no scope change), and what was not read (sent records,
//!   guard facts) is `None`, not "empty". The one exception is which sent turns were never
//!   confirmed (`unconfirmed_turns`): it tells a reply the file marks as ended from one it does not.
//!   It reads the sent records only as far as this build knows them: a delivery value this build
//!   doesn't parse, or a `record_version` above [`SENT_RECORD_VERSION`], makes it `None` (unknown).
//!   A newer build that changes what "confirmed" means must raise the read floor or one of these.
//!
//! A reader works on a file that is not newer too (so the layer above can use it for any state it
//! only holds for reading), but it must never be used to write: it has no way to.
//!
//! Errors carry no file path and no raw file text: the strings in them are a short class name, or
//! cut to [`TAME_CHARS`] printable characters.

use crate::convo::{Delivery, SentRecord, SENT_RECORD_VERSION};
use crate::graph::{Graph, Role};
use crate::guard::GuardLog;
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
/// Longest a file's own text may be when it is put in an error.
pub const TAME_CHARS: usize = 40;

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
    /// a rollback journal waits to be replayed. Nothing is shown; trying again later may work. The
    /// text is a short class, never a path.
    Unreadable(String),
    /// A table the list needs lacks a column this build names (or is missing). The whole file is
    /// refused. `found` and `floor` are what the file says about itself when that could be read
    /// (`found` above [`SCHEMA_VERSION`] means "saved by a newer Hideout").
    Shape {
        table: &'static str,
        column: &'static str,
        found: Option<i64>,
        floor: Option<i64>,
    },
    /// This one conversation can't be shown. Nothing else is affected.
    Page(PageRefused),
    /// A non-empty database that this layer did not create, or one with an empty version table.
    Foreign,
    /// SQLite's own message with any path taken out.
    Sqlite(String),
    Io(io::ErrorKind),
}

impl ReadError {
    /// The file was saved by a newer build than this one, as far as the error knows.
    pub fn saved_by_newer(&self) -> bool {
        match self {
            ReadError::Refused { .. } => true,
            ReadError::Shape { found, floor, .. } => {
                found.is_some_and(|v| v > SCHEMA_VERSION)
                    || floor.is_some_and(|f| f > SCHEMA_VERSION)
            }
            _ => false,
        }
    }
}

/// What the main file alone says when the usual read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainFile {
    /// The main file's version row (or read floor) is above this build's.
    Newer,
    /// The main file doesn't say so, and a log with data exists: unknown (the log may hold it).
    LogHeld,
    /// The main file doesn't say so and there is no log with data.
    Plain,
}

/// Why one conversation's page can't be shown. Text a file supplied is cut and printable only.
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

/// Text from the file, safe to put in an error: printable characters only, at most
/// [`TAME_CHARS`], and an ellipsis when cut.
fn tame(s: &str) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(TAME_CHARS)
        .collect();
    if s.chars().count() > TAME_CHARS {
        out.push('…');
    }
    out
}

/// SQLite's message with anything that looks like a path or a `file:` URI replaced.
fn scrub(msg: &str) -> String {
    msg.split_whitespace()
        .map(|w| {
            let bare = w.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';'));
            let b = bare.as_bytes();
            let drive = b.len() > 2
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && matches!(b[2], b'\\' | b'/');
            if bare.starts_with("file:")
                || drive
                || bare.starts_with("\\\\")
                || bare.starts_with('/')
            {
                "<path>"
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Refused { found, supported } => write!(
                f,
                "store schema {found} may not be read by this build ({supported})"
            ),
            ReadError::Unreadable(m) => write!(f, "store can't be read right now: {m}"),
            ReadError::Shape { table, column, .. } => {
                write!(f, "store table {table} has no column {column}")
            }
            ReadError::Page(p) => write!(f, "conversation can't be shown: {p:?}"),
            ReadError::Foreign => write!(f, "store file is a database this layer did not create"),
            ReadError::Sqlite(m) => write!(f, "store: {m}"),
            ReadError::Io(k) => write!(f, "store file: {k}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        ReadError::Io(e.kind())
    }
}

impl From<StoreError> for ReadError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Sqlite(e) => e.into(),
            StoreError::Io(e) => e.into(),
            StoreError::ForeignDatabase => ReadError::Foreign,
            _ => ReadError::Unreadable("the file could not be read".into()),
        }
    }
}

/// A code that says "not now, later may work": a lock, a held file, a log that can't be opened,
/// and what SQLite answers while another writer starts or recovers the log (protocol, a read-only
/// recovery or a log that can't be initialised yet). Corruption and "not a database" are not.
fn transient(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode as C;
    let Some(code) = e.sqlite_error_code() else {
        return false;
    };
    match code {
        C::DatabaseBusy | C::DatabaseLocked | C::CannotOpen | C::SystemIoFailure => true,
        C::FileLockingProtocolFailed => true,
        // SQLITE_READONLY_RECOVERY (264) and SQLITE_READONLY_CANTINIT (1288).
        C::ReadOnly => matches!(e.sqlite_error().map(|x| x.extended_code), Some(264 | 1288)),
        _ => false,
    }
}

/// Whether a failure to read through the store is the "not now" class (see [`transient`], or an
/// I/O wait), as opposed to a file that reads and is wrong.
pub fn lock_class(e: &StoreError) -> bool {
    match e {
        StoreError::Sqlite(e) => transient(e),
        StoreError::Io(e) => matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ),
        _ => false,
    }
}

impl From<rusqlite::Error> for ReadError {
    fn from(e: rusqlite::Error) -> Self {
        if transient(&e) {
            // Only the class is kept: the message names the file.
            return ReadError::Unreadable(format!("{:?}", e.sqlite_error_code()));
        }
        ReadError::Sqlite(scrub(&e.to_string()))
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
    /// The floor rule refuses it (a floor above ours, or a newer version with no floor).
    pub refused: bool,
    /// The first column the list needs that the file lacks, as (table, column).
    pub shape: Option<(&'static str, &'static str)>,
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

/// The copies' links: oldest first, at most [`MAX_LIST_ROWS`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadLinks {
    pub links: Vec<Link>,
    /// Live links not in `links`: over the cap, or with a value this build can't read.
    pub left_out: usize,
}

/// What [`Reader::snapshot`] read, in one transaction.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub list: ReadList,
    pub links: ReadLinks,
    pub owed: Vec<String>,
}

/// One conversation's page, read-only. It is not a [`crate::convo::Conversation`] and cannot
/// become one: nothing here can be appended to, re-scoped or sent from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyConversation {
    id: String,
    scope: ResolvedScope,
    graph: Graph,
    meta: Option<ConvMeta>,
    copy_of: Option<String>,
    unconfirmed: Option<Vec<u64>>,
}

impl ReadOnlyConversation {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn scope(&self) -> &ResolvedScope {
        &self.scope
    }
    /// The messages, in order.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }
    /// Title, folder, model pin and times, when the file has them.
    pub fn meta(&self) -> Option<&ConvMeta> {
        self.meta.as_ref()
    }
    /// The original this is a chat-only copy of.
    pub fn copy_of(&self) -> Option<&str> {
        self.copy_of.as_deref()
    }
    /// The user's messages that were sent but whose reply the file never marks as ended (no
    /// `provider_confirmed` delivery), sorted. This is the one fact read from the sent records,
    /// and only this: a message with no sent record at all is not in it (copied history, or a
    /// build that kept none). `None`: the sent tables or their columns are not there or can't be
    /// read, so nothing is known (never "all ended").
    pub fn unconfirmed_turns(&self) -> Option<&[u64]> {
        self.unconfirmed.as_deref()
    }
    /// Sent records are not read: always `None` ("not read", never "none were sent").
    pub fn sent(&self) -> Option<&[SentRecord]> {
        None
    }
    /// Guard facts are not read: always `None`.
    pub fn guards(&self) -> Option<&GuardLog> {
        None
    }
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

/// Where a test can act in the middle of a read (the file changing under it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
enum Hook {
    /// The immutable read is done; the stability check is next.
    AfterImmutableRead,
    /// The log was seen with data; its `mode=ro` open is next.
    BeforeLogOpen,
    /// The `mode=ro` read is done; the log is looked at again next.
    AfterLogRead,
}

#[cfg(test)]
type HookFn = Box<dyn FnMut(Hook)>;
#[cfg(test)]
thread_local! {
    static HOOK: std::cell::RefCell<Option<HookFn>> = const { std::cell::RefCell::new(None) };
}

fn hook(_at: Hook) {
    #[cfg(test)]
    HOOK.with(|h| {
        if let Some(f) = h.borrow_mut().as_mut() {
            f(_at)
        }
    });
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
        f: impl FnMut(&Connection) -> Result<T, ReadError>,
    ) -> Result<Option<T>, ReadError> {
        self.read_as(Check::List, f)
    }

    fn read_as<T>(
        &self,
        check: Check,
        mut f: impl FnMut(&Connection) -> Result<T, ReadError>,
    ) -> Result<Option<T>, ReadError> {
        let file = self.file.as_path();
        if file_len(file).unwrap_or(0) == 0 {
            return Ok(None);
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
        // A few rounds: the newer build may close (the log goes) or start writing (it appears)
        // while we look.
        for _ in 0..3 {
            // A rollback journal with data would have to be replayed; a reader can't, and what
            // the main file holds meanwhile may be half of a transaction.
            if has(&journal) {
                return Err(ReadError::Unreadable(
                    "an unfinished rollback journal".into(),
                ));
            }
            if !has(&wal) {
                for _ in 0..2 {
                    let before = stamp();
                    let conn = Connection::open_with_flags(sqlite_uri(file, "immutable=1"), flags)?;
                    let out = guarded(&conn, check, &mut f);
                    drop(conn);
                    hook(Hook::AfterImmutableRead);
                    // A writer may have started meanwhile: trust the read only if nothing moved.
                    if !has(&wal) && !has(&journal) && stamp() == before {
                        return out;
                    }
                    if has(&wal) {
                        break;
                    }
                }
                if !has(&wal) {
                    return Err(ReadError::Unreadable(
                        "the file is changing and has no log to read".into(),
                    ));
                }
            }
            // A log with data: read it, never immutable.
            hook(Hook::BeforeLogOpen);
            if !has(&wal) {
                // Gone since it was seen (a clean close): back to the immutable path, so SQLite
                // does not make an empty log and an index for nothing.
                continue;
            }
            let conn = Connection::open_with_flags(sqlite_uri(file, "mode=ro"), flags)?;
            conn.busy_timeout(BUSY_TIMEOUT)?;
            let out = guarded(&conn, check, &mut f);
            drop(conn);
            hook(Hook::AfterLogRead);
            if has(&wal) {
                return out;
            }
            // The log went while it was read: the main file now holds the whole truth; read again.
        }
        Err(ReadError::Unreadable("the file keeps changing".into()))
    }

    /// What the file says about its version and floor, and whether it may be read; `None` when
    /// there is no database. It does not fail on a missing column or on the floor rule: it reports
    /// them in the answer, so a caller can tell "saved by a newer Hideout" from "older file".
    pub fn access(&self) -> Result<Option<Access>, ReadError> {
        self.read_as(Check::Facts, |conn| {
            let (v, floor) = read_state(conn)?;
            let version = v.unwrap_or(0);
            let mut shape = None;
            for (table, cols) in LIST_COLUMNS {
                if let Some(column) = lacking(conn, table, cols)? {
                    shape = Some((table, column));
                    break;
                }
            }
            Ok(Access {
                version,
                read_floor: floor,
                newer: version > SCHEMA_VERSION,
                refused: refuses(version, floor),
                shape,
            })
        })
    }

    /// The list, the copies' links and the clean-ups owed, all from ONE read transaction: a
    /// conversation in the list is never also owed, and a link never names a copy that isn't
    /// there, because nothing can change between the three reads. `Ok(None)`: no database.
    pub fn snapshot(&self) -> Result<Option<Snapshot>, ReadError> {
        self.read(|conn| {
            Ok(Snapshot {
                list: list_in(conn)?,
                links: links_in(conn)?,
                owed: owed_in(conn)?,
            })
        })
    }

    /// What the main file's own version row says, read as it lies (`immutable=1`: no lock, no log,
    /// no file made; the log is NOT read). For a caller that could not read the file the usual
    /// way (a held log). A log with data beside a main file that doesn't say "newer" is
    /// [`MainFile::LogHeld`]: the version bump may be only in the log, so the file is not known
    /// to be broken. Any trouble reading the main file is "doesn't say newer".
    pub fn main_file_state(&self) -> MainFile {
        if self.main_file_newer() {
            MainFile::Newer
        } else if crate::store::file_len(&crate::store::sidecar(&self.file, "-wal")).unwrap_or(0)
            > 0
        {
            MainFile::LogHeld
        } else {
            MainFile::Plain
        }
    }

    fn main_file_newer(&self) -> bool {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if crate::store::file_len(&self.file).unwrap_or(0) == 0 {
            return false;
        }
        let uri = crate::store::sqlite_uri(&self.file, "immutable=1");
        let Ok(conn) = Connection::open_with_flags(uri, flags) else {
            return false;
        };
        let Ok(true) = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table'
                            AND name = 'schema_version')",
            [],
            |r| r.get::<_, bool>(0),
        ) else {
            return false;
        };
        read_state(&conn).is_ok_and(|(v, floor)| {
            v.unwrap_or(0) > SCHEMA_VERSION || floor.unwrap_or(0) > SCHEMA_VERSION
        })
    }

    /// The live conversations, newest change first. Tombstoned ones (also those the newer build
    /// still owes a clean-up, and those tombstoned only in the log) are not in it.
    pub fn list(&self) -> Result<ReadList, ReadError> {
        Ok(self.read(list_in)?.unwrap_or_default())
    }

    /// The copies made so far, as links (those whose copy was deleted are not in it). A link
    /// whose values don't read, or past the cap, is counted in `left_out`; a count too big for a
    /// `u32` is kept as `u32::MAX`.
    pub fn links(&self) -> Result<ReadLinks, ReadError> {
        Ok(self.read(links_in)?.unwrap_or_default())
    }

    /// The ids deleted (tombstoned) whose rows are still in the file: a clean-up the writing build
    /// still owes. Ids only; nothing is purged here. At most [`MAX_LIST_ROWS`], sorted.
    pub fn owed(&self) -> Result<Vec<String>, ReadError> {
        Ok(self.read(owed_in)?.unwrap_or_default())
    }

    /// One conversation's messages and scope, read-only, as a [`ReadOnlyConversation`] (a type that
    /// has no way into the Recorder). `Ok(None)` for an unknown or tombstoned id. A page with an
    /// event kind or a role this build doesn't know, out of order, or too large is refused whole.
    pub fn open(&self, id: &str) -> Result<Option<ReadOnlyConversation>, ReadError> {
        Ok(self.read(|conn| open_page(conn, id))?.flatten())
    }
}

fn list_in(conn: &Connection) -> Result<ReadList, ReadError> {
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
}

fn links_in(conn: &Connection) -> Result<ReadLinks, ReadError> {
    let total: i64 = conn.query_row(
        "SELECT count(*) FROM imports i WHERE NOT EXISTS
                 (SELECT 1 FROM tombstones t WHERE t.conversation_id = i.conversation_id)",
        [],
        |r| r.get(0),
    )?;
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
                gaps: u32::try_from(r.get::<_, i64>(3)?.max(0)).unwrap_or(u32::MAX),
            })
        })();
        if let Ok(l) = link {
            out.push(l);
        }
    }
    let left_out = usize::try_from(total)
        .unwrap_or(0)
        .saturating_sub(out.len());
    Ok(ReadLinks {
        links: out,
        left_out,
    })
}

fn owed_in(conn: &Connection) -> Result<Vec<String>, ReadError> {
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
}

/// How much of the file's own say is checked before a read runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    /// The floor rule and the list's columns.
    List,
    /// Only that the version table can be read.
    Facts,
}

/// The floor rule: a floor above ours, or a newer version with no floor, may not be read.
fn refuses(found: i64, floor: Option<i64>) -> bool {
    floor.is_some_and(|f| f > SCHEMA_VERSION) || (found > SCHEMA_VERSION && floor.is_none())
}

/// Runs `f` on `conn` inside one read transaction with `query_only` on, after the file's version,
/// floor and the list's columns are checked.
fn guarded<T>(
    conn: &Connection,
    check: Check,
    f: &mut impl FnMut(&Connection) -> Result<T, ReadError>,
) -> Result<Option<T>, ReadError> {
    conn.pragma_update(None, "query_only", "ON")?;
    conn.execute_batch("BEGIN")?;
    let out = checked(conn, check, f);
    let _ = conn.execute_batch("END");
    out
}

fn checked<T>(
    conn: &Connection,
    check: Check,
    f: &mut impl FnMut(&Connection) -> Result<T, ReadError>,
) -> Result<Option<T>, ReadError> {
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
    if let Some(column) = lacking(conn, "schema_version", &["id", "version"])? {
        return Err(ReadError::Shape {
            table: "schema_version",
            column,
            found: None,
            floor: None,
        });
    }
    let (found, floor) = read_state(conn)?;
    // A version table with no row is not an empty store: it is not what this layer makes.
    let Some(found) = found else {
        return Err(ReadError::Foreign);
    };
    if check == Check::List {
        if refuses(found, floor) {
            return Err(ReadError::Refused {
                found: found.max(floor.unwrap_or(0)),
                supported: SCHEMA_VERSION,
            });
        }
        for (table, cols) in LIST_COLUMNS {
            if let Some(column) = lacking(conn, table, cols)? {
                return Err(ReadError::Shape {
                    table,
                    column,
                    found: Some(found),
                    floor,
                });
            }
        }
    }
    f(conn).map(Some)
}

fn open_page(conn: &Connection, id: &str) -> Result<Option<ReadOnlyConversation>, ReadError> {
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
    // Counted before any body is loaded: a page over either cap is refused without reading it.
    let (count, bytes): (i64, i64) = conn.query_row(
        "SELECT count(*), COALESCE(SUM(length(CAST(body AS BLOB))), 0) FROM events
         WHERE conversation_id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if usize::try_from(count).map_or(true, |n| n > MAX_PAGE_NODES)
        || usize::try_from(bytes).map_or(true, |n| n > MAX_PAGE_BYTES)
    {
        return Err(ReadError::Page(PageRefused::TooLarge));
    }
    let mut stmt = conn.prepare(
        "SELECT kind, node_id, parent_id, role, body FROM events
         WHERE conversation_id = ?1 ORDER BY seq",
    )?;
    let mut rows = stmt.query([id])?;
    let mut graph = Graph::new();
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
            return Err(ReadError::Page(PageRefused::UnknownKind(tame(&kind))));
        }
        let Some(role) = Role::parse(&role) else {
            return Err(ReadError::Page(PageRefused::UnknownRole(tame(&role))));
        };
        if node < 0 || node as u64 != graph.next_id() {
            return Err(ReadError::Page(PageRefused::OutOfOrder(node)));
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
    // Title and copy link, when the file has them (the list's tables, already checked).
    let meta = conn
        .query_row(
            "SELECT conversation_id, title, folder, model, created_at, updated_at
             FROM conv_meta WHERE conversation_id = ?1",
            [id],
            |r| {
                Ok(ConvMeta {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    folder: r.get(2)?,
                    model: r.get(3)?,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten();
    let copy_of: Option<String> = conn
        .query_row(
            "SELECT legacy_id FROM imports WHERE conversation_id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let unconfirmed = unconfirmed_in(conn, id);
    Ok(Some(ReadOnlyConversation {
        id: id.to_string(),
        scope: ResolvedScope::from_stored(&raw),
        graph,
        meta,
        copy_of,
        unconfirmed,
    }))
}

/// The turns that were sent and never confirmed (see [`ReadOnlyConversation::unconfirmed_turns`]).
/// A missing table or column, or any read error, is `None`: unknown, never a guess.
fn unconfirmed_in(conn: &Connection, id: &str) -> Option<Vec<u64>> {
    for (table, cols) in [
        (
            "sent_turns",
            &["seq", "conversation_id", "turn_node", "record_version"][..],
        ),
        ("sent_delivery", &["sent_seq", "delivery"][..]),
    ] {
        if lacking(conn, table, cols).ok()?.is_some() {
            return None;
        }
    }
    // A layout or a delivery value this build doesn't know: nothing is known (the writer's own
    // load refuses such a row as corrupt), never "unconfirmed".
    let mut rows = conn
        .prepare(
            "SELECT t.record_version, d.delivery FROM sent_turns t
             LEFT JOIN sent_delivery d ON d.sent_seq = t.seq
             WHERE t.conversation_id = ?1",
        )
        .ok()?;
    let seen = rows
        .query_map([id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .ok()?;
    for row in seen {
        let (version, delivery) = row.ok()?;
        if version > SENT_RECORD_VERSION || delivery.is_some_and(|d| Delivery::parse(&d).is_none())
        {
            return None;
        }
    }
    let mut stmt = conn
        .prepare(
            "SELECT t.turn_node FROM sent_turns t
             WHERE t.conversation_id = ?1
               AND NOT EXISTS (SELECT 1 FROM sent_delivery d
                               WHERE d.sent_seq = t.seq AND d.delivery = 'provider_confirmed')
             ORDER BY t.turn_node",
        )
        .ok()?;
    let rows = stmt.query_map([id], |r| r.get::<_, i64>(0)).ok()?;
    let mut out = Vec::new();
    for r in rows {
        out.push(u64::try_from(r.ok()?).ok()?);
    }
    Some(out)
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
                .links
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

    /// What the main file alone says when the usual read failed: a newer row is "newer"; a log
    /// with data beside a main file that doesn't say so is "log held" (the bump may be only in the
    /// log, which `immutable=1` doesn't read); anything else is plain. No byte changes, no file.
    /// Codes SQLite answers while a newer writer starts or recovers its log are "not now" (the
    /// old list stays, the page says it can't be read now); corruption is not.
    #[test]
    fn transient_codes_are_unreadable_now_and_corruption_is_not() {
        let err = |code, ext| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error {
                    code,
                    extended_code: ext,
                },
                None,
            )
        };
        use rusqlite::ErrorCode as C;
        for (c, x) in [
            (C::DatabaseBusy, 5),
            (C::DatabaseLocked, 6),
            (C::CannotOpen, 14),
            (C::SystemIoFailure, 10),
            (C::FileLockingProtocolFailed, 15),
            (C::ReadOnly, 264),
            (C::ReadOnly, 1288),
        ] {
            let e: ReadError = err(c, x).into();
            assert!(matches!(e, ReadError::Unreadable(_)), "{c:?}/{x}: {e:?}");
            assert!(lock_class(&StoreError::Sqlite(err(c, x))));
        }
        for (c, x) in [
            (C::DatabaseCorrupt, 11),
            (C::NotADatabase, 26),
            (C::ReadOnly, 8),
        ] {
            let e: ReadError = err(c, x).into();
            assert!(matches!(e, ReadError::Sqlite(_)), "{c:?}/{x}: {e:?}");
            assert!(!lock_class(&StoreError::Sqlite(err(c, x))));
        }
        assert!(lock_class(&StoreError::Io(io::ErrorKind::TimedOut.into())));
        assert!(!lock_class(&StoreError::Io(io::ErrorKind::NotFound.into())));
        assert!(!lock_class(&StoreError::ForeignDatabase));
    }

    #[test]
    fn main_file_state_tells_newer_from_log_held_from_plain() {
        // Newer in the main file itself.
        let dir = Fixture::newer("mfs-newer").build();
        let before = snap(&dir);
        assert_eq!(Reader::new(&dir).main_file_state(), MainFile::Newer);
        assert!(before == snap(&dir));
        clean(&dir);

        // The bump lives only in the log: the main file reads as ours, the log has data.
        let mut fx = Fixture::newer("mfs-log");
        fx.version = SCHEMA_VERSION;
        fx.floor = Some(SCHEMA_VERSION);
        fx.hot_sql = "UPDATE schema_version SET version = version + 1";
        let dir = fx.build();
        assert!(file_len(&sidecar(&dir.join(DB_FILE), "-wal")).unwrap_or(0) > 0);
        let before = snap(&dir);
        assert_eq!(Reader::new(&dir).main_file_state(), MainFile::LogHeld);
        assert!(before == snap(&dir), "nothing written, nothing made");
        clean(&dir);

        // Ours, no log: plain (a read that fails here is broken, not held).
        let mut fx = Fixture::newer("mfs-plain");
        fx.version = SCHEMA_VERSION;
        let dir = fx.build();
        let before = snap(&dir);
        assert_eq!(Reader::new(&dir).main_file_state(), MainFile::Plain);
        assert!(before == snap(&dir));
        clean(&dir);

        // Not a database at all, no log: plain.
        let dir = scratch("mfs-junk");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(DB_FILE), b"this is not a database file at all").unwrap();
        assert_eq!(Reader::new(&dir).main_file_state(), MainFile::Plain);
        clean(&dir);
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
                newer: true,
                refused: false,
                shape: None,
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
        assert!(convo.sent().is_none() && convo.guards().is_none());
        assert_eq!(convo.meta().unwrap().title, "Alpha");
        let nodes = convo.graph().nodes();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].role, Role::User);
        assert!(nodes[0].text.contains(MARKER));
        assert_eq!(nodes[1].parent, Some(0));
        let links = r.links().unwrap();
        assert_eq!(links.left_out, 0);
        assert_eq!(
            links.links,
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
    fn unconfirmed_turns_are_read_and_nothing_is_written() {
        let mut fx = Fixture::newer("unconfirmed");
        fx.main_sql = "INSERT INTO sent_turns (seq, conversation_id, turn_node, record_version)
                 VALUES (1, 'a', 0, 1), (2, 'b', 0, 1);
             INSERT INTO sent_delivery (sent_seq, delivery) VALUES
                 (1, 'hub_sent'), (2, 'hub_sent'), (2, 'provider_confirmed');";
        let dir = fx.build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        // a: sent, never confirmed; b: confirmed; c: no sent record at all (not listed).
        assert_eq!(
            r.open("a").unwrap().unwrap().unconfirmed_turns(),
            Some(&[0][..])
        );
        assert_eq!(
            r.open("b").unwrap().unwrap().unconfirmed_turns(),
            Some(&[][..])
        );
        assert_eq!(
            r.open("c").unwrap().unwrap().unconfirmed_turns(),
            Some(&[][..])
        );
        // Still nothing else of the sent records is read.
        assert!(r.open("a").unwrap().unwrap().sent().is_none());
        assert_eq!(before, snap(&dir), "no byte, no time, no file");
        clean(&dir);
    }

    #[test]
    fn unconfirmed_turns_are_unknown_for_a_delivery_or_record_version_this_build_does_not_know() {
        for (name, sql) in [
            (
                "unconfirmed-delivery",
                "INSERT INTO sent_turns (seq, conversation_id, turn_node, record_version)
                     VALUES (1, 'a', 0, 1);
                 INSERT INTO sent_delivery (sent_seq, delivery) VALUES (1, 'finished');",
            ),
            (
                "unconfirmed-version",
                "INSERT INTO sent_turns (seq, conversation_id, turn_node, record_version)
                     VALUES (1, 'a', 0, 2);
                 INSERT INTO sent_delivery (sent_seq, delivery) VALUES (1, 'hub_sent');",
            ),
        ] {
            let mut fx = Fixture::newer(name);
            fx.main_sql = sql;
            let dir = fx.build();
            let page = Reader::new(&dir).open("a").unwrap().unwrap();
            assert_eq!(page.unconfirmed_turns(), None, "{name}");
            clean(&dir);
        }
    }

    #[test]
    fn unconfirmed_turns_are_unknown_when_the_sent_tables_are_not_readable() {
        let mut fx = Fixture::newer("unconfirmed-missing");
        fx.main_sql = "DROP TABLE sent_delivery;";
        let dir = fx.build();
        let page = Reader::new(&dir).open("a").unwrap().unwrap();
        assert_eq!(page.unconfirmed_turns(), None, "unknown, never all ended");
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
    fn one_snapshot_is_the_list_the_links_and_the_owed_together() {
        let mut fx = Fixture::newer("snapshot");
        fx.main_sql = "INSERT INTO tombstones (conversation_id, at) VALUES ('a', 5);";
        let dir = fx.build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        let s = r.snapshot().unwrap().unwrap();
        assert_eq!(s.list, r.list().unwrap());
        assert_eq!(s.links, r.links().unwrap());
        assert_eq!(s.owed, r.owed().unwrap());
        // What is owed is not in the list.
        for id in &s.owed {
            assert!(s.list.rows.iter().all(|x| &x.meta.id != id), "{id}");
        }
        assert!(before == snap(&dir));
        let none = scratch("snapshot-none");
        assert!(Reader::new(&none).snapshot().unwrap().is_none());
        assert!(!none.exists());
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
        assert!(
            r.links().unwrap().links.is_empty(),
            "a deleted copy has no link"
        );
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
                        column: "title",
                        ..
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
                column: "legacy_id",
                ..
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
        assert!(r.links().unwrap().links.is_empty());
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

    struct HookGuard;
    impl Drop for HookGuard {
        fn drop(&mut self) {
            HOOK.with(|h| *h.borrow_mut() = None);
        }
    }
    fn set_hook(f: impl FnMut(Hook) + 'static) -> HookGuard {
        HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
        HookGuard
    }

    fn hot_fixture(name: &'static str) -> PathBuf {
        let mut fx = Fixture::newer(name);
        fx.hot_sql = "INSERT INTO conversations VALUES ('later', 'standard');
             INSERT INTO conv_meta VALUES ('later', 'Later', NULL, NULL, 40, 400, 'blue');";
        fx.build()
    }

    fn ids(r: &Reader) -> Vec<String> {
        r.list()
            .unwrap()
            .rows
            .into_iter()
            .map(|x| x.meta.id)
            .collect()
    }

    #[test]
    fn log_gone_before_its_open_goes_back_to_immutable_and_makes_nothing() {
        let dir = hot_fixture("log-gone-before");
        let (wal, shm) = (
            dir.join(format!("{DB_FILE}-wal")),
            dir.join(format!("{DB_FILE}-shm")),
        );
        let main_before = fs::read(dir.join(DB_FILE)).unwrap();
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let c2 = calls.clone();
        let _g = set_hook(move |h| {
            if h == Hook::BeforeLogOpen {
                c2.set(c2.get() + 1);
                // The newer build closed cleanly right now: its log is folded in and removed.
                let _ = fs::remove_file(&wal);
                let _ = fs::remove_file(&shm);
            }
        });
        let got = ids(&Reader::new(&dir));
        assert_eq!(calls.get(), 1);
        assert_eq!(got, ["a", "b", "c"], "read from the main file alone");
        assert_eq!(
            names(&dir),
            [DB_FILE],
            "no empty log and no index were made"
        );
        assert!(main_before == fs::read(dir.join(DB_FILE)).unwrap());
        clean(&dir);
    }

    #[test]
    fn log_gone_after_its_read_reads_again_from_the_main_file() {
        let dir = hot_fixture("log-gone-after");
        let (wal, shm) = (
            dir.join(format!("{DB_FILE}-wal")),
            dir.join(format!("{DB_FILE}-shm")),
        );
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let s2 = seen.clone();
        let _g = set_hook(move |h| {
            s2.borrow_mut().push(h);
            if h == Hook::AfterLogRead {
                let _ = fs::remove_file(&wal);
                let _ = fs::remove_file(&shm);
            }
        });
        let got = ids(&Reader::new(&dir));
        assert_eq!(got, ["a", "b", "c"]);
        assert_eq!(
            *seen.borrow(),
            [
                Hook::BeforeLogOpen,
                Hook::AfterLogRead,
                Hook::AfterImmutableRead
            ]
        );
        assert_eq!(names(&dir), [DB_FILE]);
        clean(&dir);
    }

    #[test]
    fn log_appearing_during_the_immutable_read_is_read_as_a_log() {
        let dir = hot_fixture("log-appears");
        let (wal, shm) = (
            dir.join(format!("{DB_FILE}-wal")),
            dir.join(format!("{DB_FILE}-shm")),
        );
        let wal_bytes = fs::read(&wal).unwrap();
        fs::remove_file(&wal).unwrap();
        fs::remove_file(&shm).unwrap();
        assert_eq!(names(&dir), [DB_FILE]);
        let main_before = fs::read(dir.join(DB_FILE)).unwrap();
        let (wal2, bytes2) = (wal.clone(), wal_bytes.clone());
        let once = std::cell::Cell::new(true);
        let _g = set_hook(move |h| {
            if h == Hook::AfterImmutableRead && once.replace(false) {
                // The newer build opened and wrote while the immutable read was going on.
                fs::write(&wal2, &bytes2).unwrap();
            }
        });
        let got = ids(&Reader::new(&dir));
        assert_eq!(
            got,
            ["later", "a", "b", "c"],
            "the immutable read was thrown away"
        );
        assert!(main_before == fs::read(dir.join(DB_FILE)).unwrap());
        assert!(wal_bytes == fs::read(&wal).unwrap());
        clean(&dir);
    }

    #[test]
    fn a_main_file_that_moves_once_is_read_again() {
        let dir = Fixture::newer("moves-once").build();
        let file = dir.join(DB_FILE);
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let c2 = calls.clone();
        let f2 = file.clone();
        let _g = set_hook(move |h| {
            if h == Hook::AfterImmutableRead {
                c2.set(c2.get() + 1);
                if c2.get() == 1 {
                    let f = fs::OpenOptions::new().write(true).open(&f2).unwrap();
                    f.set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
                        .unwrap();
                }
            }
        });
        assert_eq!(ids(&Reader::new(&dir)), ["a", "b", "c"]);
        assert_eq!(calls.get(), 2, "one read thrown away, one kept");
        clean(&dir);
    }

    #[test]
    fn a_main_file_that_keeps_moving_with_no_log_is_unreadable_now() {
        let dir = Fixture::newer("moves-always").build();
        let file = dir.join(DB_FILE);
        let n = std::cell::Cell::new(1u64);
        let _g = set_hook(move |h| {
            if h == Hook::AfterImmutableRead {
                n.set(n.get() + 1);
                let f = fs::OpenOptions::new().write(true).open(&file).unwrap();
                f.set_modified(SystemTime::now() + std::time::Duration::from_secs(n.get() * 7))
                    .unwrap();
            }
        });
        let r = Reader::new(&dir);
        assert!(matches!(r.list(), Err(ReadError::Unreadable(_))));
        assert!(matches!(r.open("a"), Err(ReadError::Unreadable(_))));
        assert_eq!(names(&dir), [DB_FILE], "nothing was made while giving up");
        clean(&dir);
    }

    #[test]
    fn a_stale_zero_byte_log_reads_immutable_and_changes_nothing() {
        let dir = Fixture::newer("stale-wal").build();
        fs::write(dir.join(format!("{DB_FILE}-wal")), b"").unwrap();
        let before = snap(&dir);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let s2 = seen.clone();
        let _g = set_hook(move |h| s2.borrow_mut().push(h));
        assert_eq!(all_calls(&Reader::new(&dir)).len(), 7);
        assert!(!seen.borrow().contains(&Hook::BeforeLogOpen), "no log open");
        assert!(before == snap(&dir), "no -shm, no byte, no mtime");
        clean(&dir);
    }

    #[test]
    fn the_pragma_alone_stops_a_write() {
        // A read-write connection, so only `query_only` stands between the SQL and the file.
        let dir = Fixture::newer("pragma").build();
        let file = dir.join(DB_FILE);
        let conn = Connection::open(&file).unwrap();
        let out = guarded(&conn, Check::List, &mut |c: &Connection| {
            let pragma: i64 = c.query_row("PRAGMA query_only", [], |r| r.get(0))?;
            let wrote = c.execute("INSERT INTO tombstones VALUES ('a', 1)", []);
            Ok((pragma, wrote.is_err()))
        })
        .unwrap()
        .unwrap();
        assert_eq!(out, (1, true));
        drop(conn);
        // Control: without the pragma that same insert is accepted.
        let conn = Connection::open(&file).unwrap();
        conn.execute("INSERT INTO tombstones VALUES ('a', 1)", [])
            .unwrap();
        drop(conn);
        clean(&dir);
    }

    #[test]
    fn a_read_runs_with_the_pragma_on_and_cannot_write() {
        let dir = Fixture::newer("query-only").build();
        let before = snap(&dir);
        let r = Reader::new(&dir);
        let res = r.read(|conn| {
            let pragma: i64 = conn.query_row("PRAGMA query_only", [], |r| r.get(0))?;
            let a = conn.execute("INSERT INTO tombstones VALUES ('a', 1)", []);
            let b = conn.execute_batch("DELETE FROM events");
            Ok((pragma, a.is_err(), b.is_err()))
        });
        assert_eq!(res.unwrap().unwrap(), (1, true, true));
        assert!(before == snap(&dir));
        clean(&dir);
    }

    #[test]
    fn errors_hold_no_path_and_no_raw_file_text() {
        // The scrubbers.
        let s = scrub("unable to open file:///C:/Users/x/a b/conversations.sqlite3 at C:\\Users\\x\\f and /home/x/y");
        assert!(
            !s.contains("Users") && !s.contains("file:") && !s.contains("/home"),
            "{s}"
        );
        assert!(s.starts_with("unable to open"));
        let t = tame(&format!("a\nb\u{7}{}", "x".repeat(200)));
        assert!(t.chars().count() <= TAME_CHARS + 1 && !t.contains('\n') && !t.contains('\u{7}'));
        assert_eq!(tame("node"), "node");
        // A page with a long kind and role holding control characters: cut, printable, no tail.
        let mut fx = Fixture::newer("tame");
        fx.main_sql = "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
            VALUES ('a', replace(hex(zeroblob(30)), '0', 'k') || char(10) || char(7) || 'zz-tail-marker', 2, 1, 'user', 'x');
            INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
            VALUES ('b', 'node', 2, 1, replace(hex(zeroblob(30)), '0', 'r') || char(10) || 'zz-tail-marker', 'x');";
        let dir = fx.build();
        let r = Reader::new(&dir);
        for id in ["a", "b"] {
            let e = r.open(id).unwrap_err();
            let (d, g) = (e.to_string(), format!("{e:?}"));
            for text in [&d, &g] {
                assert!(!text.contains("zz-tail-marker"), "{text}");
                assert!(!text.contains('\n') && !text.contains('\u{7}'), "{text}");
                assert!(text.len() < 200, "{text}");
            }
        }
        clean(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn an_unreadable_log_error_names_no_path() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut fx = Fixture::newer("wal-held-text");
        fx.hot_sql = "UPDATE conv_meta SET title = 'Alpha 2' WHERE conversation_id = 'a'";
        let dir = fx.build();
        let _ = fs::remove_file(dir.join(format!("{DB_FILE}-shm")));
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join(format!("{DB_FILE}-wal")))
            .unwrap();
        let e = Reader::new(&dir).list().unwrap_err();
        let (d, g) = (e.to_string(), format!("{e:?}"));
        let folder = dir.to_string_lossy().into_owned();
        for text in [&d, &g] {
            assert!(matches!(e, ReadError::Unreadable(_)));
            assert!(!text.contains("file:") && !text.contains(&folder), "{text}");
            assert!(!text.contains("Users") && !text.contains(DB_FILE), "{text}");
        }
        drop(_held);
        clean(&dir);
    }

    #[test]
    fn a_body_over_the_byte_cap_is_refused_without_loading_it() {
        // One message of 68 million bytes: far under the row cap, over the byte cap.
        let mut fx = Fixture::newer("bytes");
        fx.main_sql = "INSERT INTO conversations VALUES ('fat', 'standard');
            INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                VALUES ('fat', 'node', 0, NULL, 'user', hex(zeroblob(34000000)));";
        let dir = fx.build();
        let r = Reader::new(&dir);
        assert!(matches!(
            r.open("fat"),
            Err(ReadError::Page(PageRefused::TooLarge))
        ));
        assert!(r.open("a").unwrap().is_some());
        clean(&dir);
    }

    #[test]
    fn a_shape_error_still_says_which_version_saved_the_file() {
        let mut fx = Fixture::newer("shape-newer");
        fx.main_sql = "ALTER TABLE conv_meta DROP COLUMN title";
        let dir = fx.build();
        let r = Reader::new(&dir);
        let e = r.list().unwrap_err();
        assert!(e.saved_by_newer(), "{e:?}");
        assert!(matches!(
            e,
            ReadError::Shape { found: Some(v), floor: Some(f), .. }
                if v == SCHEMA_VERSION + 1 && f == SCHEMA_VERSION
        ));
        let a = r.access().unwrap().unwrap();
        assert!(a.newer && !a.refused);
        assert_eq!(a.version, SCHEMA_VERSION + 1);
        assert_eq!(a.shape, Some(("conv_meta", "title")));
        clean(&dir);
        // The same hole in a file of our own version is not "newer".
        let mut fx = Fixture::newer("shape-ours");
        fx.version = SCHEMA_VERSION;
        fx.main_sql = "ALTER TABLE conv_meta DROP COLUMN title";
        let dir = fx.build();
        let r = Reader::new(&dir);
        assert!(!r.list().unwrap_err().saved_by_newer());
        let a = r.access().unwrap().unwrap();
        assert!(!a.newer && a.shape.is_some());
        clean(&dir);
    }

    #[test]
    fn access_reports_a_refused_floor_without_failing() {
        let mut fx = Fixture::newer("access-refused");
        fx.floor = Some(SCHEMA_VERSION + 4);
        let dir = fx.build();
        let a = Reader::new(&dir).access().unwrap().unwrap();
        assert!(a.newer && a.refused);
        assert_eq!(a.read_floor, Some(SCHEMA_VERSION + 4));
        clean(&dir);
    }

    #[test]
    fn an_empty_version_table_is_not_an_empty_store() {
        let mut fx = Fixture::newer("empty-version");
        fx.main_sql = "DELETE FROM schema_version";
        let dir = fx.build();
        let r = Reader::new(&dir);
        assert!(matches!(r.list(), Err(ReadError::Foreign)));
        assert!(matches!(r.open("a"), Err(ReadError::Foreign)));
        assert!(matches!(r.access(), Err(ReadError::Foreign)));
        clean(&dir);
    }

    #[test]
    fn links_saturate_gaps_and_count_what_they_leave_out() {
        let mut fx = Fixture::newer("links");
        fx.main_sql =
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 2099)
                INSERT INTO conversations SELECT 'q' || i, 'standard' FROM n;
            WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 2098)
                INSERT INTO imports SELECT 'l' || i, 'q' || i, 100 + i, 0 FROM n;
            INSERT INTO imports VALUES ('huge', 'q2099', 60, 5000000000);
            INSERT INTO conversations VALUES ('q2100', 'standard');
            INSERT INTO imports VALUES (X'ff00', 'q2100', 70, 1);";
        let dir = fx.build();
        let got = Reader::new(&dir).links().unwrap();
        // 'c' + 2099 + 'huge' + the blob one = 2102 live links.
        assert_eq!(got.links.len() + got.left_out, 2102);
        assert!(got.left_out >= 102, "{}", got.left_out);
        assert!(got.links.len() <= MAX_LIST_ROWS);
        let huge = got.links.iter().find(|l| l.legacy_id == "huge").unwrap();
        assert_eq!(huge.gaps, u32::MAX, "kept, not wrapped");
        assert!(got
            .links
            .iter()
            .all(|l| l.legacy_id != "l2098" || l.gaps == 0));
        clean(&dir);
    }

    #[test]
    fn a_read_only_page_has_no_way_into_the_recorder() {
        // `ReadOnlyConversation` is not `Conversation` (no From/Into, no Recorder entry takes it):
        // this only compiles while the two stay different types.
        fn is_not_a_conversation<T: 'static>() -> bool {
            std::any::TypeId::of::<T>() != std::any::TypeId::of::<crate::convo::Conversation>()
        }
        assert!(is_not_a_conversation::<ReadOnlyConversation>());
        let dir = Fixture::newer("page-type").build();
        let page = Reader::new(&dir).open("a").unwrap().unwrap();
        assert!(page.sent().is_none() && page.guards().is_none(), "not read");
        assert_eq!(page.meta().unwrap().title, "Alpha");
        assert_eq!(page.copy_of(), None);
        let copy = Reader::new(&dir).open("c").unwrap().unwrap();
        assert_eq!(copy.copy_of(), Some("old-1"));
        clean(&dir);
    }
}
