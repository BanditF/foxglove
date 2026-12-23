//! Copying a whole conversation in (L3e of #2123): the legacy Workbench's conversation, read by the
//! caller, becomes one new conversation on the layer. Nothing here reads a legacy file or knows
//! what a legacy conversation is: the caller hands over the finished nodes, sent records and guard
//! facts, and this writes them.
//!
//! - **One transaction.** The conversation, its nodes, sent records, guard facts, title and the
//!   link to the original are written together. A crash or a refused row before the commit leaves
//!   nothing, so there is never a half copy that looks complete, and running it again is simply
//!   the same attempt.
//! - **Once per original.** The link has the original's id as its key, so a second copy of the
//!   same original is never made: the answer is the first one's id.
//! - **Inert.** Steps, notes and gaps arrive as `Role::Tool` nodes (text, tagged by [`Kind`]); a
//!   request is never built from a tool node, and a guard fact names a step, it does not run it.
//! - **Scope.** Only a scope that is kept (Standard, History only); an import never creates a
//!   Private or unreadable conversation, and never runs while the capture switch is off.

use crate::convo::{Conversation, Delivery, Recorder, SentRecord, SENT_RECORD_VERSION};
use crate::graph::{Graph, NodeId, Role};
use crate::guard::{GuardLog, Imported as GuardCounts, Record};
use crate::scope::{ResolvedScope, Scope};
use crate::store::{Store, StoreError, DB_FILE};
use rusqlite::params;
use std::path::Path;

/// What a copied `Role::Tool` node is. The text of a tool node is `{tag}\n{text}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A step of the original, as one line of text.
    Step,
    /// A step that was running when Hideout closed, as one line of text (as known when copied).
    OpenStep,
    /// The note a message started with.
    Note,
    /// The user's answer to a card.
    Answer,
    /// The line that says Hideout closed during the reply.
    Closed,
    /// A part of the original that could not be read.
    Gap,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Step => "step",
            Kind::OpenStep => "open-step",
            Kind::Note => "note",
            Kind::Answer => "answer",
            Kind::Closed => "closed",
            Kind::Gap => "gap",
        }
    }

    pub fn parse(tag: &str) -> Option<Kind> {
        Some(match tag {
            "step" => Kind::Step,
            "open-step" => Kind::OpenStep,
            "note" => Kind::Note,
            "answer" => Kind::Answer,
            "closed" => Kind::Closed,
            "gap" => Kind::Gap,
            _ => return None,
        })
    }

    /// The body of a tool node of this kind.
    pub fn body(self, text: &str) -> String {
        format!("{}\n{text}", self.tag())
    }
}

/// Reads a tool node's body: its kind and text. An unknown tag reads as a plain step line, so a
/// node written by a later build still shows its words.
pub fn read_tool(body: &str) -> (Kind, &str) {
    match body.split_once('\n') {
        Some((tag, text)) => match Kind::parse(tag) {
            Some(k) => (k, text),
            None => (Kind::Step, body),
        },
        None => (Kind::Step, body),
    }
}

/// One node to write. Its id is its position in [`Import::nodes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNode {
    pub parent: Option<NodeId>,
    pub role: Role,
    pub text: String,
}

/// What one turn sent: node ids of the same import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSent {
    pub turn: NodeId,
    pub refs: Vec<NodeId>,
    pub delivery: Delivery,
}

/// A conversation to copy in.
#[derive(Debug, Clone)]
pub struct Import {
    /// The original's id: the link's key.
    pub legacy_id: String,
    /// The copy's new id.
    pub id: String,
    pub scope: Scope,
    pub title: String,
    pub folder: Option<String>,
    /// The conversation's model pin text (the caller's own format).
    pub model: Option<String>,
    pub nodes: Vec<NewNode>,
    pub sent: Vec<NewSent>,
    /// Guard facts in the contract's order (opens, clears, unasked and stops, mode back).
    pub guards: Vec<Record>,
    /// How many parts of the original could not be read (each is marked in `nodes`).
    pub gaps: u32,
}

