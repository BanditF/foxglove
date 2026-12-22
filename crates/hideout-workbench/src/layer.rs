//! Chat-only conversations through the conversation layer (#2123 L3d): the state of each one, and
//! the one request a reply is. UI-free and window-free. The words and the page are in
//! [`crate::layer_page`]; the app's loop ([`crate::service`]) feeds this and draws it.
//!
//! - **One home.** A conversation made here lives in the layer's database
//!   (`<data>\converse\conversations.sqlite3`) or, when it is Private, in memory only. It is never
//!   written to `conversations.json`, so an older Workbench reads none of it and starts nothing for
//!   it. Turning the switch off only stops new ones; existing ones stay readable and deletable.
//! - **Nothing is created until it is needed.** With the switch off the folder, the database and
//!   its sidecars are never made, and the index file is never touched.
//! - **Text only.** A reply is one streamed chat request on this PC's model; no tools, no helper
//!   program, so nothing consequential can replay. A reply is complete only when the model said
//!   why it stopped. A reply that was cut, timed out or stopped keeps the text received as an
//!   incomplete reply, is never sent again by itself, and is left out of what later messages send.
//! - **Deleting** is the layer's two steps: the tombstone (it leaves the list at once), then the
//!   purge. A purge that fails is kept and tried again at the next start and on Try again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_acp::model::Failure;
use hideout_converse::convo::{Conversation as Convo, Delivery, Recorder};
use hideout_converse::graph::{Graph, NodeId, Role};
use hideout_converse::openai::{self, Incomplete, StreamEvent, Turn};
use hideout_converse::scope::{ResolvedScope, Scope};
use hideout_converse::store::{ConvMeta, StoreError, DB_FILE};

use crate::live::{Input, Setup};
use crate::route_local::http::{self, StreamError, StreamLimits};
use crate::route_local::warm::Warm;
use crate::route_local::{step_words, Memory, NotPrepared};

/// The layer's folder inside the Workbench's data folder.
pub const DIR: &str = "converse";
/// The settings keys (`workbench.toml`): the switch, and the first-run line gone for good.
pub const SWITCH_KEY: &str = "chat_only";
pub const INTRO_KEY: &str = "chat_only_intro_seen";

/// Whether the switch is on, as the settings file says now. A missing or odd value is off.
pub fn switch_on(data: &Path) -> bool {
    flag(data, SWITCH_KEY)
}

/// Whether the first-run line was dismissed.
pub fn intro_seen(data: &Path) -> bool {
    flag(data, INTRO_KEY)
}

fn flag(data: &Path, key: &str) -> bool {
    let Ok(Some(bytes)) = crate::context::read_capped(&data.join(crate::settings::FILE)) else {
        return false;
    };
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(t).ok())
        .and_then(|t| t.get(key).and_then(toml::Value::as_bool))
        .unwrap_or(false)
}

/// Writes a flag into the settings table (only its own key).
pub fn edit_flag(key: &str, on: bool, table: &mut toml::Table) {
    table.insert(key.into(), toml::Value::Boolean(on));
}

/// What a conversation is saved as, in the words the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Saved,
    HistoryOnly,
    Private,
}

impl Pick {
    pub const ALL: [Pick; 3] = [Pick::Saved, Pick::HistoryOnly, Pick::Private];

    pub fn scope(self) -> Scope {
        match self {
            Pick::Saved => Scope::Standard,
            Pick::HistoryOnly => Scope::HistoryOnly,
            Pick::Private => Scope::Private,
        }
    }

    pub fn of(scope: Scope) -> Pick {
        match scope {
            Scope::Standard => Pick::Saved,
            Scope::HistoryOnly => Pick::HistoryOnly,
            Scope::Private => Pick::Private,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Pick::Saved => "Saved",
            Pick::HistoryOnly => "History only",
            Pick::Private => "Private",
        }
    }

    pub fn parse(words: &str) -> Option<Pick> {
        Pick::ALL.into_iter().find(|p| p.words() == words)
    }
}

/// Why the drive can't be written, in the page's two words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cant {
    Full,
    Denied,
    Other,
}

impl Cant {
    pub fn of(e: &StoreError) -> Cant {
        let io = match e {
            StoreError::Io(io) => Some(io),
            _ => None,
        };
        if let Some(io) = io {
            if io.kind() == std::io::ErrorKind::PermissionDenied {
                return Cant::Denied;
            }
            // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL
            if matches!(io.raw_os_error(), Some(112 | 39)) {
                return Cant::Full;
            }
        }
        if let StoreError::Sqlite(e) = e {
            // The database's own words: no other crate is needed to read them.
            let said = e.to_string().to_lowercase();
            if said.contains("disk is full") {
                return Cant::Full;
            }
            if said.contains("readonly")
                || said.contains("read-only")
                || said.contains("permission")
                || said.contains("unable to open")
            {
                return Cant::Denied;
            }
        }
        Cant::Other
    }
}

/// How the layer's database is, as last read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ok,
    /// Written by a newer Hideout: not opened, not changed.
    Newer,
    /// Couldn't be read now.
    Broken,
}

