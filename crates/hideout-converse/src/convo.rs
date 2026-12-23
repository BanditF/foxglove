//! The recorder: conversations in memory as a `Graph`, mirrored into the append-only SQLite
//! event store when (and only when) the scope and the capture switch allow it.
//!
//! Nothing durable is touched until the first durable write: the database file is opened lazily,
//! so a Private chat or a disabled recorder never even creates it. A conversation that cannot be
//! written at some point (capture switched off, Private, unresolved scope) stays unsaved from then
//! on, so the stored record never has holes.

use crate::graph::{Graph, NodeId, Role};
use crate::guard::{ClearWhy, GuardLog, Record};
use crate::scope::{ResolvedScope, Scope};
use crate::store::{ConvMeta, Store, StoreError, DB_FILE};
use rusqlite::params;
use std::path::{Path, PathBuf};

/// Layout version of a sent record.
pub const SENT_RECORD_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Delivery {
    /// The hub handed it to the provider.
    HubSent,
    /// The provider's answer confirmed it.
    ProviderConfirmed,
}

impl Delivery {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Delivery::HubSent => "hub_sent",
            Delivery::ProviderConfirmed => "provider_confirmed",
        }
    }
    fn parse(s: &str) -> Option<Delivery> {
        match s {
            "hub_sent" => Some(Delivery::HubSent),
            "provider_confirmed" => Some(Delivery::ProviderConfirmed),
            _ => None,
        }
    }
}

/// What one turn sent: node ids only, never copies of the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentRecord {
    pub version: i64,
    pub turn: NodeId,
    pub refs: Vec<NodeId>,
    pub delivery: Delivery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub(crate) id: String,
    pub(crate) scope: ResolvedScope,
    pub(crate) graph: Graph,
    pub(crate) sent: Vec<SentRecord>,
    /// The unknown-outcome guard's facts (#2117, L4): inert data, never run.
    pub(crate) guards: GuardLog,
    /// Stored guard rows this build could not read (an unknown kind or reason, no key). They are
    /// left in the file; a clear it can't read does not clear.
    pub(crate) guards_skipped: usize,
    /// True while every node and sent record so far is in the store.
    pub(crate) durable: bool,
}