/// What an import did.
#[derive(Debug)]
pub enum Imported {
    /// Written now: the conversation as rebuilt, and how its guard facts counted.
    New(Box<Conversation>, GuardCounts),
    /// The original was copied before: that copy's id. Nothing was written.
    Already(String),
    /// The caller's `go` said no right before the commit: the transaction was rolled back and
    /// nothing was written.
    Cancelled,
}

/// The link from an original to its copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub legacy_id: String,
    pub conversation_id: String,
    /// When it was copied, unix seconds.
    pub at: i64,
    pub gaps: u32,
}

impl Recorder {
    /// Writes `req` as a new conversation, once per original. Refused (nothing written) when the
    /// capture switch is off, the scope is not a kept one, the id was deleted, or a node, sent
    /// record or guard fact points at a node that is not in the import.
    pub fn import_conversation(&mut self, req: Import) -> Result<Imported, StoreError> {
        self.import_conversation_if(req, &|| true)
    }

    /// As [`Recorder::import_conversation`], with a last word: `go` is asked inside the
    /// transaction, right before the commit, and on `false` the transaction is rolled back
    /// (`Imported::Cancelled`, nothing written). It is also asked before the database is opened.
    pub fn import_conversation_if(
        &mut self,
        req: Import,
        go: &dyn Fn() -> bool,
    ) -> Result<Imported, StoreError> {
        if !go() {
            return Ok(Imported::Cancelled);
        }
        if !self.capture_enabled() {
            return Err(StoreError::ScopeBlocked("capture is off".into()));
        }
        if !req.scope.captures() {
            return Err(StoreError::ScopeBlocked(
                "only a kept scope can be imported".into(),
            ));
        }
        // Built in memory first: a bad plan is refused before the database is touched.
        let mut graph = Graph::new();
        for n in &req.nodes {
            graph.push(n.parent, n.role, n.text.clone())?;
        }
        let mut sent = Vec::new();
        for s in &req.sent {
            for n in s.refs.iter().copied().chain([s.turn]) {
                if graph.get(n).is_none() {
                    return Err(crate::graph::GraphError::UnknownNode(n).into());
                }
            }
            sent.push(SentRecord {
                version: SENT_RECORD_VERSION,
                turn: s.turn,
                refs: s.refs.clone(),
                delivery: s.delivery,
            });
        }
        let (fresh, counts) = GuardLog::new().import(req.guards.clone());
        let mut guards = GuardLog::new();
        guards.import(fresh.clone());
        self.open_store()?;
        let store = self.store_ref();
        let tx = store.immediate_tx()?;
        // Inside the transaction: a delete that commits first is seen, and one that comes after
        // waits for this to end. (Checked outside it, a mark landing between the check and the
        // write would only show as a failed insert.)
        if store.is_tombstoned(&req.id)? {
            return Err(StoreError::Tombstoned(req.id.clone()));
        }
        let have: Option<String> = rusqlite::OptionalExtension::optional(tx.query_row(
            "SELECT conversation_id FROM imports WHERE legacy_id = ?1",
            [&req.legacy_id],
            |r| r.get(0),
        ))?;
        if let Some(id) = have {
            return Ok(Imported::Already(id));
        }
        tx.execute(
            "INSERT INTO conversations (id, scope) VALUES (?1, ?2)",
            params![req.id, req.scope.as_str()],
        )?;
        for (i, n) in req.nodes.iter().enumerate() {
            tx.execute(
                "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES (?1, 'node', ?2, ?3, ?4, ?5)",
                params![
                    req.id,
                    i as i64,
                    n.parent.map(|p| p as i64),
                    n.role.as_str(),
                    n.text
                ],
            )?;
        }
        for s in &req.sent {
            tx.execute(
                "INSERT INTO sent_turns (conversation_id, turn_node, record_version)
                 VALUES (?1, ?2, ?3)",
                params![req.id, s.turn as i64, SENT_RECORD_VERSION],
            )?;
            let seq = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO sent_delivery (sent_seq, delivery) VALUES (?1, ?2)",
                params![seq, Delivery::HubSent.as_str()],
            )?;
            if s.delivery > Delivery::HubSent {
                tx.execute(
                    "INSERT INTO sent_delivery (sent_seq, delivery) VALUES (?1, ?2)",
                    params![seq, s.delivery.as_str()],
                )?;
            }
            for (pos, n) in s.refs.iter().enumerate() {
                tx.execute(
                    "INSERT INTO sent_refs (sent_seq, conversation_id, position, node_id)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![seq, req.id, pos as i64, *n as i64],
                )?;
            }
        }
        for r in &fresh {
            Recorder::insert_guard(&tx, &req.id, r)?;
        }
        tx.execute(
            "INSERT INTO conv_meta (conversation_id, title, folder, model, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, CAST(strftime('%s', 'now') AS INTEGER),
                     CAST(strftime('%s', 'now') AS INTEGER))",
            params![req.id, req.title, req.folder, req.model],
        )?;
        tx.execute(
            "INSERT INTO imports (legacy_id, conversation_id, at, gaps)
             VALUES (?1, ?2, CAST(strftime('%s', 'now') AS INTEGER), ?3)",
            params![req.legacy_id, req.id, req.gaps],
        )?;
        if !go() {
            // Dropped, not committed: rolled back.
            return Ok(Imported::Cancelled);
        }
        tx.commit()?;
        let conv = Conversation {
            id: req.id,
            scope: ResolvedScope::Known(req.scope),
            graph,
            sent,
            guards,
            guards_skipped: 0,
            durable: true,
        };
        Ok(Imported::New(Box::new(conv), counts))
    }

    /// The copies made so far, as links. A read: it makes no database and works with capture off.
    pub fn imports(&mut self) -> Result<Vec<Link>, StoreError> {
        if !self.dir().join(DB_FILE).exists() {
            return Ok(Vec::new());
        }
        self.open_store()?;
        let store: &Store = self.store_ref();
        let mut stmt = store.connection().prepare(
            "SELECT legacy_id, conversation_id, at, gaps FROM imports i
             WHERE NOT EXISTS (SELECT 1 FROM tombstones WHERE conversation_id = i.conversation_id)
             ORDER BY at, legacy_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Link {
                legacy_id: r.get(0)?,
                conversation_id: r.get(1)?,
                at: r.get(2)?,
                gaps: r.get::<_, i64>(3)?.max(0) as u32,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// Whether the database in `dir` holds nothing but, at most, the tombstone of `id`: no
/// conversation, no title, no event, no link and no other delete's tombstone. A caller that made
/// the database only for a write that was stopped removes it only when this holds, so a database
/// another copy committed to is never taken. False when it can't be told.
pub fn is_blank_except(dir: &Path, id: &str) -> bool {
    if !dir.join(DB_FILE).exists() {
        return false;
    }
    let Ok(store) = Store::open(dir) else {
        return false;
    };
    store
        .connection()
        .query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM conversations)
                AND NOT EXISTS (SELECT 1 FROM conv_meta)
                AND NOT EXISTS (SELECT 1 FROM events)
                AND NOT EXISTS (SELECT 1 FROM imports)
                AND NOT EXISTS (SELECT 1 FROM tombstones WHERE conversation_id <> ?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
}

/// Tests of other crates: holds the database's write lock in `dir` until the guard is dropped.
#[doc(hidden)]
pub struct HeldLock(Store);

impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = self.0.connection().execute_batch("ROLLBACK");
    }
}

/// Tests of other crates: takes the write lock (making the database if there is none).
#[doc(hidden)]
pub fn hold_write_lock_for_tests(dir: &Path) -> Result<HeldLock, StoreError> {
    let store = Store::open(dir)?;
    store.connection().execute_batch("BEGIN IMMEDIATE")?;
    Ok(HeldLock(store))
}

/// Tests of other crates: makes every delete's mark fail to write in the database in `dir`.
#[doc(hidden)]
pub fn block_marks_for_tests(dir: &Path, on: bool) -> Result<(), StoreError> {
    let store = Store::open(dir)?;
    store.connection().execute_batch(if on {
        "CREATE TRIGGER IF NOT EXISTS test_block_marks BEFORE INSERT ON tombstones
         BEGIN SELECT RAISE(ABORT, 'blocked by a test'); END"
    } else {
        "DROP TRIGGER IF EXISTS test_block_marks"
    })?;
    Ok(())
}

/// Tests of other crates: makes every purge's row delete fail in the database in `dir`.
#[doc(hidden)]
pub fn block_purges_for_tests(dir: &Path, on: bool) -> Result<(), StoreError> {
    let store = Store::open(dir)?;
    store.connection().execute_batch(if on {
        "CREATE TRIGGER IF NOT EXISTS test_block_purges BEFORE DELETE ON events
         WHEN EXISTS (SELECT 1 FROM purge_grants WHERE conversation_id = OLD.conversation_id)
         BEGIN SELECT RAISE(ABORT, 'blocked by a test'); END"
    } else {
        "DROP TRIGGER IF EXISTS test_block_purges"
    })?;
    Ok(())
}

/// Tests of other crates: drops the table of links in the database in `dir`, so that reading
/// them fails.
#[doc(hidden)]
pub fn break_links_for_tests(dir: &Path) -> Result<(), StoreError> {
    let store = Store::open(dir)?;
    store.connection().execute_batch("DROP TABLE imports")?;
    Ok(())
}

/// Tests of other crates: removes every link in the database in `dir` (the table stays; the
/// guard that keeps a link with its conversation is dropped first), so that a copy is read back
/// as a conversation with no link.
#[doc(hidden)]
pub fn clear_links_for_tests(dir: &Path) -> Result<(), StoreError> {
    let store = Store::open(dir)?;
    let c = store.connection();
    let names: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'imports'")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for n in names {
        c.execute_batch(&format!("DROP TRIGGER \"{n}\""))?;
    }
    c.execute_batch("DELETE FROM imports")?;
    Ok(())
}