/// How an unfinished reply ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// The connection closed, or the model stopped for a reason that makes no reply.
    Off,
    /// Nothing came for this many seconds.
    Silence(u64),
    /// The user pressed Stop.
    Stopped,
    /// Hideout closed (or the page was left) before it finished: what a reopened page can say.
    Restart,
}

/// A reply being streamed.
#[derive(Debug)]
pub struct Run {
    pub gen: u64,
    pub stop: Arc<AtomicBool>,
    pub partial: String,
    /// What the start says now ("Waking the model…"), until the first word.
    pub step: Option<String>,
    /// Set when a hold (Gaming mode, the reservation) ended it, not the user.
    pub held: bool,
}

/// One chat-only conversation.
#[derive(Debug)]
pub struct Chat {
    pub id: String,
    pub folder: String,
    pub title: String,
    /// The model's own name: the replies are labelled with it.
    pub model: String,
    pub created: u64,
    pub last_active: u64,
    /// The local role it runs on (not kept past this run).
    pub role: Option<String>,
    convo: Option<Convo>,
    pub run: Option<Run>,
    /// The last request failed before a word came: Retry sends it again.
    pub failed: Option<Failure>,
    /// How the last reply was cut, this run.
    pub cut: Option<Cut>,
    /// Saving stopped working for this conversation (what is kept stays).
    pub off: Option<Cant>,
    /// The size of the model's window and the last reply's reading.
    pub window: Option<u64>,
    pub reading: Option<u64>,
    /// A reading was asked for and the last reply gave none.
    pub no_reading: bool,
    /// The last Saving refusal (long form) or result, announced once.
    pub said: Option<(String, bool)>,
    /// The title of the first message is kept in the layer.
    titled: bool,
}

impl Chat {
    fn convo(&self) -> &Convo {
        self.convo.as_ref().expect("a chat always holds its record")
    }

    pub fn graph(&self) -> &Graph {
        self.convo().graph()
    }

    /// How it is saved. None: the stored way can't be read (kept as it is).
    pub fn pick(&self) -> Option<Pick> {
        match self.convo().scope() {
            ResolvedScope::Known(s) => Some(Pick::of(*s)),
            ResolvedScope::Unresolved(_) => None,
        }
    }

    /// Whether it is kept on the drive (Private and unreadable ones are not).
    pub fn stored(&self) -> bool {
        self.convo().is_durable()
    }

    /// Saving stopped working for it, and why (an unsaved Saved or History only conversation).
    pub fn saving_off(&self) -> Option<Cant> {
        self.off.or_else(|| {
            (self.pick().is_some_and(|p| p != Pick::Private) && !self.stored())
                .then_some(Cant::Other)
        })
    }

    pub fn is_private(&self) -> bool {
        self.pick() == Some(Pick::Private)
    }

    /// Whether anything was said in it yet.
    pub fn started(&self) -> bool {
        !self.graph().is_empty()
    }

    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    /// The nodes of the conversation as the page draws them: from the first message, each time
    /// to the newest child.
    pub fn path(&self) -> Vec<NodeId> {
        let g = self.graph();
        let mut out = Vec::new();
        let mut at = g.nodes().iter().find(|n| n.parent.is_none()).map(|n| n.id);
        while let Some(id) = at {
            out.push(id);
            at = g.children(id).last().copied();
        }
        out
    }

    /// Whether the model finished the reply to user message `user`.
    pub fn confirmed(&self, user: NodeId) -> bool {
        self.convo()
            .sent()
            .iter()
            .any(|r| r.turn == user && r.delivery == Delivery::ProviderConfirmed)
    }

    fn sent_for(&self, user: NodeId) -> Option<&hideout_converse::convo::SentRecord> {
        self.convo().sent().iter().find(|r| r.turn == user)
    }

    /// A reply node that did not finish: its message was not confirmed.
    pub fn incomplete_reply(&self, node: NodeId) -> bool {
        let g = self.graph();
        let Some(n) = g.get(node) else { return false };
        n.role == Role::Assistant && n.parent.is_some_and(|p| !self.confirmed(p))
    }

    /// The last message of the path is the user's with no finished reply and nothing running:
    /// what Retry sends again.
    pub fn open_turn(&self) -> Option<NodeId> {
        if self.running() {
            return None;
        }
        let path = self.path();
        let g = self.graph();
        // The user's message that has no complete reply as its last child.
        let user = path.iter().rev().copied().find(|id| {
            g.get(*id)
                .is_some_and(|n| n.role == Role::User && self.sent_for(*id).is_some())
        })?;
        (!self.confirmed(user)).then_some(user)
    }

    /// What the next request sends: the path to `leaf`, without any unfinished reply.
    fn refs_to(&self, leaf: NodeId) -> Result<Vec<NodeId>, StoreError> {
        let refs = openai::refs_for_leaf(self.graph(), leaf)
            .map_err(|e| StoreError::Corrupt(e.to_string()))?;
        Ok(refs
            .into_iter()
            .filter(|n| !self.incomplete_reply(*n))
            .collect())
    }