impl Conversation {
    /// A conversation as the read-only [`crate::reader::Reader`] returns it: its messages and
    /// scope only. No sent records and no guard facts are read, and it is not durable, so nothing
    /// built on it writes.
    pub(crate) fn from_read_only(id: &str, scope: ResolvedScope, graph: Graph) -> Conversation {
        Conversation {
            id: id.to_string(),
            scope,
            graph,
            sent: Vec::new(),
            guards: GuardLog::new(),
            guards_skipped: 0,
            durable: false,
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn scope(&self) -> &ResolvedScope {
        &self.scope
    }
    pub fn graph(&self) -> &Graph {
        &self.graph
    }
    pub fn sent(&self) -> &[SentRecord] {
        &self.sent
    }
    /// The guard's records and what they say is open, stopped or cleared. Reading never runs
    /// anything.
    pub fn guards(&self) -> &GuardLog {
        &self.guards
    }
    /// Some saved guard rows were not understood (and were left as they are). The chat's text is
    /// unaffected, and a clear that was not understood leaves its guard open.
    pub fn guards_unread(&self) -> bool {
        self.guards_skipped > 0
    }
    /// Whether this conversation's content is being kept in the store.
    pub fn is_durable(&self) -> bool {
        self.durable
    }
    pub fn may_read_memory(&self) -> bool {
        self.scope.reads_memory()
    }
}

pub struct Recorder {
    dir: PathBuf,
    capture: bool,
    store: Option<Store>,
}

impl Recorder {
    /// `capture` is the off switch: false means nothing is ever written or opened.
    pub fn new(dir: &Path, capture: bool) -> Recorder {
        Recorder {
            dir: dir.to_path_buf(),
            capture,
            store: None,
        }
    }

    pub fn capture_enabled(&self) -> bool {
        self.capture
    }

    /// Flip the off switch. Conversations that missed writes while it was off stay unsaved.
    pub fn set_capture(&mut self, on: bool) {
        self.capture = on;
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Opens the database (made when absent), once.
    pub(crate) fn open_store(&mut self) -> Result<(), StoreError> {
        self.store().map(|_| ())
    }

    /// The store opened by [`Recorder::open_store`].
    pub(crate) fn store_ref(&self) -> &Store {
        self.store.as_ref().expect("opened first")
    }

    fn store(&mut self) -> Result<&Store, StoreError> {
        if self.store.is_none() {
            self.store = Some(Store::open(&self.dir)?);
        }
        Ok(self.store.as_ref().expect("just opened"))
    }

    fn may_write(&self, c: &Conversation) -> bool {
        self.capture && c.durable && c.scope.captures()
    }

    /// Start a conversation. `scope` None means a new chat with no preference: Standard.
    pub fn start(&mut self, id: &str, scope: Option<Scope>) -> Result<Conversation, StoreError> {
        let scope = scope.unwrap_or(Scope::DEFAULT_NEW);
        let mut c = Conversation {
            id: id.to_string(),
            scope: ResolvedScope::Known(scope),
            graph: Graph::new(),
            sent: Vec::new(),
            guards: GuardLog::new(),
            guards_skipped: 0,
            durable: false,
        };
        if self.capture && self.dir.join(DB_FILE).exists() && self.store()?.is_tombstoned(id)? {
            return Err(StoreError::Tombstoned(id.to_string()));
        }
        if self.capture && scope.captures() {
            self.store()?.connection().execute(
                "INSERT INTO conversations (id, scope) VALUES (?1, ?2)",
                params![id, scope.as_str()],
            )?;
            c.durable = true;
        }
        Ok(c)
    }

    /// Add a node (a fork when `parent` already has a child).
    pub fn append(
        &mut self,
        c: &mut Conversation,
        parent: Option<NodeId>,
        role: Role,
        text: &str,
    ) -> Result<NodeId, StoreError> {
        c.graph.check_parent(parent)?;
        if self.may_write(c) {
            let id = c.graph.next_id();
            if self.store()?.is_tombstoned(&c.id)? {
                return Err(StoreError::Tombstoned(c.id.clone()));
            }
            self.store()?.connection().execute(
                "INSERT INTO events (conversation_id, kind, node_id, parent_id, role, body)
                 VALUES (?1, 'node', ?2, ?3, ?4, ?5)",
                params![
                    c.id,
                    id as i64,
                    parent.map(|p| p as i64),
                    role.as_str(),
                    text
                ],
            )?;
        } else {
            c.durable = false;
        }
        Ok(c.graph.push(parent, role, text)?)
    }

    /// Record what a turn sent, as references to nodes of the same conversation. One record per
    /// turn: repeating it, or reporting a weaker delivery, changes nothing; reporting
    /// `ProviderConfirmed` for a `HubSent` record appends a delivery event. Different refs for a
    /// turn that already has a record are refused.
    pub fn record_sent(
        &mut self,
        c: &mut Conversation,
        turn: NodeId,
        refs: &[NodeId],
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        if self.capture && self.dir.join(DB_FILE).exists() && self.store()?.is_tombstoned(&c.id)? {
            return Err(StoreError::Tombstoned(c.id.clone()));
        }
        for n in refs.iter().copied().chain([turn]) {
            if c.graph.get(n).is_none() {
                return Err(crate::graph::GraphError::UnknownNode(n).into());
            }
        }
        if let Some(i) = c.sent.iter().position(|r| r.turn == turn) {
            if c.sent[i].refs != refs {
                return Err(StoreError::Corrupt(format!(
                    "turn {turn} already has a sent record with other references"
                )));
            }
            if delivery <= c.sent[i].delivery {
                return Ok(());
            }
            if self.may_write(c) {
                let store = self.store()?;
                let seq = Self::sent_seq(store, &c.id, turn)?;
                store.connection().execute(
                    "INSERT OR IGNORE INTO sent_delivery (sent_seq, delivery) VALUES (?1, ?2)",
                    params![seq, delivery.as_str()],
                )?;
            } else {
                c.durable = false;
            }
            c.sent[i].delivery = delivery;
            return Ok(());
        }
        if self.may_write(c) {
            let store = self.store()?;
            let tx = store.connection().unchecked_transaction()?;
            tx.execute(
                "INSERT INTO sent_turns (conversation_id, turn_node, record_version)
                 VALUES (?1, ?2, ?3)",
                params![c.id, turn as i64, SENT_RECORD_VERSION],
            )?;
            let seq = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO sent_delivery (sent_seq, delivery) VALUES (?1, ?2)",
                params![seq, Delivery::HubSent.as_str()],
            )?;
            if delivery > Delivery::HubSent {
                tx.execute(
                    "INSERT INTO sent_delivery (sent_seq, delivery) VALUES (?1, ?2)",
                    params![seq, delivery.as_str()],
                )?;
            }
            for (pos, n) in refs.iter().enumerate() {
                tx.execute(
                    "INSERT INTO sent_refs (sent_seq, conversation_id, position, node_id)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![seq, c.id, pos as i64, *n as i64],
                )?;
            }
            tx.commit()?;
        } else {
            c.durable = false;
        }
        c.sent.push(SentRecord {
            version: SENT_RECORD_VERSION,
            turn,
            refs: refs.to_vec(),
            delivery,
        });
        Ok(())
    }

    fn sent_seq(store: &Store, id: &str, turn: NodeId) -> Result<i64, StoreError> {
        Ok(store.connection().query_row(
            "SELECT seq FROM sent_turns WHERE conversation_id = ?1 AND turn_node = ?2",
            params![id, turn as i64],
            |r| r.get(0),
        )?)
    }

    /// Record one guard fact (#2117, L4). Inert: it stores the fact and runs nothing. Follows the
    /// conversation's scope like every other write (Private and unsaved chats keep it in memory
    /// only). A repeat is a no-op (`Ok(false)`); a clear or stop for a guard that was never opened
    /// is refused. A guard is never cleared by anything but a `Clear` record.
    pub fn record_guard(&mut self, c: &mut Conversation, r: Record) -> Result<bool, StoreError> {
        self.record_guards(c, vec![r]).map(|n| n > 0)
    }

    /// The backstop's record: step `tool` started without asking, and each of `guards` has used
    /// its one stop. One transaction, so a crash leaves all of it or none. Returns how many
    /// records were new.
    pub fn record_unasked(
        &mut self,
        c: &mut Conversation,
        tool: &str,
        guards: &[String],
    ) -> Result<usize, StoreError> {
        let mut rs = vec![Record::Unasked { tool: tool.into() }];
        rs.extend(
            guards
                .iter()
                .map(|k| Record::StoppedGuard { key: k.clone() }),
        );
        self.record_guards(c, rs)
    }

    /// Clear a guard (convenience over [`Recorder::record_guard`]).
    pub fn clear_guard(
        &mut self,
        c: &mut Conversation,
        key: &str,
        why: ClearWhy,
    ) -> Result<bool, StoreError> {
        self.record_guard(
            c,
            Record::Clear {
                key: key.into(),
                why,
            },
        )
    }

    /// Import guard records in order (L3e): `Open`s first, then `Clear`s, then `Unasked` and the
    /// stops they name. Idempotent (a second import changes nothing), and tolerant: a record that
    /// can't apply (a stop or clear for a guard never opened) is skipped and counted, and the
    /// rest still goes in. One transaction. Nothing is run; follows the scope like every write.
    pub fn import_guard_records(
        &mut self,
        c: &mut Conversation,
        records: Vec<Record>,
    ) -> Result<crate::guard::Imported, StoreError> {
        if self.capture && self.dir.join(DB_FILE).exists() && self.store()?.is_tombstoned(&c.id)? {
            return Err(StoreError::Tombstoned(c.id.clone()));
        }
        let mut next = c.guards.clone();
        let (fresh, counts) = next.import(records);
        if fresh.is_empty() {
            return Ok(counts);
        }
        if self.may_write(c) {
            let store = self.store()?;
            let tx = store.connection().unchecked_transaction()?;
            for r in &fresh {
                Self::insert_guard(&tx, &c.id, r)?;
            }
            tx.commit()?;
        } else {
            c.durable = false;
        }
        c.guards = next;
        Ok(counts)
    }

    fn record_guards(
        &mut self,
        c: &mut Conversation,
        records: Vec<Record>,
    ) -> Result<usize, StoreError> {
        if self.capture && self.dir.join(DB_FILE).exists() && self.store()?.is_tombstoned(&c.id)? {
            return Err(StoreError::Tombstoned(c.id.clone()));
        }
        // Decide on a copy first: nothing is written if any record is refused.
        let mut next = c.guards.clone();
        let mut fresh = Vec::new();
        for r in records {
            if next.push(r.clone()).map_err(StoreError::Guard)? {
                fresh.push(r);
            }
        }
        if fresh.is_empty() {
            return Ok(0);
        }
        if self.may_write(c) {
            let store = self.store()?;
            let tx = store.connection().unchecked_transaction()?;
            for r in &fresh {
                Self::insert_guard(&tx, &c.id, r)?;
            }
            tx.commit()?;
        } else {
            c.durable = false;
        }
        c.guards = next;
        Ok(fresh.len())
    }

    pub(crate) fn insert_guard(
        tx: &rusqlite::Transaction<'_>,
        id: &str,
        r: &Record,
    ) -> Result<(), StoreError> {
        let sql = "INSERT INTO guard_events
                   (conversation_id, kind, key, turn, class, target, detail, why, back, name)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        let kind = r.kind();
        match r {
            Record::Open {
                key,
                turn,
                class,
                target,
                detail,
            } => tx.execute(
                sql,
                params![
                    id,
                    kind,
                    key,
                    turn.map(|t| t as i64),
                    class,
                    target,
                    detail,
                    None::<String>,
                    None::<String>,
                    None::<String>
                ],
            )?,
            Record::Clear { key, why } => tx.execute(
                sql,
                params![
                    id,
                    kind,
                    key,
                    None::<i64>,
                    None::<String>,
                    None::<String>,
                    None::<String>,
                    why.as_str(),
                    None::<String>,
                    None::<String>
                ],
            )?,
            Record::Unasked { tool: key } | Record::StoppedGuard { key } => tx.execute(
                sql,
                params![
                    id,
                    kind,
                    key,
                    None::<i64>,
                    None::<String>,
                    None::<String>,
                    None::<String>,
                    None::<String>,
                    None::<String>,
                    None::<String>
                ],
            )?,
            Record::ModeBack { back, name } => tx.execute(
                sql,
                params![
                    id,
                    kind,
                    None::<String>,
                    None::<i64>,
                    None::<String>,
                    None::<String>,
                    None::<String>,
                    None::<String>,
                    back,
                    name
                ],
            )?,
        };
        Ok(())
    }

    /// Change a stored conversation's scope, e.g. to resolve an unrecognised one. Refused when
    /// the target is Private (what is saved stays saved), when the conversation is not stored,
    /// or when it holds unsaved turns or sent records (saving later would leave a hole).
    pub fn resolve_scope(&mut self, c: &mut Conversation, scope: Scope) -> Result<(), StoreError> {
        let blocked = |m: &str| Err(StoreError::ScopeBlocked(m.into()));
        if !self.capture {
            return blocked("capture is off");
        }
        if !scope.captures() {
            return blocked("a saved conversation cannot be made Private");
        }
        if !self.dir.join(DB_FILE).exists() {
            return blocked("not a stored conversation");
        }
        if self.store()?.is_tombstoned(&c.id)? {
            return Err(StoreError::Tombstoned(c.id.clone()));
        }
        let conn = self.store()?.connection();
        let stored: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM conversations WHERE id = ?1)",
            [&c.id],
            |r| r.get(0),
        )?;
        if !stored {
            return blocked("not a stored conversation");
        }
        let count = |table: &str| -> Result<usize, StoreError> {
            let n: i64 = conn.query_row(
                &format!("SELECT count(*) FROM {table} WHERE conversation_id = ?1"),
                [&c.id],
                |r| r.get(0),
            )?;
            Ok(n as usize)
        };
        if c.graph.len() != count("events")?
            || c.sent.len() != count("sent_turns")?
            || c.guards.len() + c.guards_skipped != count("guard_events")?
        {
            return blocked("unsaved turns");
        }
        conn.execute(
            "UPDATE conversations SET scope = ?2 WHERE id = ?1",
            params![c.id, scope.as_str()],
        )?;
        c.scope = ResolvedScope::Known(scope);
        c.durable = true;
        Ok(())
    }