/// Tests of other crates: runs `sql` in the database in `dir` (a file this build made), then folds
/// the log in and closes it, so a test can make a file that looks saved by a newer build (a higher
/// version row, a floor, a column or a table this build doesn't know).
#[doc(hidden)]
pub fn run_sql_for_tests(dir: &Path, sql: &str) -> Result<(), StoreError> {
    let store = Store::open(dir)?;
    let c = store.connection();
    c.execute_batch(sql)?;
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

/// Tests of other crates: runs `sql` on the file in `dir` as another program would, with a plain
/// connection and no version check (a newer build's file: `Store::open` refuses it). Never used
/// by the app.
#[doc(hidden)]
pub fn edit_file_for_tests(dir: &Path, sql: &str) -> Result<(), StoreError> {
    let conn = rusqlite::Connection::open(dir.join(DB_FILE))?;
    conn.execute_batch(sql)?;
    Ok(())
}

/// Tests of other crates: builds the database in `src` with `main_sql` (in the main file) and
/// copies it to `dest` as a crash would leave it: `hot_sql` runs last and lives only in the
/// unfinished `-wal` (the files are copied while the database is still open, so nothing folds the
/// log in).
#[doc(hidden)]
pub fn hot_log_copy_for_tests(
    src: &Path,
    dest: &Path,
    main_sql: &str,
    hot_sql: &str,
) -> Result<(), StoreError> {
    let store = Store::open(src)?;
    let c = store.connection();
    c.execute_batch(main_sql)?;
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    c.query_row("PRAGMA wal_autocheckpoint = 0", [], |_| Ok(()))?;
    c.execute_batch(hot_sql)?;
    std::fs::create_dir_all(dest)?;
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("{DB_FILE}{suffix}");
        if src.join(&name).exists() {
            std::fs::copy(src.join(&name), dest.join(&name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::ClearWhy;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let d = crate::scratch::temp_dir().join(format!("hideout-converse-l3e-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn plan(legacy: &str, id: &str, marker: &str) -> Import {
        let node = |parent, role, text: &str| NewNode {
            parent,
            role,
            text: text.to_string(),
        };
        Import {
            legacy_id: legacy.into(),
            id: id.into(),
            scope: Scope::Standard,
            title: marker.into(),
            folder: Some(format!("C:\\den\\{marker}")),
            model: Some("m".into()),
            nodes: vec![
                node(None, Role::User, &format!("hello {marker}")),
                node(
                    Some(0),
                    Role::Tool,
                    &Kind::OpenStep.body("Changes to a.txt"),
                ),
                node(Some(1), Role::Assistant, "done"),
            ],
            sent: vec![NewSent {
                turn: 0,
                refs: vec![0],
                delivery: Delivery::ProviderConfirmed,
            }],
            guards: vec![
                Record::Open {
                    key: "t1".into(),
                    turn: Some(0),
                    class: "file".into(),
                    target: "C:\\den\\a.txt".into(),
                    detail: "Write a.txt".into(),
                },
                Record::Clear {
                    key: "t1".into(),
                    why: ClearWhy::Dismissed,
                },
            ],
            gaps: 1,
        }
    }

    #[test]
    fn an_import_round_trips_and_is_written_once() {
        let d = scratch("round");
        let mut r = Recorder::new(&d, true);
        let Imported::New(c, counts) = r.import_conversation(plan("l1", "c1", "zq-1")).unwrap()
        else {
            panic!("new")
        };
        assert_eq!(counts.added, 2);
        assert_eq!(c.graph().len(), 3);
        // Rebuilt from the file it is the same conversation.
        let mut r2 = Recorder::new(&d, true);
        let back = r2.load("c1").unwrap().unwrap();
        assert_eq!(back.graph(), c.graph());
        assert_eq!(back.sent(), c.sent());
        assert_eq!(back.guards(), c.guards());
        assert!(back.is_durable());
        assert_eq!(r2.list().unwrap()[0].title, "zq-1");
        let links = r2.imports().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(
            (
                links[0].legacy_id.as_str(),
                links[0].conversation_id.as_str()
            ),
            ("l1", "c1")
        );
        assert_eq!(links[0].gaps, 1);
        // The same original again: the first copy's id, nothing new.
        match r.import_conversation(plan("l1", "c2", "zq-1")).unwrap() {
            Imported::Already(id) => assert_eq!(id, "c1"),
            _ => panic!("already"),
        }
        assert!(r2.load("c2").unwrap().is_none());
        assert_eq!(r2.list().unwrap().len(), 1);
    }

    #[test]
    fn a_refused_plan_writes_nothing_and_the_retry_is_the_same_attempt() {
        let d = scratch("rollback");
        let mut r = Recorder::new(&d, true);
        // A guard fact for a node that is not in the import: the database refuses it mid-write.
        let mut bad = plan("l1", "c1", "zq-2");
        bad.guards = vec![Record::Open {
            key: "t1".into(),
            turn: Some(99),
            class: "file".into(),
            target: String::new(),
            detail: String::new(),
        }];
        assert!(r.import_conversation(bad).is_err());
        assert!(r.list().unwrap().is_empty());
        assert!(r.imports().unwrap().is_empty());
        let count: i64 = Store::open(&d)
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM events", [], |x| x.get(0))
            .unwrap();
        assert_eq!(count, 0, "no half copy");
        // A node that does not exist is refused before the file is touched.
        let mut worse = plan("l1", "c1", "zq-2");
        worse.sent[0].refs = vec![7];
        assert!(r.import_conversation(worse).is_err());
        assert!(matches!(
            r.import_conversation(plan("l1", "c1", "zq-2")).unwrap(),
            Imported::New(..)
        ));
    }

    #[test]
    fn nothing_is_written_with_capture_off_or_a_private_scope() {
        let d = scratch("scope");
        let mut off = Recorder::new(&d, false);
        assert!(off.import_conversation(plan("l1", "c1", "zq-3")).is_err());
        let mut on = Recorder::new(&d, true);
        let mut p = plan("l1", "c1", "zq-3");
        p.scope = Scope::Private;
        assert!(on.import_conversation(p).is_err());
        assert!(!d.join(DB_FILE).exists(), "no database was made");
        assert!(on.imports().unwrap().is_empty());
    }

    fn all_bytes(dir: &Path) -> Vec<u8> {
        let mut out = Vec::new();
        for n in ["", "-wal", "-shm"] {
            out.extend(std::fs::read(dir.join(format!("{DB_FILE}{n}"))).unwrap_or_default());
        }
        out
    }

    #[test]
    fn deleting_the_copy_frees_the_original_and_leaves_no_marker() {
        let d = scratch("delete");
        let mut r = Recorder::new(&d, true);
        let m = "zq-delete-marker-7";
        r.import_conversation(plan("l1", "c1", m)).unwrap();
        assert!(all_bytes(&d).windows(m.len()).any(|w| w == m.as_bytes()));
        assert!(r.remove("c1").unwrap());
        // The link leaves with the title, so the original is copyable again at once.
        assert!(r.imports().unwrap().is_empty());
        assert!(r.list().unwrap().is_empty());
        r.settle("c1").unwrap();
        assert!(
            !all_bytes(&d).windows(m.len()).any(|w| w == m.as_bytes()),
            "the marker is gone from the database and its log"
        );
        // The deleted id can't come back; a new copy of the same original gets a new id.
        assert!(matches!(
            r.import_conversation(plan("l1", "c1", m)),
            Err(StoreError::Tombstoned(_))
        ));
        assert!(matches!(
            r.import_conversation(plan("l1", "c9", m)).unwrap(),
            Imported::New(..)
        ));
    }

    #[test]
    fn a_link_is_not_edited_or_removed_by_hand() {
        let d = scratch("append-only");
        let mut r = Recorder::new(&d, true);
        r.import_conversation(plan("l1", "c1", "zq-5")).unwrap();
        let s = Store::open(&d).unwrap();
        assert!(s
            .connection()
            .execute("UPDATE imports SET gaps = 0", [])
            .is_err());
        assert!(s.connection().execute("DELETE FROM imports", []).is_err());
    }

    #[test]
    fn a_v4_database_gains_the_links_and_keeps_its_rows() {
        let d = scratch("v4");
        {
            let mut r = Recorder::new(&d, true);
            let mut c = r.start("old", None).unwrap();
            r.append(&mut c, None, Role::User, "kept row").unwrap();
        }
        // Put the file back to what a v4 build wrote: no links table, version 4.
        {
            let conn = rusqlite::Connection::open(d.join(DB_FILE)).unwrap();
            conn.execute_batch(
                "DROP TRIGGER imports_no_update; DROP TRIGGER imports_no_delete;
                 DROP TRIGGER imports_not_tombstoned; DROP TABLE imports;
                 ALTER TABLE schema_version DROP COLUMN read_floor;
                 UPDATE schema_version SET version = 4;",
            )
            .unwrap();
        }
        let s = Store::open(&d).unwrap();
        assert_eq!(s.schema_version().unwrap(), crate::store::SCHEMA_VERSION);
        drop(s);
        let mut r = Recorder::new(&d, true);
        assert_eq!(r.load("old").unwrap().unwrap().graph().len(), 1);
        assert!(r.imports().unwrap().is_empty());
        assert!(matches!(
            r.import_conversation(plan("l1", "c1", "zq-6")).unwrap(),
            Imported::New(..)
        ));
    }

    #[test]
    fn tool_bodies_read_back_and_an_unknown_tag_still_shows_its_words() {
        for k in [
            Kind::Step,
            Kind::OpenStep,
            Kind::Note,
            Kind::Answer,
            Kind::Closed,
            Kind::Gap,
        ] {
            assert_eq!(read_tool(&k.body("a\nb")), (k, "a\nb"));
        }
        assert_eq!(read_tool("later\nwords"), (Kind::Step, "later\nwords"));
        assert_eq!(read_tool("plain"), (Kind::Step, "plain"));
    }
}