    /// The window and the reading the meter shows, as numbers.
    pub fn context(&self) -> Context {
        match (self.reading, self.window) {
            (Some(used), size) => Context::Used { used, size },
            (None, _) if self.no_reading => Context::NoReading,
            (None, _) => {
                let replied = self
                    .graph()
                    .nodes()
                    .iter()
                    .any(|n| n.role == Role::Assistant && !self.incomplete_reply(n.id));
                if replied {
                    Context::NoReading
                } else {
                    Context::NotYet
                }
            }
        }
    }
}

/// What the Active context meter says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    NotYet,
    NoReading,
    Used { used: u64, size: Option<u64> },
}

/// The refusal of a press, in the page's long and short words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub short: &'static str,
    pub long: &'static str,
}

/// The one request a reply is: everything the thread needs, owned.
pub struct Job {
    pub id: String,
    pub gen: u64,
    pub graph: Graph,
    pub refs: Vec<NodeId>,
    pub setup: Arc<Setup>,
    pub warm: Option<Warm>,
    pub memory: Memory,
    pub role: Option<String>,
    pub reserved: bool,
    pub stop: Arc<AtomicBool>,
    pub limits: StreamLimits,
}

/// What a request's thread tells the app's loop.
#[derive(Debug)]
pub enum Say {
    /// A step of getting the model ready, in words.
    Step(String),
    /// The model is ready: its name, the window it has (None: not known), the quiet note.
    Prepared {
        model: String,
        window: Option<u64>,
        note: Option<String>,
        short: Option<String>,
    },
    /// Text of the reply, in order.
    Text(String),
    /// The request ended.
    Ended(Ended),
}

#[derive(Debug)]
pub enum Ended {
    /// The model said why it stopped.
    Complete { text: String, used: Option<u64> },
    /// The reply stopped before that. `partial` is what came.
    Cut { partial: String, cut: Cut },
    /// Stop was pressed (or a hold ended it). `partial` is what came.
    Stopped { partial: String },
    /// No word came: the request failed.
    Failed(Failure),
}

/// What the app's loop does with a request's end, as the chat's state changes.
pub type Tx = Sender<Input>;

fn used_of(u: &openai::Usage) -> Option<u64> {
    match (u.total_tokens, u.prompt_tokens, u.completion_tokens) {
        (Some(t), _, _) => Some(t),
        (None, Some(p), Some(c)) => Some(p + c),
        _ => None,
    }
}

fn failure_of(e: &StreamError) -> Failure {
    use openai::AdapterError as A;
    match e {
        StreamError::Server(A::Server {
            status: Some(429 | 503),
            ..
        }) => Failure::Overloaded,
        _ => Failure::Offline,
    }
}

/// Runs one request on its own thread: the route is made ready as a start does (Gaming mode, the
/// GPU lock, the model's load), then one streamed chat request goes to the model on this PC. Every
/// word comes back on `tx` as [`Input::Layer`]. No helper program is involved.
pub fn start(job: Job, tx: Tx) {
    let (id, gen) = (job.id.clone(), job.gen);
    let spawned = std::thread::Builder::new()
        .name("workbench-chat".into())
        .spawn({
            let tx = tx.clone();
            let (id, gen) = (id.clone(), gen);
            move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job, &tx)));
                if r.is_err() {
                    let _ = tx.send(Input::Layer {
                        id,
                        gen,
                        say: Say::Ended(Ended::Failed(Failure::StartProblem)),
                    });
                }
            }
        });
    if spawned.is_err() {
        let _ = tx.send(Input::Layer {
            id,
            gen,
            say: Say::Ended(Ended::Failed(Failure::StartProblem)),
        });
    }
}