    /// Remove step of deliberate deletion (L3b): tombstone the id and drop its title and folder at
    /// once; it no longer loads or lists, and cannot start or append again. Content rows go in
    /// `settle` (also run when the database next opens). Does not look at the capture switch:
    /// deleting is the user's choice. Writes nothing durable for an id that was never stored
    /// (a Private chat, or no database file): `Ok(false)`, no tombstone row, so "Private writes
    /// nothing durable" holds. A caller that must block an id this store never held (L3e's legacy
    /// import) uses the legacy pending-forget record or `Store::tombstone`. `Ok(true)`: the id is
    /// tombstoned (also when it already was).
    pub fn remove(&mut self, id: &str) -> Result<bool, StoreError> {
        if !self.dir.join(DB_FILE).exists() {
            return Ok(false);
        }
        let store = self.store()?;
        if store.is_tombstoned(id)? {
            return Ok(true);
        }
        let stored: bool = store.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM conversations WHERE id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if !stored {
            return Ok(false);
        }
        store.tombstone(id)?;
        Ok(true)
    }

    /// Settle step: purge the removed conversation's rows, zero the freed pages, truncate the WAL.
    /// Idempotent; refused (`NotTombstoned`) unless `remove` ran first. `CheckpointBlocked` means
    /// the rows are gone and only the WAL truncate was blocked by another reader: call `settle`
    /// again to finish it (a retry only tries the truncate).
    pub fn settle(&mut self, id: &str) -> Result<(), StoreError> {
        if !self.dir.join(DB_FILE).exists() {
            return Err(StoreError::NotTombstoned(id.to_string()));
        }
        self.store()?.purge(id)
    }

    /// Set a stored conversation's title, folder and model pin.
    pub fn set_meta(
        &mut self,
        c: &Conversation,
        title: &str,
        folder: Option<&str>,
        model: Option<&str>,
    ) -> Result<(), StoreError> {
        if !self.may_write(c) {
            return Err(StoreError::ScopeBlocked(
                "conversation is not stored".into(),
            ));
        }
        self.store()?.set_meta(&c.id, title, folder, model)
    }

    /// Deleted conversations whose purge is still owed. A read: it does not look at the capture
    /// switch, and makes no database.
    pub fn owed(&mut self) -> Result<Vec<String>, StoreError> {
        if !self.dir.join(DB_FILE).exists() {
            return Ok(Vec::new());
        }
        self.store()?.owed_purges()
    }

    /// Like [`Recorder::list`], but also while capture is off: reading what is kept is not a
    /// capture. Nothing is written or made.
    pub fn list_kept(&mut self) -> Result<Vec<ConvMeta>, StoreError> {
        if !self.dir.join(DB_FILE).exists() {
            return Ok(Vec::new());
        }
        self.store()?.list_meta()
    }

    /// Like [`Recorder::load`], but also while capture is off. The conversation it returns is
    /// only written to while capture is on.
    pub fn load_kept(&mut self, id: &str) -> Result<Option<Conversation>, StoreError> {
        let was = self.capture;
        self.capture = true;
        let r = self.load(id);
        self.capture = was;
        r
    }

    /// Live conversations' metadata (removed ones are never listed).
    pub fn list(&mut self) -> Result<Vec<ConvMeta>, StoreError> {
        if !self.capture || !self.dir.join(DB_FILE).exists() {
            return Ok(Vec::new());
        }
        self.store()?.list_meta()
    }