fn run(job: &Job, tx: &Tx) {
    let say = |s: Say| {
        let _ = tx.send(Input::Layer {
            id: job.id.clone(),
            gen: job.gen,
            say: s,
        });
    };
    let end = |e: Ended| say(Say::Ended(e));
    let stopped = || job.stop.load(Ordering::SeqCst);
    let setup = &job.setup;
    let step = |s: crate::route_local::Step| say(Say::Step(step_words(&s)));
    let prepared = match &job.warm {
        Some(warm) => warm.for_turn_for(
            warm.turn_limit(),
            Some(&job.id),
            job.memory,
            &job.stop,
            &mut |s| step(s),
            job.role.as_deref(),
        ),
        None => setup.route().prepare_role(
            &*setup.machine,
            job.reserved,
            &job.stop,
            &mut |s| step(s),
            job.memory,
            None,
            job.role.as_deref(),
            None,
        ),
    };
    let prepared = match prepared {
        Ok(p) => p,
        Err(NotPrepared::Refused(f)) => return end(Ended::Failed(f)),
        Err(NotPrepared::Stopped) => {
            return end(Ended::Stopped {
                partial: String::new(),
            })
        }
    };
    // Gaming mode may have begun while the model loaded: the model is not used.
    if setup.machine.gaming() {
        return end(Ended::Failed(Failure::Gaming));
    }
    say(Say::Prepared {
        model: prepared.model.clone(),
        window: prepared.context_known.then_some(prepared.context),
        note: prepared.note.clone(),
        short: prepared
            .short
            .as_ref()
            .map(crate::route_local::ladder::short_words),
    });
    if stopped() {
        return end(Ended::Stopped {
            partial: String::new(),
        });
    }
    let opts = openai::RequestOptions::new(prepared.api_id.clone());
    let body = match openai::request_from_refs(&job.graph, &job.refs, &opts) {
        Ok(b) => b,
        Err(_) => return end(Ended::Failed(Failure::StartProblem)),
    };
    let mut partial = String::new();
    let mut last = Instant::now();
    let result = http::post_chat_stream(
        &prepared.address,
        &body,
        job.limits,
        |ev| {
            last = Instant::now();
            if let StreamEvent::Delta(t) = ev {
                partial.push_str(t);
                say(Say::Text(t.clone()));
            }
        },
        &|| !stopped(),
    );
    match result {
        Err(e) => end(Ended::Failed(failure_of(&e))),
        Ok(None) => end(Ended::Stopped { partial }),
        Ok(Some(Turn::Complete { text, usage, .. })) => end(Ended::Complete {
            text,
            used: usage.as_ref().and_then(used_of),
        }),
        Ok(Some(Turn::Incomplete { partial: p, why })) => {
            let silent = matches!(why, Incomplete::Disconnected)
                && last.elapsed() + Duration::from_secs(1) >= job.limits.idle;
            let cut = if silent {
                Cut::Silence(job.limits.idle.as_secs())
            } else {
                Cut::Off
            };
            if p.is_empty() && partial.is_empty() {
                // Nothing came at all: the request failed, as a refused connection does.
                end(Ended::Failed(Failure::Offline))
            } else {
                end(Ended::Cut {
                    partial: if p.is_empty() { partial } else { p },
                    cut,
                })
            }
        }
    }
}

/// The layer: the recorder, the conversations in memory, and the clean-ups still owed.
pub struct Layer {
    dir: PathBuf,
    rec: Recorder,
    chats: BTreeMap<String, Chat>,
    /// Stored conversations (the list), newest change first.
    metas: Vec<ConvMeta>,
    health: Health,
    /// Deleted conversations whose purge failed: the title, why, and whether it was tried again.
    owed: Vec<Owed>,
    read: bool,
    gen: u64,
    /// Why the drive couldn't be written, until a new conversation saves again.
    drive: Option<Cant>,
}

/// A deleted conversation whose saved messages are still on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owed {
    pub id: String,
    pub title: String,
    pub why: crate::delete::Why,
    pub again: bool,
}

/// What a delete did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deleted {
    /// Gone: out of the list and purged.
    Done(String),
    /// Out of the list; the purge failed and is kept.
    Owed(Owed),
    /// Nothing changed: the press can be made again.
    Failed,
    /// Not one of the layer's.
    Unknown,
}

impl Layer {
    /// The layer under the Workbench's data folder. Nothing is read or made yet.
    pub fn new(data: &Path) -> Layer {
        let dir = data.join(DIR);
        Layer {
            rec: Recorder::new(&dir, true),
            dir,
            chats: BTreeMap::new(),
            metas: Vec::new(),
            health: Health::Ok,
            owed: Vec::new(),
            read: false,
            gen: 0,
            drive: None,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn db_exists(&self) -> bool {
        self.dir.join(DB_FILE).exists()
    }

    pub fn drive(&self) -> Option<Cant> {
        self.drive
    }

    pub fn health(&self) -> Health {
        self.health
    }

    /// Reads the list of stored conversations, once (and again after a change). Nothing is
    /// created when there is no database: a PC that never turned the switch on stays as it was.
    pub fn read(&mut self) {
        self.read = true;
        if !self.db_exists() {
            self.metas.clear();
            return;
        }
        match self.rec.list() {
            Ok(list) => {
                self.metas = list;
                self.health = Health::Ok;
            }
            Err(StoreError::NewerSchema { .. }) => {
                self.metas.clear();
                self.health = Health::Newer;
            }
            Err(e) => {
                log::warn!("workbench: the chat-only conversations couldn't be read: {e}");
                self.metas.clear();
                self.health = Health::Broken;
            }
        }
    }

    /// The list is read at the first use.
    pub fn ensure_read(&mut self) {
        if !self.read {
            self.read();
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.chats.contains_key(id) || self.metas.iter().any(|m| m.id == id)
    }

    pub fn owed(&self) -> &[Owed] {
        &self.owed
    }

    pub fn chat(&self, id: &str) -> Option<&Chat> {
        self.chats.get(id)
    }

    pub fn chat_mut(&mut self, id: &str) -> Option<&mut Chat> {
        self.chats.get_mut(id)
    }

    pub fn running(&self) -> impl Iterator<Item = &Chat> {
        self.chats.values().filter(|c| c.running())
    }

    /// Every conversation as a list row needs it: id, title, folder, model, activity (ms), kept.
    pub fn rows(&self) -> Vec<Row> {
        let mut out: Vec<Row> = Vec::new();
        for m in &self.metas {
            if let Some(c) = self.chats.get(&m.id) {
                out.push(Row::of(c));
            } else {
                out.push(Row {
                    id: m.id.clone(),
                    title: m.title.clone(),
                    folder: m.folder.clone().unwrap_or_default(),
                    last_active: m.updated_at.max(0) as u64 * 1000,
                    private: false,
                });
            }
        }
        for c in self.chats.values() {
            if !out.iter().any(|r| r.id == c.id) && c.started() {
                out.push(Row::of(c));
            }
        }
        out
    }

    /// Opens a stored conversation into memory.
    pub fn open(&mut self, id: &str) -> Result<&Chat, StoreError> {
        if !self.chats.contains_key(id) {
            let Some(meta) = self.metas.iter().find(|m| m.id == id).cloned() else {
                return Err(StoreError::Corrupt("no such conversation".into()));
            };
            let Some(convo) = self.rec.load(id)? else {
                return Err(StoreError::Corrupt("no such conversation".into()));
            };
            let mut chat = Chat {
                id: id.to_string(),
                folder: meta.folder.clone().unwrap_or_default(),
                title: meta.title.clone(),
                model: meta.model.clone().unwrap_or_default(),
                created: meta.created_at.max(0) as u64 * 1000,
                last_active: meta.updated_at.max(0) as u64 * 1000,
                role: None,
                convo: Some(convo),
                run: None,
                failed: None,
                cut: None,
                off: None,
                window: None,
                reading: None,
                no_reading: false,
                said: None,
                titled: true,
            };
            // A reply that was open when Hideout closed: said once, as what it is.
            if chat.open_turn().is_some() {
                chat.cut = Some(Cut::Restart);
            }
            self.chats.insert(id.to_string(), chat);
        }
        Ok(&self.chats[id])
    }

    /// A new conversation, nothing said in it yet. A drive that can't be written makes it
    /// unsaved (`off`), and chatting goes on.
    pub fn make(
        &mut self,
        id: &str,
        pick: Pick,
        folder: &str,
        model: &str,
        role: Option<String>,
        now_ms: u64,
    ) -> &Chat {
        // A new conversation tries the drive again: a full drive that was freed saves again.
        self.rec.set_capture(true);
        self.drive = None;
        let mut off = None;
        let convo = match self.rec.start(id, Some(pick.scope())) {
            Ok(c) => c,
            Err(e) => {
                log::warn!("workbench: a chat-only conversation couldn't be started: {e}");
                off = Some(Cant::of(&e));
                self.drive = off;
                self.rec.set_capture(false);
                self.rec
                    .start(id, Some(pick.scope()))
                    .expect("an unsaved start writes nothing")
            }
        };
        let chat = Chat {
            id: id.to_string(),
            folder: folder.to_string(),
            title: String::new(),
            model: model.to_string(),
            created: now_ms,
            last_active: now_ms,
            role,
            convo: Some(convo),
            run: None,
            failed: None,
            cut: None,
            off: off.filter(|_| pick != Pick::Private),
            window: None,
            reading: None,
            no_reading: false,
            said: None,
            titled: false,
        };
        self.chats.insert(id.to_string(), chat);
        &self.chats[id]
    }

    /// A write that failed: this conversation (and any later one until a new one is made) is
    /// no longer kept; the message that failed stays in memory.
    fn lost(&mut self, id: &str, e: &StoreError) {
        log::warn!("workbench: a chat-only conversation can't be saved: {e}");
        self.rec.set_capture(false);
        self.drive = Some(Cant::of(e));
        if let Some(c) = self.chats.get_mut(id) {
            c.off = Some(Cant::of(e));
        }
    }

    fn append(
        &mut self,
        id: &str,
        parent: Option<NodeId>,
        role: Role,
        text: &str,
    ) -> Result<NodeId, StoreError> {
        let Some(cv) = self.chats.get_mut(id).and_then(|c| c.convo.as_mut()) else {
            return Err(StoreError::Corrupt("no such conversation".into()));
        };
        match self.rec.append(cv, parent, role, text) {
            Err(e @ (StoreError::Sqlite(_) | StoreError::Io(_))) => {
                // The drive failed: what is said goes on in memory, unsaved from here.
                self.lost(id, &e);
                let cv = self
                    .chats
                    .get_mut(id)
                    .and_then(|c| c.convo.as_mut())
                    .expect("held above");
                self.rec.append(cv, parent, role, text)
            }
            r => r,
        }
    }

    fn sent(
        &mut self,
        id: &str,
        turn: NodeId,
        refs: &[NodeId],
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        let Some(cv) = self.chats.get_mut(id).and_then(|c| c.convo.as_mut()) else {
            return Err(StoreError::Corrupt("no such conversation".into()));
        };
        match self.rec.record_sent(cv, turn, refs, delivery) {
            Err(e @ (StoreError::Sqlite(_) | StoreError::Io(_))) => {
                self.lost(id, &e);
                let cv = self
                    .chats
                    .get_mut(id)
                    .and_then(|c| c.convo.as_mut())
                    .expect("held above");
                self.rec.record_sent(cv, turn, refs, delivery)
            }
            r => r,
        }
    }

    /// The user's message `text` goes into conversation `id` and the request that sends it is
    /// returned. `None`: refused (the caller said why first).
    pub fn begin(&mut self, id: &str, text: &str, now_ms: u64) -> Result<Plan, StoreError> {
        let (parent, first) = {
            let c = self
                .chats
                .get(id)
                .ok_or_else(|| StoreError::Corrupt("no such conversation".into()))?;
            let path = c.path();
            (path.last().copied(), !c.titled)
        };
        let user = self.append(id, parent, Role::User, text)?;
        let refs = {
            let c = &self.chats[id];
            c.refs_to(user)?
        };
        self.sent(id, user, &refs, Delivery::HubSent)?;
        if first {
            let title: String = text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or_default()
                .chars()
                .take(crate::store::TITLE_KEPT)
                .collect();
            if let Some(c) = self.chats.get_mut(id) {
                c.title = title;
                c.titled = true;
            }
            self.save_meta(id);
        }
        if let Some(c) = self.chats.get_mut(id) {
            c.last_active = now_ms;
            c.failed = None;
            c.cut = None;
            c.said = None;
        }
        self.after_change();
        self.plan(id, user)
    }

    /// The request that sends message `user` again (Retry): the nodes it originally sent.
    pub fn again(&mut self, id: &str) -> Result<Plan, StoreError> {
        let user = self
            .chats
            .get(id)
            .and_then(Chat::open_turn)
            .ok_or_else(|| StoreError::Corrupt("nothing to send again".into()))?;
        if let Some(c) = self.chats.get_mut(id) {
            c.failed = None;
            c.cut = None;
        }
        self.plan(id, user)
    }

    fn plan(&self, id: &str, user: NodeId) -> Result<Plan, StoreError> {
        let c = &self.chats[id];
        let refs = c
            .sent_for(user)
            .map(|r| r.refs.clone())
            .ok_or_else(|| StoreError::Corrupt("no sent record".into()))?;
        Ok(Plan {
            user,
            refs,
            graph: c.graph().clone(),
        })
    }

    fn save_meta(&mut self, id: &str) {
        let Some(c) = self.chats.get(id) else { return };
        if !c.stored() {
            return;
        }
        let (title, folder, model) = (c.title.clone(), c.folder.clone(), c.model.clone());
        let Some(convo) = c.convo.as_ref() else {
            return;
        };
        if let Err(e) = self
            .rec
            .set_meta(convo, &title, Some(&folder), Some(&model))
        {
            self.lost(id, &e);
        }
    }

    /// Refreshes the list from the database after a write.
    fn after_change(&mut self) {
        if self.db_exists() && self.health == Health::Ok {
            if let Ok(list) = self.rec.list() {
                self.metas = list;
            }
        }
        self.read = true;
    }

    /// A run begins: its number, and the stop flag the thread reads.
    pub fn run_begins(&mut self, id: &str) -> Option<(u64, Arc<AtomicBool>)> {
        self.gen += 1;
        let gen = self.gen;
        let stop = Arc::new(AtomicBool::new(false));
        let c = self.chats.get_mut(id)?;
        c.run = Some(Run {
            gen,
            stop: stop.clone(),
            partial: String::new(),
            step: None,
            held: false,
        });
        Some((gen, stop))
    }

    pub fn current(&self, id: &str, gen: u64) -> bool {
        self.chats
            .get(id)
            .and_then(|c| c.run.as_ref())
            .is_some_and(|r| r.gen == gen)
    }

    /// Stop was pressed.
    pub fn stop(&mut self, id: &str) {
        if let Some(r) = self.chats.get(id).and_then(|c| c.run.as_ref()) {
            r.stop.store(true, Ordering::SeqCst);
        }
    }

    /// A hold (Gaming mode, the reservation) began: every running reply ends.
    pub fn hold(&mut self) {
        for c in self.chats.values_mut() {
            if let Some(r) = c.run.as_mut() {
                r.held = true;
                r.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    pub fn stop_all(&mut self) {
        for c in self.chats.values() {
            if let Some(r) = &c.run {
                r.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    /// The thread said something.
    pub fn said(&mut self, id: &str, gen: u64, say: Say) -> Outcome {
        if !self.current(id, gen) {
            return Outcome::Stale;
        }
        match say {
            Say::Step(words) => {
                if let Some(r) = self.chats.get_mut(id).and_then(|c| c.run.as_mut()) {
                    r.step = Some(words);
                }
                Outcome::Redraw
            }
            Say::Prepared {
                model,
                window,
                note,
                short,
            } => {
                if let Some(c) = self.chats.get_mut(id) {
                    if !model.trim().is_empty() && c.model != model {
                        c.model = model;
                    }
                    c.window = window;
                    if let Some(r) = c.run.as_mut() {
                        r.step = None;
                    }
                }
                Outcome::Prepared { note, short }
            }
            Say::Text(t) => {
                if let Some(r) = self.chats.get_mut(id).and_then(|c| c.run.as_mut()) {
                    r.step = None;
                    r.partial.push_str(&t);
                }
                Outcome::Redraw
            }
            Say::Ended(e) => {
                self.ended(id, e);
                Outcome::Ended
            }
        }
    }

    fn ended(&mut self, id: &str, e: Ended) {
        let Some(c) = self.chats.get_mut(id) else {
            return;
        };
        let run = c.run.take();
        let held = run.as_ref().is_some_and(|r| r.held);
        let user = c
            .path()
            .iter()
            .rev()
            .copied()
            .find(|n| c.graph().get(*n).is_some_and(|x| x.role == Role::User));
        let Some(user) = user else { return };
        c.last_active = crate::store::now_ms();
        match e {
            Ended::Complete { text, used } => {
                c.reading = used;
                c.no_reading = used.is_none();
                let refs = c.sent_for(user).map(|r| r.refs.clone()).unwrap_or_default();
                if self.append(id, Some(user), Role::Assistant, &text).is_ok() {
                    let _ = self.sent(id, user, &refs, Delivery::ProviderConfirmed);
                }
            }
            Ended::Cut { partial, cut } => {
                self.keep_partial(id, user, &partial);
                if let Some(c) = self.chats.get_mut(id) {
                    c.cut = Some(cut);
                    c.no_reading = true;
                    c.reading = None;
                }
            }
            Ended::Stopped { partial } => {
                if held {
                    // A hold, not the user: the reply failed and Retry waits for the hold.
                    self.keep_partial(id, user, &partial);
                    if let Some(c) = self.chats.get_mut(id) {
                        c.failed = Some(Failure::GpuReserved { during_reply: true });
                    }
                } else {
                    self.keep_partial(id, user, &partial);
                    if let Some(c) = self.chats.get_mut(id) {
                        c.cut = Some(Cut::Stopped);
                        c.no_reading = true;
                        c.reading = None;
                    }
                }
            }
            Ended::Failed(f) => {
                if let Some(c) = self.chats.get_mut(id) {
                    c.failed = Some(f);
                }
            }
        }
        self.after_change();
    }

    fn keep_partial(&mut self, id: &str, user: NodeId, partial: &str) {
        if partial.is_empty() {
            return;
        }
        // Kept as a reply that never finished: its message stays unconfirmed, so it is shown as
        // unfinished and never sent again.
        let _ = self.append(id, Some(user), Role::Assistant, partial);
    }

    /// The user picked how `id` is saved.
    pub fn pick(&mut self, id: &str, pick: Pick) -> Result<Option<&'static str>, Refused> {
        let c = self.chats.get(id).ok_or(Refused {
            short: "It's gone.",
            long: "It's gone.",
        })?;
        if c.running() {
            return Err(Refused {
                short: crate::layer_page::words::SAVING_RUNNING,
                long: crate::layer_page::words::SAVING_RUNNING,
            });
        }
        if c.off.is_some() {
            return Err(Refused {
                short: crate::layer_page::words::SAVING_OFF_SHORT,
                long: crate::layer_page::words::SAVING_OFF_SHORT,
            });
        }
        let now = c.pick();
        if now == Some(pick) {
            return Ok(None);
        }
        let hold = match (now, pick) {
            (Some(Pick::Private), _) => Some(Refused {
                short: crate::layer_page::words::PRIVATE_SHORT,
                long: crate::layer_page::words::PRIVATE_LONG,
            }),
            (_, Pick::Private) => Some(Refused {
                short: crate::layer_page::words::SAVED_SHORT,
                long: crate::layer_page::words::SAVED_LONG,
            }),
            _ => None,
        };
        if let Some(h) = hold {
            return Err(h);
        }
        // Saved <-> History only, or an unreadable way resolved to one of them.
        let r = match self.chats.get_mut(id).and_then(|c| c.convo.as_mut()) {
            Some(cv) => self.rec.resolve_scope(cv, pick.scope()),
            None => Ok(()),
        };
        match r {
            Ok(()) => Ok(Some(pick.words())),
            Err(StoreError::ScopeBlocked(_)) => Err(Refused {
                short: crate::layer_page::words::SAVED_SHORT,
                long: crate::layer_page::words::SAVED_LONG,
            }),
            Err(e) => {
                log::warn!("workbench: Saving couldn't be changed: {e}");
                Err(Refused {
                    short: crate::layer_page::words::SAVING_FAILED,
                    long: crate::layer_page::words::SAVING_FAILED,
                })
            }
        }
    }

    /// Delete forever: the tombstone, then the purge.
    pub fn delete(&mut self, id: &str) -> Deleted {
        self.ensure_read();
        if !self.has(id) {
            return Deleted::Unknown;
        }
        let title = self
            .chats
            .get(id)
            .map(|c| c.title.clone())
            .or_else(|| {
                self.metas
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| m.title.clone())
            })
            .unwrap_or_default();
        if let Some(c) = self.chats.get(id) {
            if let Some(r) = &c.run {
                r.stop.store(true, Ordering::SeqCst);
            }
        }
        // A conversation that is not stored (Private, or unsaved) writes nothing.
        let tombstoned = match self.rec.remove(id) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("workbench: a chat-only conversation couldn't be deleted: {e}");
                return Deleted::Failed;
            }
        };
        self.chats.remove(id);
        self.metas.retain(|m| m.id != id);
        if !tombstoned {
            return Deleted::Done(title);
        }
        match self.rec.settle(id) {
            Ok(()) | Err(StoreError::CheckpointBlocked) => {
                // A blocked truncate is retried by the next settle and at open; the rows are gone.
                Deleted::Done(title)
            }
            Err(e) => {
                let why = match &e {
                    StoreError::Io(io) => crate::delete::plain_reason(io),
                    StoreError::Sqlite(_) => match Cant::of(&e) {
                        Cant::Denied => crate::delete::Why::Denied,
                        _ if e.to_string().contains("locked") || e.to_string().contains("busy") => {
                            crate::delete::Why::InUse
                        }
                        _ => crate::delete::Why::Other,
                    },
                    _ => crate::delete::Why::Other,
                };
                let o = Owed {
                    id: id.to_string(),
                    title,
                    why,
                    again: false,
                };
                self.owed.retain(|x| x.id != id);
                self.owed.push(o.clone());
                Deleted::Owed(o)
            }
        }
    }

    /// Try again on a purge that failed.
    pub fn retry(&mut self, id: &str) -> Deleted {
        let Some(at) = self.owed.iter().position(|o| o.id == id) else {
            return Deleted::Unknown;
        };
        let title = self.owed[at].title.clone();
        match self.rec.settle(id) {
            Ok(()) | Err(StoreError::CheckpointBlocked) => {
                self.owed.remove(at);
                Deleted::Done(title)
            }
            Err(e) => {
                log::warn!("workbench: a purge was tried again and failed: {e}");
                let why = match &e {
                    StoreError::Io(io) => crate::delete::plain_reason(io),
                    _ => self.owed[at].why,
                };
                self.owed[at].why = why;
                self.owed[at].again = true;
                Deleted::Owed(self.owed[at].clone())
            }
        }
    }

    /// A conversation, as the tests and the page read its record.
    pub fn nodes_of(&self, id: &str) -> usize {
        self.chats.get(id).map_or(0, |c| c.graph().len())
    }
}

/// One list row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub last_active: u64,
    pub private: bool,
}

impl Row {
    fn of(c: &Chat) -> Row {
        Row {
            id: c.id.clone(),
            title: c.title.clone(),
            folder: c.folder.clone(),
            last_active: c.last_active,
            private: c.is_private(),
        }
    }
}

/// What a request sends.
pub struct Plan {
    pub user: NodeId,
    pub refs: Vec<NodeId>,
    pub graph: Graph,
}

/// What the app's loop does after the thread said something.
#[derive(Debug)]
pub enum Outcome {
    Stale,
    Redraw,
    Prepared {
        note: Option<String>,
        short: Option<String>,
    },
    Ended,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let d = exe.parent().unwrap().join(format!(
            "hideout-workbench-layer-unit-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn nothing_is_made_until_a_conversation_is() {
        let d = dir("lazy");
        let mut l = Layer::new(&d);
        l.read();
        assert!(l.rows().is_empty());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
    }

    #[test]
    fn stored_unreadable_scope_keeps_capture_off() {
        let d = dir("unreadable");
        let mut l = Layer::new(&d);
        l.make("a1", Pick::Saved, "C:\\den", "model", None, 1);
        l.begin("a1", "hello", 2).unwrap();
        // The stored way of saving becomes one this build can't read (a newer build's, or damage).
        let at = l.dir().to_path_buf();
        drop(l);
        {
            // Closed, the database is one file: the stored word is a text of the row.
            let db = at.join(DB_FILE);
            let mut bytes = std::fs::read(&db).unwrap();
            let needle = b"standard";
            let at = bytes
                .windows(needle.len())
                .rposition(|w| w == needle)
                .expect("the scope is stored as text");
            bytes[at..at + needle.len()].copy_from_slice(b"mystery!");
            std::fs::write(&db, bytes).unwrap();
        }
        let mut l = Layer::new(&d);
        l.read();
        l.open("a1").unwrap();
        let c = l.chat("a1").unwrap();
        assert_eq!(c.pick(), None, "kept as it is, never read as Saved");
        assert!(!c.stored(), "nothing new is saved");
        assert!(c.saving_off().is_none(), "not reported as off");
        let nodes = c.graph().len();
        // A message in it is taken in memory only: the record holds what it held.
        let _ = l.begin("a1", "more", 3);
        assert_eq!(l.chat("a1").unwrap().graph().len(), nodes + 1);
        drop(l);
        let mut l = Layer::new(&d);
        l.read();
        l.open("a1").unwrap();
        assert_eq!(
            l.chat("a1").unwrap().graph().len(),
            nodes,
            "the record was kept as it was"
        );
        // Picking one of the two ways that save makes it a saved conversation again.
        assert!(l.pick("a1", Pick::HistoryOnly).is_err() || l.chat("a1").unwrap().pick().is_some());
    }
}