    /// Rebuild a conversation from the store. `Ok(None)` when capture is off (the layer does not
    /// touch the database then), when there is no database yet, or when the id is unknown.
    pub fn load(&mut self, id: &str) -> Result<Option<Conversation>, StoreError> {
        if !self.capture || !self.dir.join(DB_FILE).exists() {
            return Ok(None);
        }
        if self.store()?.is_tombstoned(id)? {
            return Ok(None);
        }
        let conn = self.store()?.connection();
        let raw: Option<String> = rusqlite::OptionalExtension::optional(conn.query_row(
            "SELECT scope FROM conversations WHERE id = ?1",
            [id],
            |r| r.get(0),
        ))?;
        let Some(raw) = raw else { return Ok(None) };
        let scope = ResolvedScope::from_stored(&raw);
        let mut graph = Graph::new();
        let mut stmt = conn.prepare(
            "SELECT node_id, parent_id, role, body FROM events
             WHERE conversation_id = ?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map([id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (node, parent, role, body) = row?;
            let role = Role::parse(&role)
                .ok_or_else(|| StoreError::Corrupt(format!("unknown role {role:?}")))?;
            if node as u64 != graph.next_id() {
                return Err(StoreError::Corrupt(format!("node {node} out of order")));
            }
            graph.push(parent.map(|p| p as u64), role, body)?;
        }
        let mut sent = Vec::new();
        let mut turns = conn.prepare(
            "SELECT seq, turn_node, record_version FROM sent_turns
             WHERE conversation_id = ?1 ORDER BY seq",
        )?;
        let mut refs =
            conn.prepare("SELECT node_id FROM sent_refs WHERE sent_seq = ?1 ORDER BY position")?;
        let mut deliveries =
            conn.prepare("SELECT delivery FROM sent_delivery WHERE sent_seq = ?1 ORDER BY seq")?;
        let turn_rows = turns.query_map([id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for t in turn_rows {
            let (seq, turn, version) = t?;
            let mut delivery = Delivery::HubSent;
            for d in deliveries.query_map([seq], |r| r.get::<_, String>(0))? {
                let d = d?;
                let d = Delivery::parse(&d)
                    .ok_or_else(|| StoreError::Corrupt(format!("unknown delivery {d:?}")))?;
                delivery = delivery.max(d);
            }
            let ids = refs
                .query_map([seq], |r| r.get::<_, i64>(0))?
                .map(|n| n.map(|n| n as u64))
                .collect::<Result<Vec<_>, _>>()?;
            sent.push(SentRecord {
                version,
                turn: turn as u64,
                refs: ids,
                delivery,
            });
        }
        let mut guards = Vec::new();
        let mut guards_skipped = 0usize;
        let mut gstmt = conn.prepare(
            "SELECT kind, key, turn, class, target, detail, why, back, name FROM guard_events
             WHERE conversation_id = ?1 ORDER BY seq",
        )?;
        let grows = gstmt.query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
            ))
        })?;
        for row in grows {
            let (kind, key, turn, class, target, detail, why, back, name) = row?;
            // A row this build can't read is skipped and counted, never an error: it must not
            // make the chat unopenable. A clear with an unknown reason is skipped too, so the
            // guard stays open (fail closed).
            let rec = match (kind.as_str(), key) {
                ("open", Some(key)) => Some(Record::Open {
                    key,
                    turn: turn.map(|t| t as u64),
                    class: class.unwrap_or_default(),
                    target: target.unwrap_or_default(),
                    detail: detail.unwrap_or_default(),
                }),
                ("clear", Some(key)) => why
                    .as_deref()
                    .and_then(ClearWhy::parse)
                    .map(|why| Record::Clear { key, why }),
                ("unasked", Some(tool)) => Some(Record::Unasked { tool }),
                ("stopped_guard", Some(key)) => Some(Record::StoppedGuard { key }),
                ("mode_back", _) => Some(Record::ModeBack { back, name }),
                _ => None,
            };
            match rec {
                Some(r) => guards.push(r),
                None => guards_skipped += 1,
            }
        }
        let guards = GuardLog::from_stored(guards);
        let durable = scope.captures();
        Ok(Some(Conversation {
            id: id.to_string(),
            scope,
            graph,
            sent,
            guards,
            guards_skipped,
            durable,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let d = crate::scratch::temp_dir().join(format!("hideout-converse-l1-{name}"));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn db_bytes(dir: &Path) -> Vec<u8> {
        let mut all = Vec::new();
        for n in ["", "-wal", "-shm"] {
            if let Ok(b) = fs::read(dir.join(format!("{DB_FILE}{n}"))) {
                all.extend(b);
            }
        }
        all
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    fn event_count(r: &mut Recorder) -> i64 {
        r.store()
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap()
    }

    /// system -> user -> assistant -> user, plus a fork from the first user turn.
    fn build(r: &mut Recorder, id: &str) -> Conversation {
        let mut c = r.start(id, None).unwrap();
        let s = r.append(&mut c, None, Role::System, "be brief").unwrap();
        let u1 = r
            .append(&mut c, Some(s), Role::User, "hello \u{1F98A}")
            .unwrap();
        let a1 = r.append(&mut c, Some(u1), Role::Assistant, "hi").unwrap();
        let u2 = r.append(&mut c, Some(a1), Role::User, "and?").unwrap();
        let fork = r.append(&mut c, Some(u1), Role::Assistant, "hey").unwrap();
        r.record_sent(&mut c, u2, &[s, u1, a1, u2], Delivery::HubSent)
            .unwrap();
        r.record_sent(&mut c, fork, &[s, u1, fork], Delivery::ProviderConfirmed)
            .unwrap();
        c
    }

    #[test]
    fn fork_prefix_is_byte_identical_before_and_after_a_rebuild() {
        let dir = scratch("fork");
        let mut r = Recorder::new(&dir, true);
        let c = build(&mut r, "c1");
        let g = c.graph();
        let base = g.prefix_bytes(1).unwrap();
        for leaf in [3, 4] {
            assert!(g.prefix_bytes(leaf).unwrap().starts_with(&base));
        }
        assert_ne!(g.prefix_bytes(3).unwrap(), g.prefix_bytes(4).unwrap());
        let loaded = r.load("c1").unwrap().unwrap();
        assert_eq!(loaded.graph().prefix_bytes(1).unwrap(), base);
        assert_eq!(
            loaded.graph().prefix_bytes(4).unwrap(),
            g.prefix_bytes(4).unwrap()
        );
        drop(r);
        Store::open(&dir).unwrap().wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rebuild_from_sqlite_equals_the_in_memory_graph() {
        let dir = scratch("rebuild");
        let mut r = Recorder::new(&dir, true);
        let c = build(&mut r, "c1");
        let mut r2 = Recorder::new(&dir, true); // fresh process view
        let loaded = r2.load("c1").unwrap().unwrap();
        assert_eq!(loaded, c);
        assert_eq!(loaded.sent().len(), 2);
        assert_eq!(loaded.sent()[0].refs, vec![0, 1, 2, 3]);
        assert!(r2.load("nope").unwrap().is_none());
        // Sent records hold references, not text: "be brief" is in one node and referenced by
        // both sent records, yet it occurs once in the database file. Positive control: once.
        r2.store()
            .unwrap()
            .connection()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
        let bytes = db_bytes(&dir);
        assert_eq!(
            bytes
                .windows(8)
                .filter(|w| *w == "be brief".as_bytes())
                .count(),
            1
        );
        // Append-only: edits and deletes are refused.
        let conn = r2.store().unwrap().connection();
        assert!(conn.execute("UPDATE events SET body = 'x'", []).is_err());
        assert!(conn.execute("DELETE FROM sent_refs", []).is_err());
        drop(r);
        drop(r2);
        Store::open(&dir).unwrap().wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn private_writes_nothing_durable() {
        let dir = scratch("private");
        let marker = "private-marker-7e1c9a40-unique";
        let mut r = Recorder::new(&dir, true);
        // Only a Private chat: the database is never even created.
        let mut p = r.start("p1", Some(Scope::Private)).unwrap();
        let n = r.append(&mut p, None, Role::User, marker).unwrap();
        r.record_sent(&mut p, n, &[n], Delivery::HubSent).unwrap();
        assert!(!dir.join(DB_FILE).exists());
        assert_eq!(p.graph().len(), 1);
        assert!(!p.may_read_memory());
        // Beside a saved chat, so db, -wal and -shm exist; the control marker is found, Private's not.
        let mut s = r.start("s1", None).unwrap();
        r.append(&mut s, None, Role::User, "control-marker-55aa")
            .unwrap();
        r.append(&mut p, Some(n), Role::Assistant, marker).unwrap();
        let bytes = db_bytes(&dir);
        assert!(contains(&bytes, b"control-marker-55aa"));
        assert!(!contains(&bytes, marker.as_bytes()));
        assert!(r.load("p1").unwrap().is_none());
        drop(r);
        Store::open(&dir).unwrap().wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn off_switch_writes_nothing_and_new_chats_default_to_standard() {
        let dir = scratch("off");
        let mut r = Recorder::new(&dir, false);
        let mut c = r.start("c1", None).unwrap();
        assert_eq!(c.scope(), &ResolvedScope::Known(Scope::Standard));
        r.append(&mut c, None, Role::User, "off-marker-31").unwrap();
        assert!(!dir.join(DB_FILE).exists());
        assert!(r.load("c1").unwrap().is_none());
        // Switching on later does not save a chat that already missed turns.
        r.set_capture(true);
        r.append(&mut c, Some(0), Role::Assistant, "later").unwrap();
        assert!(!dir.join(DB_FILE).exists());
        assert!(!c.is_durable());
        // Switching off mid-chat stops the writes at that point.
        let mut d = r.start("d1", None).unwrap();
        r.append(&mut d, None, Role::User, "one").unwrap();
        r.set_capture(false);
        r.append(&mut d, Some(0), Role::Assistant, "two-unsaved")
            .unwrap();
        r.set_capture(true);
        r.append(&mut d, Some(1), Role::User, "three-unsaved")
            .unwrap();
        assert_eq!(event_count(&mut r), 1);
        drop(r);
        Store::open(&dir).unwrap().wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unreadable_stored_scope_falls_back_to_safe_and_keeps_the_record() {
        let dir = scratch("scope");
        let mut r = Recorder::new(&dir, true);
        build(&mut r, "c1");
        r.store()
            .unwrap()
            .connection()
            .execute("UPDATE conversations SET scope = 'future-scope-v9'", [])
            .unwrap();
        let mut c = r.load("c1").unwrap().unwrap();
        assert!(!c.scope().captures() && !c.may_read_memory() && !c.is_durable());
        let before = event_count(&mut r);
        r.append(&mut c, Some(0), Role::User, "not-saved-9d2")
            .unwrap();
        assert_eq!(event_count(&mut r), before);
        let raw: String = r
            .store()
            .unwrap()
            .connection()
            .query_row("SELECT scope FROM conversations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(raw, "future-scope-v9");
        drop(r);
        Store::open(&dir).unwrap().wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn one_sent_record_per_turn_with_delivery_upgrades_and_idempotent_retries() {
        let dir = scratch("sent-once");
        let mut r = Recorder::new(&dir, true);
        let mut c = build(&mut r, "c1");
        let turn = c.sent()[0].turn;
        let refs = c.sent()[0].refs.clone();
        // Retry of the same record: nothing new.
        r.record_sent(&mut c, turn, &refs, Delivery::HubSent)
            .unwrap();
        // Upgrade appends a delivery event only; a later weaker report changes nothing.
        r.record_sent(&mut c, turn, &refs, Delivery::ProviderConfirmed)
            .unwrap();
        r.record_sent(&mut c, turn, &refs, Delivery::HubSent)
            .unwrap();
        r.record_sent(&mut c, turn, &refs, Delivery::ProviderConfirmed)
            .unwrap();
        assert!(r
            .record_sent(&mut c, turn, &[0], Delivery::HubSent)
            .is_err());
        assert_eq!(c.sent().len(), 2);
        let conn = r.store().unwrap().connection();
        let n = |t: &str| -> i64 {
            conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(
            (n("sent_turns"), n("sent_refs"), n("sent_delivery")),
            (2, 7, 4)
        );
        let loaded = Recorder::new(&dir, true).load("c1").unwrap().unwrap();
        assert_eq!(loaded, c);
        assert_eq!(loaded.sent()[0].delivery, Delivery::ProviderConfirmed);
        drop(r);
        Store::open(&dir).unwrap().wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resolve_scope_refuses_private_and_unsaved_content_and_creates_no_file() {
        let dir = scratch("resolve");
        let mut r = Recorder::new(&dir, true);
        // A Private-only session never creates the database, even when asked to resolve.
        let mut p = r.start("p1", Some(Scope::Private)).unwrap();
        assert!(matches!(
            r.resolve_scope(&mut p, Scope::Standard),
            Err(StoreError::ScopeBlocked(_))
        ));
        assert!(!dir.join(DB_FILE).exists());
        // A stored conversation cannot become Private.
        let mut c = build(&mut r, "c1");
        assert!(matches!(
            r.resolve_scope(&mut c, Scope::Private),
            Err(StoreError::ScopeBlocked(_))
        ));
        assert_eq!(c.scope(), &ResolvedScope::Known(Scope::Standard));
        // Unresolved with an unsaved sent record (turn 0 has none) stays blocked.
        r.store()
            .unwrap()
            .connection()
            .execute("UPDATE conversations SET scope = 'future'", [])
            .unwrap();
        let mut u = r.load("c1").unwrap().unwrap();
        r.record_sent(&mut u, 0, &[0], Delivery::HubSent).unwrap();
        assert!(matches!(
            r.resolve_scope(&mut u, Scope::HistoryOnly),
            Err(StoreError::ScopeBlocked(_))
        ));
        // Untouched, it resolves.
        let mut u = r.load("c1").unwrap().unwrap();
        r.resolve_scope(&mut u, Scope::HistoryOnly).unwrap();
        assert!(u.is_durable() && !u.may_read_memory());
        drop(r);
        Store::open(&dir).unwrap().wipe().unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    const MARKER: &str = "zq-3f9a1c7e-5b2d-4e60-9a84-c1d07be2f5a3";

    /// Raw bytes of every file in the directory (database, -wal, -shm, anything else).
    fn dir_bytes(dir: &Path) -> Vec<u8> {
        let mut all = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            all.extend(std::fs::read(e.unwrap().path()).unwrap());
        }
        all
    }

    fn marked(r: &mut Recorder, id: &str) -> Conversation {
        let mut c = r.start(id, None).unwrap();
        let a = r
            .append(&mut c, None, Role::User, &format!("hello {MARKER}"))
            .unwrap();
        let b = r
            .append(&mut c, Some(a), Role::Assistant, &format!("reply {MARKER}"))
            .unwrap();
        r.record_sent(&mut c, b, &[a, b], Delivery::ProviderConfirmed)
            .unwrap();
        r.set_meta(
            &c,
            &format!("title {MARKER}"),
            Some(&format!("folder {MARKER}")),
            Some(&format!("model {MARKER}")),
        )
        .unwrap();
        c
    }

    #[test]
    fn tombstone_hides_at_once() {
        let dir = scratch("hides");
        let mut r = Recorder::new(&dir, true);
        let c = marked(&mut r, "c1");
        let keep = marked(&mut r, "c2");
        assert_eq!(r.list().unwrap().len(), 2);
        assert!(r.remove("c1").unwrap());
        assert!(r.load("c1").unwrap().is_none());
        let l = r.list().unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].id, "c2");
        // Title and folder left the table in the same transaction; content waits for the settle.
        let conn = r.store().unwrap().connection();
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM conv_meta WHERE conversation_id = 'c1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
        assert!(r.load("c2").unwrap().is_some());
        assert_eq!(c.id(), "c1");
        assert_eq!(keep.id(), "c2");
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn purge_leaves_no_marker_in_db_wal_shm() {
        let dir = scratch("purge-scan");
        let mut r = Recorder::new(&dir, true);
        marked(&mut r, "c1");
        // Positive control: the marker is in the live files (WAL, since nothing checkpointed).
        assert!(contains(&dir_bytes(&dir), MARKER.as_bytes()));
        assert!(r.remove("c1").unwrap());
        r.settle("c1").unwrap();
        // Scan with the connection still open (database, -wal and -shm all present), then closed.
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().any(|n| n.ends_with("-wal")), "{names:?}");
        assert!(names.iter().any(|n| n.ends_with("-shm")), "{names:?}");
        assert!(!contains(&dir_bytes(&dir), MARKER.as_bytes()));
        let wal = std::fs::metadata(dir.join(format!("{DB_FILE}-wal"))).unwrap();
        assert_eq!(wal.len(), 0, "WAL truncated");
        drop(r);
        assert!(!contains(&dir_bytes(&dir), MARKER.as_bytes()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn crash_between_tombstone_and_purge_resumes_on_open() {
        let dir = scratch("crash");
        {
            let mut r = Recorder::new(&dir, true);
            marked(&mut r, "c1");
            assert!(r.remove("c1").unwrap());
            // Dropped without the settle: the content rows are still in the file.
        }
        assert!(contains(&dir_bytes(&dir), MARKER.as_bytes()));
        let mut r = Recorder::new(&dir, true);
        // Any open settles it: no explicit call.
        assert!(r.load("c1").unwrap().is_none());
        assert_eq!(event_count(&mut r), 0);
        assert!(!contains(&dir_bytes(&dir), MARKER.as_bytes()));
        drop(r);
        assert!(!contains(&dir_bytes(&dir), MARKER.as_bytes()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn purge_twice_idempotent() {
        let dir = scratch("twice");
        let mut r = Recorder::new(&dir, true);
        marked(&mut r, "c1");
        let keep = marked(&mut r, "c2");
        assert!(r.remove("c1").unwrap());
        assert!(r.remove("c1").unwrap());
        r.settle("c1").unwrap();
        r.settle("c1").unwrap();
        let conn = r.store().unwrap().connection();
        let t: i64 = conn
            .query_row("SELECT count(*) FROM tombstones", [], |r| r.get(0))
            .unwrap();
        assert_eq!(t, 1);
        let g: i64 = conn
            .query_row("SELECT count(*) FROM purge_grants", [], |r| r.get(0))
            .unwrap();
        assert_eq!(g, 0, "no grant outlives a purge");
        assert_eq!(r.load("c2").unwrap().unwrap().graph(), keep.graph());
        // Settling an id that was never removed is refused.
        assert!(matches!(r.settle("c2"), Err(StoreError::NotTombstoned(_))));
        assert!(r.load("c2").unwrap().is_some());
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tombstoned_id_cannot_start_or_append() {
        let dir = scratch("tombstoned");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "c1");
        assert!(r.remove("c1").unwrap());
        // Removed but not settled: both are already refused.
        assert!(matches!(
            r.append(&mut c, None, Role::User, "late"),
            Err(StoreError::Tombstoned(_))
        ));
        assert!(matches!(
            r.start("c1", None),
            Err(StoreError::Tombstoned(_))
        ));
        r.settle("c1").unwrap();
        assert!(matches!(
            r.start("c1", Some(Scope::Private)),
            Err(StoreError::Tombstoned(_))
        ));
        assert!(matches!(
            r.set_meta(&c, "t", None, None),
            Err(StoreError::Tombstoned(_))
        ));
        // The database refuses it too on this crate's connections (triggers; REPLACE is refused by
        // recursive_triggers, which every `Store` connection sets). Other connections must go
        // through `Store`.
        let conn = r.store().unwrap().connection();
        assert!(conn
            .execute("INSERT INTO conversations VALUES ('c1', 'standard')", [])
            .is_err());
        drop(r);
        // And after a restart.
        let mut r = Recorder::new(&dir, true);
        assert!(matches!(
            r.start("c1", None),
            Err(StoreError::Tombstoned(_))
        ));
        assert!(r.load("c1").unwrap().is_none());
        assert!(r.start("other", None).is_ok());
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rebuild_after_purge_has_no_deleted_node() {
        let dir = scratch("rebuild");
        let mut r = Recorder::new(&dir, true);
        marked(&mut r, "c1");
        let keep = build(&mut r, "c2");
        assert!(r.remove("c1").unwrap());
        r.settle("c1").unwrap();
        drop(r);
        let mut r = Recorder::new(&dir, true);
        let again = r.load("c2").unwrap().unwrap();
        assert_eq!(again.graph(), keep.graph());
        assert_eq!(again.sent(), keep.sent());
        for n in 0..again.graph().len() as u64 {
            let node = again.graph().get(n).unwrap();
            assert!(!format!("{node:?}").contains(MARKER));
        }
        assert!(r.load("c1").unwrap().is_none());
        let live: i64 = r
            .store()
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(live as usize, keep.graph().len());
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn blocked_truncate_is_best_effort_and_settle_retries() {
        let dir = scratch("blocked");
        let mut r = Recorder::new(&dir, true);
        marked(&mut r, "c1");
        assert!(r.remove("c1").unwrap());
        // Another connection holds a read transaction on the WAL.
        let reader = rusqlite::Connection::open(dir.join(DB_FILE)).unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM events;")
            .unwrap();
        assert!(matches!(r.settle("c1"), Err(StoreError::CheckpointBlocked)));
        // Rows are gone already; a fresh open does not fail and finishes nothing it cannot.
        let n: i64 = r
            .store()
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        let again = Store::open(&dir).unwrap();
        drop(again);
        reader.execute_batch("COMMIT").unwrap();
        drop(reader);
        r.settle("c1").unwrap();
        let wal = std::fs::metadata(dir.join(format!("{DB_FILE}-wal"))).unwrap();
        assert_eq!(wal.len(), 0);
        assert!(!contains(&dir_bytes(&dir), MARKER.as_bytes()));
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn many_overflow_conversations_leave_no_deleted_marker() {
        let dir = scratch("stress");
        let mut r = Recorder::new(&dir, true);
        let m = |i: usize| format!("zq-stress-{i:04}-8c1e5a");
        let mut keep = Vec::new();
        for i in 0..200 {
            let id = format!("c{i}");
            let mut c = r.start(&id, None).unwrap();
            let filler = "x".repeat(9000);
            let a = r
                .append(
                    &mut c,
                    None,
                    Role::User,
                    &format!("{} {filler} {}", m(i), m(i)),
                )
                .unwrap();
            r.append(
                &mut c,
                Some(a),
                Role::Assistant,
                &format!("{filler} {}", m(i)),
            )
            .unwrap();
            for v in 0..3 {
                let t = format!("{} v{v} {}", m(i), "t".repeat(40 * (v + 1)));
                r.set_meta(&c, &t, Some(&format!("f-{}", m(i))), Some(&m(i)))
                    .unwrap();
            }
            keep.push(c);
        }
        let all = dir_bytes(&dir);
        for i in 0..200 {
            assert!(contains(&all, m(i).as_bytes()), "control {i}");
        }
        for i in (0..200).filter(|i| i % 2 == 0) {
            let id = format!("c{i}");
            assert!(r.remove(&id).unwrap());
            r.settle(&id).unwrap();
        }
        let all = dir_bytes(&dir);
        for i in 0..200 {
            let found = contains(&all, m(i).as_bytes());
            assert_eq!(found, i % 2 == 1, "marker {i} found={found}");
        }
        drop(r);
        let all = dir_bytes(&dir);
        for i in 0..200 {
            assert_eq!(contains(&all, m(i).as_bytes()), i % 2 == 1, "closed {i}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sent_resolve_and_meta_refuse_a_tombstoned_id() {
        let dir = scratch("tomb-sent");
        let mut r = Recorder::new(&dir, true);
        let mut c = r.start("c1", None).unwrap();
        let a = r.append(&mut c, None, Role::User, "hi").unwrap();
        r.record_sent(&mut c, a, &[a], Delivery::HubSent).unwrap();
        assert!(r.remove("c1").unwrap());
        for settled in [false, true] {
            if settled {
                r.settle("c1").unwrap();
            }
            assert!(matches!(
                r.record_sent(&mut c, a, &[a], Delivery::ProviderConfirmed),
                Err(StoreError::Tombstoned(_))
            ));
            assert!(matches!(
                r.resolve_scope(&mut c, Scope::HistoryOnly),
                Err(StoreError::Tombstoned(_))
            ));
        }
        // The database guards sent_delivery too (before the settle).
        let dir2 = scratch("tomb-sent-raw");
        let mut r2 = Recorder::new(&dir2, true);
        let mut c2 = r2.start("d1", None).unwrap();
        let a2 = r2.append(&mut c2, None, Role::User, "hi").unwrap();
        r2.record_sent(&mut c2, a2, &[a2], Delivery::HubSent)
            .unwrap();
        assert!(r2.remove("d1").unwrap());
        let conn = r2.store().unwrap().connection();
        assert!(conn
            .execute(
                "INSERT INTO sent_delivery (sent_seq, delivery) VALUES (1, 'provider_confirmed')",
                []
            )
            .is_err());
        drop(r);
        drop(r2);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&dir2).unwrap();
    }

    #[test]
    fn remove_of_a_private_or_unknown_id_writes_nothing() {
        let dir = scratch("remove-private");
        let mut r = Recorder::new(&dir, true);
        let mut p = r.start("p1", Some(Scope::Private)).unwrap();
        r.append(&mut p, None, Role::User, &format!("secret {MARKER}"))
            .unwrap();
        assert!(!r.remove("p1").unwrap(), "no database file yet");
        assert!(!dir.join(DB_FILE).exists());
        // With a database present, an id it never stored still gets no tombstone.
        marked(&mut r, "s1");
        assert!(!r.remove("p1").unwrap());
        assert!(!r.remove("never").unwrap());
        let t: i64 = r
            .store()
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM tombstones", [], |r| r.get(0))
            .unwrap();
        assert_eq!(t, 0);
        assert!(r.remove("s1").unwrap());
        r.settle("s1").unwrap();
        assert!(!contains(&dir_bytes(&dir), MARKER.as_bytes()));
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ----- L4: the unknown-outcome guard (#2117) as inert data -----

    fn open_rec(key: &str, turn: Option<NodeId>) -> Record {
        Record::Open {
            key: key.into(),
            turn,
            class: "file".into(),
            target: format!("src\\a.txt {MARKER}"),
            detail: format!("write 12 bytes {MARKER}"),
        }
    }

    #[test]
    fn guard_facts_round_trip_through_sqlite() {
        let dir = scratch("guard-roundtrip");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        assert!(r.record_guard(&mut c, open_rec("t1", Some(0))).unwrap());
        assert!(r.record_guard(&mut c, open_rec("t2", None)).unwrap());
        assert!(r
            .record_guard(
                &mut c,
                Record::ModeBack {
                    back: Some("acceptEdits".into()),
                    name: None
                }
            )
            .unwrap());
        assert_eq!(r.record_unasked(&mut c, "t3", &["t1".into()]).unwrap(), 2);
        assert!(r.clear_guard(&mut c, "t2", ClearWhy::NotDone).unwrap());
        // Repeats change nothing, in memory or in the file.
        assert!(!r.record_guard(&mut c, open_rec("t1", Some(0))).unwrap());
        assert_eq!(r.record_unasked(&mut c, "t3", &["t1".into()]).unwrap(), 0);
        assert!(!r.clear_guard(&mut c, "t2", ClearWhy::Done).unwrap());
        let rows: i64 = r
            .store()
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM guard_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows as usize, c.guards().len());
        assert!(c.is_durable());
        let loaded = r.load("g1").unwrap().unwrap();
        assert_eq!(loaded.guards(), c.guards());
        assert_eq!(loaded, c);
        let open = loaded.guards().open();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].key, "t1");
        assert!(loaded.guards().is_stopped("t1"));
        assert_eq!(loaded.guards().cleared_why("t2"), Some(ClearWhy::NotDone));
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_guard_open_at_a_crash_comes_back_open_and_nothing_clears_it() {
        let dir = scratch("guard-crash");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        r.record_guard(&mut c, open_rec("t1", Some(1))).unwrap();
        // The process is gone: no shutdown, no clear, nothing after the open record. (The old
        // recorder is only kept so Windows lets the folder be removed at the end; it is never
        // used again.)
        let dead = r;
        for _ in 0..3 {
            let mut r = Recorder::new(&dir, true);
            let l = r.load("g1").unwrap().unwrap();
            assert!(l.guards().is_open("t1"), "a restart never clears a guard");
            assert!(!l.guards().is_stopped("t1"));
            assert_eq!(l.guards().len(), 1);
            // Even a settle of some other conversation, a list and a second open leave it be.
            let _ = r.list().unwrap();
            drop(Store::open(&dir).unwrap());
        }
        drop(dead);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn guard_rows_are_append_only_and_refused_records_write_nothing() {
        let dir = scratch("guard-append");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        r.record_guard(&mut c, open_rec("t1", None)).unwrap();
        let before = c.guards().clone();
        // A clear or a stop for a guard nobody opened, and a record with no key: refused.
        for bad in [
            Record::Clear {
                key: "zz".into(),
                why: ClearWhy::Done,
            },
            Record::StoppedGuard { key: "zz".into() },
            open_rec("", None),
        ] {
            assert!(matches!(
                r.record_guard(&mut c, bad),
                Err(StoreError::Guard(_))
            ));
        }
        // One bad record in a group writes none of the group.
        assert!(r
            .record_unasked(&mut c, "t5", &["t1".into(), "zz".into()])
            .is_err());
        assert_eq!(c.guards(), &before);
        let conn = r.store().unwrap().connection();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM guard_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert!(conn
            .execute("UPDATE guard_events SET why = 'x'", [])
            .is_err());
        assert!(conn.execute("DELETE FROM guard_events", []).is_err());
        assert!(conn
            .execute(
                "INSERT OR REPLACE INTO guard_events (seq, conversation_id, kind, key)
                 VALUES (1, 'g1', 'unasked', 'k')",
                []
            )
            .is_err());
        // A turn that is not in the conversation is refused by the database.
        assert!(conn
            .execute(
                "INSERT INTO guard_events (conversation_id, kind, key, turn)
                 VALUES ('g1', 'open', 'k9', 99)",
                []
            )
            .is_err());
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn private_and_unsaved_chats_keep_guards_in_memory_only() {
        let dir = scratch("guard-private");
        let mut r = Recorder::new(&dir, true);
        let mut p = r.start("p1", Some(Scope::Private)).unwrap();
        r.append(&mut p, None, Role::User, "x").unwrap();
        assert!(r.record_guard(&mut p, open_rec("t1", None)).unwrap());
        r.record_unasked(&mut p, "t2", &["t1".into()]).unwrap();
        // The guard works in the session (open, stopped once), but nothing touched the disk.
        assert!(p.guards().is_open("t1") && p.guards().is_stopped("t1"));
        assert!(
            !dir.exists() || !dir.join(DB_FILE).exists(),
            "no database made"
        );
        // Capture off: a saved chat's guard is not written either, and the chat stays unsaved.
        let mut r2 = Recorder::new(&dir, false);
        let mut c = r2.start("s1", None).unwrap();
        r2.append(&mut c, None, Role::User, "y").unwrap();
        r2.record_guard(&mut c, open_rec("t1", None)).unwrap();
        assert!(!c.is_durable());
        assert!(!dir.join(DB_FILE).exists());
        drop((r, r2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_the_conversation_removes_its_guard_rows_and_blocks_new_ones() {
        let dir = scratch("guard-delete");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        r.record_guard(&mut c, open_rec("t1", Some(0))).unwrap();
        assert!(contains(&dir_bytes(&dir), MARKER.as_bytes()));
        assert!(r.remove("g1").unwrap());
        assert!(matches!(
            r.record_guard(&mut c, open_rec("t9", None)),
            Err(StoreError::Tombstoned(_))
        ));
        r.settle("g1").unwrap();
        let n: i64 = r
            .store()
            .unwrap()
            .connection()
            .query_row("SELECT count(*) FROM guard_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        assert!(!contains(&dir_bytes(&dir), MARKER.as_bytes()));
        assert!(r.load("g1").unwrap().is_none());
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_saved_chat_with_an_unsaved_guard_cannot_be_rescoped() {
        let dir = scratch("guard-rescope");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        r.set_capture(false);
        r.record_guard(&mut c, open_rec("t1", None)).unwrap();
        r.set_capture(true);
        assert!(!c.is_durable());
        assert!(matches!(
            r.resolve_scope(&mut c, Scope::HistoryOnly),
            Err(StoreError::ScopeBlocked(_))
        ));
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The legacy file's shape: t1 opened, answered (`guard_clear`), and a later `unasked` still
    /// names it; t2 is stopped but its step was never a guard; the one `guard` line left standing is its single ModeBack (a later `mode` line would have
    /// cancelled it, and then none is sent).
    fn legacy_shaped() -> Vec<Record> {
        vec![
            open_rec("t1", Some(0)),
            open_rec("t3", Some(0)),
            Record::Clear {
                key: "t1".into(),
                why: ClearWhy::Answered,
            },
            Record::ModeBack {
                back: Some("acceptEdits".into()),
                name: None,
            },
            Record::Unasked { tool: "t7".into() },
            Record::StoppedGuard { key: "t1".into() },
            Record::StoppedGuard { key: "t2".into() },
        ]
    }

    #[test]
    fn import_is_idempotent_tolerant_and_keeps_the_rest() {
        let dir = scratch("guard-import");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        let n = r.import_guard_records(&mut c, legacy_shaped()).unwrap();
        // Only the stop for t2 (never opened) is skipped; the stop naming the cleared t1 is kept.
        assert_eq!((n.added, n.repeats, n.skipped), (6, 0, 1));
        let g = c.guards();
        assert!(!g.is_open("t1") && g.is_stopped("t1"));
        assert!(g.is_open("t3"));
        assert_eq!(
            g.mode_back().map(|(b, _)| b.as_deref()),
            Some(Some("acceptEdits"))
        );
        // Re-import: nothing changes, in memory or in the file.
        let rows = |r: &mut Recorder| -> i64 {
            r.store()
                .unwrap()
                .connection()
                .query_row("SELECT count(*) FROM guard_events", [], |r| r.get(0))
                .unwrap()
        };
        let before = rows(&mut r);
        let again = r.import_guard_records(&mut c, legacy_shaped()).unwrap();
        assert_eq!((again.added, again.skipped), (0, 1));
        assert_eq!(rows(&mut r), before);
        assert_eq!(r.load("g1").unwrap().unwrap().guards(), c.guards());
        // The strict API still refuses the orphan stop.
        assert!(r
            .record_guard(&mut c, Record::StoppedGuard { key: "t2".into() })
            .is_err());
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unreadable_guard_row_never_makes_the_chat_unopenable() {
        let dir = scratch("guard-bad-rows");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        r.record_guard(&mut c, open_rec("t1", Some(0))).unwrap();
        r.record_guard(&mut c, open_rec("t2", None)).unwrap();
        r.clear_guard(&mut c, "t2", ClearWhy::Done).unwrap();
        {
            let conn = r.store().unwrap().connection();
            conn.execute_batch("PRAGMA ignore_check_constraints = ON")
                .unwrap();
            for sql in [
                // A clear whose reason this build does not know: it must not clear.
                "INSERT INTO guard_events (conversation_id, kind, key, why) VALUES ('g1', 'clear', 't1', 'later')",
                // A kind from some later build, and a row with no key.
                "INSERT INTO guard_events (conversation_id, kind, key) VALUES ('g1', 'rerun', 't1')",
                "INSERT INTO guard_events (conversation_id, kind) VALUES ('g1', 'stopped_guard')",
            ] {
                conn.execute(sql, []).unwrap();
            }
            conn.execute_batch("PRAGMA ignore_check_constraints = OFF")
                .unwrap();
        }
        let l = r.load("g1").unwrap().unwrap();
        assert!(l.guards_unread());
        assert!(
            l.guards().is_open("t1"),
            "an unreadable clear leaves it open"
        );
        assert!(!l.guards().is_open("t2"));
        assert_eq!(l.graph().len(), 2, "the text is all there");
        // A saved chat with unread rows can still be rescoped (they are in the file, not unsaved).
        let mut l = l;
        r.resolve_scope(&mut l, Scope::HistoryOnly).unwrap();
        assert!(!c.guards_unread());
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mode_back_is_idempotent_in_the_store() {
        let dir = scratch("guard-modeback");
        let mut r = Recorder::new(&dir, true);
        let mut c = marked(&mut r, "g1");
        let m = Record::ModeBack {
            back: Some("a".into()),
            name: Some("A".into()),
        };
        assert!(r.record_guard(&mut c, m.clone()).unwrap());
        assert!(!r.record_guard(&mut c, m).unwrap());
        assert_eq!(c.guards().len(), 1);
        drop(r);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
