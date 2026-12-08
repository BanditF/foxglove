//! The Workbench app the hub hosts (A3 plan, slice S1): its page, the list of conversations by
//! folder under it, a new conversation's page with its folder, and the store.
//!
//! - **The Workbench page** (panel `workbench`): how many conversations there are and the next
//!   step. (S2 adds the Engines section, S5 the lines about copies a delete kept.)
//! - **The list** (`ui.children`): one group per folder, newest first, with the hub's New button
//!   on top and a New button per folder. A row's title is the engine's title, else the first
//!   line of the first message, else "New conversation"; its mark says Working or Waits for you.
//! - **A new conversation** (a draft, in memory only): the folder (the last one used, or none)
//!   with Choose folder…, the route it runs on, what Claude asks before, and the composer. Send
//!   records it as a conversation (index entry and transcript) and shows "Starting Claude…";
//!   the engine itself arrives in S3.
//! - **After a restart** the list is read from the store; a draft is gone, and the hub is told
//!   so (`ui.child.gone`) when it asks for one.
//!
//! Every name (titles, folders) is untrusted plain text: written out with
//! [`hideout_acp::visible::one_line`] and cut before it reaches a tree or the list.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use foxglove_plugin::hideout::{
    code, ChildGroup, ChildOpened, ChildRow, Handler, InitializeModule, Mark, ModuleRegister,
    Register, RpcError, Session, SessionError, UiChildGone, UiChildOpen, UiChildSet, UiChildren,
    UiEvent,
};
use hideout_acp::visible;
use serde_json::{json, Value};

use crate::conversation::{Conversation, Phase};
use crate::page::{folder_name, page};
use crate::store::{self, Entry, ModelPin, Store, TitleFrom};

/// The app's id (module.toml).
pub const ID: &str = "hideout.workbench";
/// The contract version the app is written for (module.toml `hub`).
pub const HUB: &str = "1.14";
/// The Workbench page panel; its children are `workbench.<conversation id>`.
pub const PANEL: &str = "workbench";
/// The list's caps (contract §5.10).
pub const GROUPS: usize = 32;
pub const ROWS: usize = 500;
pub const TITLE_CHARS: usize = 60;
pub const NOTE_CHARS: usize = 120;
/// The most drafts held at once: past it, New is refused (the hub opens 32 pages at most).
pub const DRAFTS: usize = 64;

/// The words of S1 (A3 plan §4.2). One place, so the tests and renders read the same.
pub mod words {
    pub const NEW: &str = "New conversation";
    pub const NEW_HERE: &str = "New conversation here";
    pub const WORKING: &str = "Working";
    pub const WAITS: &str = "Waits for you";
    pub const HEADING: &str = "Workbench";
    pub const EMPTY: &str = "Start a conversation with Claude about a folder on this PC.";
    pub const OPEN_ONE: &str = "Open one from the list, or press New conversation.";
    pub const NEXT: &str = "Press New conversation above the list to start one.";
    pub const NEWER: &str =
        "Your conversations were saved by a newer Hideout. Update Hideout, then press Send again.";
    pub const IN_USE: &str =
        "Another Workbench is saving your conversations. Restart Hideout, then press Send again.";
    pub const FOLDER: &str = "Folder";
    pub const NONE_CHOSEN: &str = "None chosen";
    pub const CHOOSE: &str = "Choose folder…";
    pub const ASKS: &str = "Claude asks before it changes files or runs most commands. Change \
                            this with Mode once the conversation starts.";
    pub const MESSAGE: &str = "Message";
    pub const HINT: &str = "Message Claude";
    pub const SEND: &str = "Send";
    pub const NO_FOLDER: &str = "Choose a folder first. Claude works on the files in it.";
    pub const NOT_SAVED: &str =
        "Couldn't save the conversation. Check that the drive has space, then press Send again.";
    pub const NEW_FAILED: &str = "Couldn't start a conversation. Press New again.";
    pub const CANT_READ: &str = "This conversation can't be read. Press Try again.";
    pub const GONE: &str = "It's gone. Press New conversation to start one.";

    /// "{n} conversations." or "1 conversation."
    pub fn count(n: usize) -> String {
        if n == 1 {
            "1 conversation.".into()
        } else {
            format!("{n} conversations.")
        }
    }

    /// "Runs on this PC with {model}."
    pub fn runs_on(model: &str) -> String {
        format!("Runs on this PC with {model}.")
    }

    /// The index and its copy couldn't be read, and the index couldn't be moved aside.
    pub fn stuck(folder: &str) -> String {
        format!(
            "Hideout can't read the list of conversations in {folder} or set it aside. Close what              has it open, then restart Hideout."
        )
    }

    /// Both copies of the list were unreadable; a new list was started.
    pub fn set_aside(folder: &str) -> String {
        format!(
            "Hideout couldn't read the list of conversations and started a new one. The old list              is kept in {folder}."
        )
    }

    /// The newest list was unreadable; the copy one save older was read.
    pub fn from_backup(folder: &str) -> String {
        format!(
            "Hideout couldn't read the newest list of conversations and used the copy before it.              The unread list is kept in {folder}."
        )
    }

    /// Some entries of the list were unreadable.
    pub fn repaired(n: usize, folder: &str) -> String {
        let them = if n == 1 {
            "1 of your conversations, so it isn't listed. Its entry is".to_string()
        } else {
            format!("{n} of your conversations, so they aren't listed. Their entries are")
        };
        format!("Hideout couldn't read {them} kept in {folder}.")
    }

    /// "This folder is gone: {path}. Choose another folder."
    pub fn folder_gone(path: &str) -> String {
        format!("This folder is gone: {path}. Choose another folder.")
    }
}

/// A row's mark (S3 sets it from the engine's state).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowMark {
    #[default]
    None,
    /// A turn runs: "Working".
    Working,
    /// A card waits for the user: "Waits for you".
    Waits,
}

/// What the app sends the hub next.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// `ui.register` again: the Workbench page changed.
    Register(Register),
    Children(UiChildren),
    Set(UiChildSet),
    Gone(UiChildGone),
}

/// A folder's group while the list is built: the folder, its newest activity, its rows with
/// their activity.
type Group = (String, u64, Vec<(u64, ChildRow)>);

/// A new conversation nothing was sent in yet.
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    folder: Option<String>,
    /// For the list's order.
    created: u64,
}

/// What the app knows of its engine and route, for the words and the index.
#[derive(Clone, Debug)]
pub struct Engine {
    /// The engine's id and version (`engine.toml`).
    pub id: String,
    pub version: String,
    /// Its name in sentences: "Claude".
    pub short: String,
    /// Its safe mode ("default").
    pub safe_mode: String,
    /// The route a new conversation runs on (`local` in A3) and its model pin.
    pub route: String,
    pub pin: Option<String>,
    /// The model's name shown, e.g. "qwen/qwen4-35b-a3b".
    pub model_name: String,
}

impl Engine {
    /// The committed Claude engine on the local route, with `model_name` shown.
    pub fn claude_local(model_name: &str) -> Engine {
        let spec = hideout_acp::claude_agent();
        let route = hideout_acp::ROUTE_LOCAL;
        Engine {
            id: spec.id.clone(),
            version: spec.version.clone(),
            short: spec.short().to_string(),
            safe_mode: spec.safe_mode.clone().unwrap_or_else(|| "default".into()),
            route: route.into(),
            pin: spec.routes.get(route).and_then(|r| r.pin.clone()),
            model_name: model_name.into(),
        }
    }
}

/// The Workbench app.
pub struct Service {
    store: Store,
    engine: Engine,
    instance: String,
    drafts: BTreeMap<String, Draft>,
    /// Conversation pages the hub has open, folded.
    open: HashMap<String, Conversation>,
    marks: HashMap<String, RowMark>,
    /// The folder last picked this run; else the newest conversation's.
    last_folder: Option<String>,
    out: Vec<Out>,
    pub exit: bool,
}

/// `s` as one line of plain text, at most `max` characters, ending in "…" when cut.
pub fn shown(s: &str, max: usize) -> String {
    let line = visible::one_line(s.trim());
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

/// A stable group id for a folder: `f-` and 16 hex digits of its lowercase path (FNV-1a).
fn group_id(folder: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in folder.to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("f-{h:016x}")
}

fn same_folder(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn node(kind: &str, id: &str, props: Value) -> Value {
    json!({"type": kind, "id": id, "props": props})
}

fn with_children(mut n: Value, children: Vec<Value>) -> Value {
    n["children"] = Value::Array(children);
    n
}

/// A refusal of the hub's call with plain words (`data.reason`) that say what to do.
fn refused(reason: &str) -> RpcError {
    RpcError::refused(code::DENIED, "refused", reason)
}

/// `ui.gone`: the child is gone for good; the hub closes its tabs.
fn gone() -> RpcError {
    RpcError {
        data: Some(json!({"id": "ui.gone", "reason": words::GONE})),
        ..RpcError::new(code::DENIED, "refused")
    }
}

impl Service {
    pub fn new(store: Store, engine: Engine, instance: &str) -> Service {
        let last_folder = store
            .entries()
            .iter()
            .max_by_key(|e| e.last_active)
            .map(|e| e.folder.clone());
        Service {
            store,
            engine,
            instance: instance.into(),
            drafts: BTreeMap::new(),
            open: HashMap::new(),
            marks: HashMap::new(),
            last_folder,
            out: Vec::new(),
            exit: false,
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// What waits to be sent, oldest first.
    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// Sets a row's mark (S3 drives it from the engine) and lists again.
    pub fn mark(&mut self, id: &str, mark: RowMark) {
        if mark == RowMark::None {
            self.marks.remove(id);
        } else {
            self.marks.insert(id.into(), mark);
        }
        self.list();
    }

    /// The Workbench page's registration.
    pub fn registration(&self) -> Register {
        serde_json::from_value(json!({
            "instance": self.instance,
            "panels": [{"id": PANEL, "slot": "page", "title": words::HEADING, "icon": "chat",
                        "tree": self.page_tree()}],
        }))
        .expect("a valid ui.register")
    }

    /// The one line about how the store was found, when it says something the user must know.
    pub fn store_words(&self) -> Option<String> {
        use crate::store::Opened;
        let folder = |p: &Path| shown(&p.display().to_string(), 200);
        Some(match self.store.opened() {
            Opened::Fresh | Opened::Read => return None,
            Opened::Newer(_) => words::NEWER.into(),
            Opened::InUse => words::IN_USE.into(),
            Opened::Stuck => words::stuck(&folder(self.store.dir())),
            Opened::SetAside(a) => words::set_aside(&folder(a.parent().unwrap_or(a))),
            Opened::FromBackup(a) => words::from_backup(&folder(a.parent().unwrap_or(a))),
            Opened::Repaired { aside, dropped } => {
                words::repaired(*dropped, &folder(aside.parent().unwrap_or(aside)))
            }
        })
    }

    /// The Workbench page: states B (no conversations) and C (some).
    pub fn page_tree(&self) -> Value {
        let n = self.store.entries().len();
        let mut kids = Vec::new();
        if let Some(line) = self.store_words() {
            kids.push(node(
                "label",
                "wb-store",
                json!({"text": line, "tone": "attention"}),
            ));
        }
        if n == 0 {
            kids.push(node("label", "wb-lead", json!({"text": words::EMPTY})));
            kids.push(node("label", "wb-next", json!({"text": words::NEXT})));
        } else {
            kids.push(node("label", "wb-count", json!({"text": words::count(n)})));
            kids.push(node("label", "wb-lead", json!({"text": words::OPEN_ONE})));
        }
        with_children(node("column", "workbench", json!({})), kids)
    }

    /// A row's title: the conversation's title, else "New conversation"; cut at 60.
    fn row_title(e: &Entry) -> String {
        let t = shown(e.title.lines().next().unwrap_or_default(), TITLE_CHARS);
        if t.is_empty() {
            words::NEW.into()
        } else {
            t
        }
    }

    fn row(&self, id: &str, title: String) -> ChildRow {
        let (mark, said) = match self.marks.get(id).copied().unwrap_or_default() {
            RowMark::None => (Mark::None, None),
            RowMark::Working => (Mark::Running, Some(words::WORKING.to_string())),
            RowMark::Waits => (Mark::Attention, Some(words::WAITS.to_string())),
        };
        ChildRow {
            id: id.into(),
            title,
            mark,
            said,
            action: None,
        }
    }

    /// The list: one group per folder, the newest first, rows newest first; drafts with a
    /// folder in their folder's group. At most 32 groups and 500 rows: the oldest are left out.
    pub fn children(&self) -> UiChildren {
        // (folder, newest activity, rows as (activity, row))
        let mut groups: Vec<Group> = Vec::new();
        let mut add = |folder: &str, at: u64, row: ChildRow| match groups
            .iter_mut()
            .find(|g| same_folder(&g.0, folder))
        {
            Some(g) => {
                g.1 = g.1.max(at);
                g.2.push((at, row));
            }
            None => groups.push((folder.to_string(), at, vec![(at, row)])),
        };
        for e in self.store.entries() {
            add(
                &e.folder,
                e.last_active,
                self.row(&e.id, Self::row_title(e)),
            );
        }
        for (id, d) in &self.drafts {
            if let Some(folder) = &d.folder {
                add(folder, d.created, self.row(id, words::NEW.into()));
            }
        }
        groups.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut left = ROWS;
        let mut out = Vec::new();
        for (folder, _, mut rows) in groups.into_iter().take(GROUPS) {
            if left == 0 {
                break;
            }
            rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
            let rows: Vec<ChildRow> = rows.into_iter().take(left).map(|(_, r)| r).collect();
            left -= rows.len();
            let name = shown(&folder_name(Path::new(&folder)), TITLE_CHARS);
            out.push(ChildGroup {
                id: group_id(&folder),
                title: if name.is_empty() {
                    shown(&folder, TITLE_CHARS)
                } else {
                    name
                },
                note: Some(shown(&folder, NOTE_CHARS)),
                rows,
                new: Some(words::NEW_HERE.into()),
            });
        }
        UiChildren {
            panel: PANEL.into(),
            new: Some(words::NEW.into()),
            groups: out,
            more: None,
        }
    }

    fn list(&mut self) {
        let list = self.children();
        // One list waiting is enough: a newer one replaces it.
        self.out.retain(|o| !matches!(o, Out::Children(_)));
        self.out.push(Out::Children(list));
    }

    fn page_changed(&mut self) {
        let reg = self.registration();
        self.out.retain(|o| !matches!(o, Out::Register(_)));
        self.out.push(Out::Register(reg));
    }

    /// A new conversation's page (state D).
    pub fn draft_tree(&self, folder: Option<&str>) -> Value {
        let folder_words = match folder {
            Some(f) => shown(f, 400),
            None => words::NONE_CHOSEN.into(),
        };
        let pick = with_children(
            node("row", "wb-folder-row", json!({})),
            vec![
                node(
                    "value",
                    "wb-folder",
                    json!({"label": words::FOLDER, "value": folder_words}),
                ),
                node(
                    "button",
                    "wb-pick",
                    json!({"label": words::CHOOSE, "pick": "folder"}),
                ),
            ],
        );
        let kids = vec![
            pick,
            node(
                "label",
                "wb-route",
                json!({"text": words::runs_on(&shown(&self.engine.model_name, 120))}),
            ),
            node("label", "wb-asks", json!({"text": words::ASKS})),
            node(
                "text_input",
                "wb-composer",
                json!({"label": words::MESSAGE, "hint": words::HINT, "multiline": true,
                       "send": words::SEND, "home": true}),
            ),
        ];
        with_children(node("column", "wb-new", json!({})), kids)
    }

    /// Conversation `id` folded from its transcript: what was sent, phase Closed (no engine
    /// runs after a restart; S3 folds the engine's events too).
    fn fold(&self, e: &Entry) -> Result<Conversation, std::io::Error> {
        let mut c = Conversation::new(
            PathBuf::from(&e.folder),
            &self.engine.short,
            &self.engine.safe_mode,
        );
        c.session = e.session.clone();
        let lines = match self.store.read_transcript(&e.id) {
            Ok(l) => l,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err),
        };
        for l in lines {
            if l["dir"] == "out" && l["kind"] == "prompt" {
                if let Some(t) = l["text"].as_str() {
                    c.thread.send(t);
                }
            }
        }
        c.phase = Phase::Closed;
        Ok(c)
    }

    fn child_of(panel: &str) -> Option<&str> {
        let (parent, child) = panel.split_once('.')?;
        (parent == PANEL && store::id_ok(child)).then_some(child)
    }

    fn new_draft(&mut self, group: Option<&str>) -> Result<ChildOpened, RpcError> {
        if self.drafts.len() >= DRAFTS {
            return Err(refused(words::NEW_FAILED));
        }
        let folder = match group {
            Some(g) => self
                .store
                .entries()
                .iter()
                .map(|e| &e.folder)
                .chain(self.drafts.values().filter_map(|d| d.folder.as_ref()))
                .find(|f| group_id(f) == g)
                .cloned(),
            None => None,
        }
        .or_else(|| self.last_folder.clone());
        let id = store::new_id(|x| self.store.get(x).is_some() || self.drafts.contains_key(x));
        let tree = self.draft_tree(folder.as_deref());
        self.drafts.insert(
            id.clone(),
            Draft {
                folder,
                created: store::now_ms(),
            },
        );
        self.list();
        Ok(ChildOpened {
            child: Some(id),
            title: words::NEW.into(),
            tree,
        })
    }

    fn set_page(&mut self, id: &str, title: String, tree: Value) {
        self.out.push(Out::Set(UiChildSet {
            panel: format!("{PANEL}.{id}"),
            title: Some(title),
            tree,
        }));
    }

    /// A folder was picked on draft `id`.
    fn picked(&mut self, id: &str, value: &Value) -> Result<Value, RpcError> {
        let Some(path) = value.as_str().filter(|p| !p.trim().is_empty()) else {
            return Err(refused(words::NO_FOLDER));
        };
        if !self.drafts.contains_key(id) {
            return Err(refused(words::GONE));
        }
        if !Path::new(path).is_dir() {
            return Err(refused(&words::folder_gone(&shown(path, 200))));
        }
        if let Some(d) = self.drafts.get_mut(id) {
            d.folder = Some(path.to_string());
        }
        self.last_folder = Some(path.to_string());
        let tree = self.draft_tree(Some(path));
        self.set_page(id, words::NEW.into(), tree);
        self.list();
        Ok(json!({}))
    }

    /// The user pressed Send with `text` on child `id`.
    fn submit(&mut self, id: &str, text: &str) -> Result<Value, RpcError> {
        if text.trim().is_empty() {
            return Ok(json!({}));
        }
        // A store that can't be written refuses before anything is written, transcripts too.
        if !self.store.writable() {
            return Err(refused(
                &self
                    .store_words()
                    .unwrap_or_else(|| words::NOT_SAVED.into()),
            ));
        }
        let prompt = json!({"dir": "out", "kind": "prompt", "text": text});
        if let Some(draft) = self.drafts.get(id).cloned() {
            let Some(folder) = draft.folder else {
                return Err(refused(words::NO_FOLDER));
            };
            if !Path::new(&folder).is_dir() {
                return Err(refused(&words::folder_gone(&shown(&folder, 200))));
            }
            let now = store::now_ms();
            let title: String = text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or_default()
                .chars()
                .take(store::TITLE_KEPT)
                .collect();
            let entry = Entry {
                id: id.into(),
                title,
                title_from: TitleFrom::Message,
                folder: folder.clone(),
                route: self.engine.route.clone(),
                engine: self.engine.id.clone(),
                engine_version: self.engine.version.clone(),
                model: ModelPin {
                    pin: self.engine.pin.clone(),
                    name: self.engine.model_name.clone(),
                },
                session: None,
                user_mode: None,
                created: now,
                last_active: now,
            };
            // The transcript first: an index entry never points at a message that is lost.
            if self.store.append(id, &prompt).is_err() {
                let _ = self.store.drop_transcript(id);
                return Err(refused(words::NOT_SAVED));
            }
            if self.store.put(entry.clone()).is_err() {
                let _ = self.store.drop_transcript(id);
                return Err(refused(words::NOT_SAVED));
            }
            self.drafts.remove(id);
            self.last_folder = Some(folder.clone());
            let mut c = Conversation::new(
                PathBuf::from(&folder),
                &self.engine.short,
                &self.engine.safe_mode,
            );
            c.send(text);
            let tree = page(&c);
            self.open.insert(id.into(), c);
            self.set_page(id, Self::row_title(&entry), tree);
            self.list();
            self.page_changed();
            return Ok(json!({}));
        }
        let Some(mut entry) = self.store.get(id).cloned() else {
            return Err(gone());
        };
        if self.store.append(id, &prompt).is_err() {
            return Err(refused(words::NOT_SAVED));
        }
        entry.last_active = store::now_ms();
        // The message is in the transcript; a failed index write only leaves the order stale.
        let _ = self.store.put(entry.clone());
        let mut c = match self.open.remove(id) {
            Some(c) => c,
            None => self.fold(&entry).map_err(|_| refused(words::CANT_READ))?,
        };
        if c.phase == Phase::Closed {
            c.phase = Phase::Ready;
        }
        c.send(text);
        let tree = page(&c);
        self.open.insert(id.into(), c);
        self.set_page(id, Self::row_title(&entry), tree);
        self.list();
        Ok(json!({}))
    }

    /// Sends what waits: lists, page trees, gone children, a new registration.
    pub fn flush<R: BufRead, W: Write>(
        &mut self,
        session: &mut Session<R, W>,
    ) -> Result<(), SessionError> {
        for o in self.take_out() {
            match o {
                Out::Register(r) => {
                    session.ui_register(&r)?;
                }
                Out::Children(c) => session.ui_children(&c)?,
                Out::Set(s) => session.ui_child_set(&s)?,
                Out::Gone(g) => session.ui_child_gone(&g)?,
            }
        }
        Ok(())
    }
}

impl Handler for Service {
    fn child_open(&mut self, open: UiChildOpen) -> Result<ChildOpened, RpcError> {
        if open.new == Some(true) {
            if open.panel != PANEL {
                return Err(RpcError::new(code::INVALID_PARAMS, "no such page"));
            }
            return self.new_draft(open.group.as_deref());
        }
        let Some(id) = Self::child_of(&open.panel).map(str::to_string) else {
            return Err(gone());
        };
        if let Some(d) = self.drafts.get(&id) {
            return Ok(ChildOpened {
                child: None,
                title: words::NEW.into(),
                tree: self.draft_tree(d.folder.as_deref()),
            });
        }
        let Some(entry) = self.store.get(&id).cloned() else {
            // A draft from before a restart, or a conversation that is no more.
            self.out.push(Out::Gone(UiChildGone {
                panel: open.panel.clone(),
            }));
            return Err(gone());
        };
        let c = match self.open.remove(&id) {
            Some(c) => c,
            None => self.fold(&entry).map_err(|_| refused(words::CANT_READ))?,
        };
        let tree = page(&c);
        self.open.insert(id, c);
        Ok(ChildOpened {
            child: None,
            title: Self::row_title(&entry),
            tree,
        })
    }

    fn ui_event(&mut self, event: UiEvent) -> Result<Value, RpcError> {
        let Some(id) = Self::child_of(&event.panel).map(str::to_string) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        match (event.node.as_str(), event.kind.as_str()) {
            ("wb-pick", "picked") => self.picked(&id, &event.value),
            ("wb-composer", "submit") => {
                let text = event.value.as_str().unwrap_or_default().to_string();
                self.submit(&id, &text)
            }
            _ => Err(RpcError::new(code::UNSUPPORTED, "no such control")),
        }
    }

    fn notification(&mut self, method: &str, params: Value) {
        // A closed page: a draft goes (it was never sent), a conversation's fold is let go.
        if method == "ui.visibility" && params["state"] == "closed" {
            if let Some(id) = params["panel"].as_str().and_then(Self::child_of) {
                let id = id.to_string();
                self.open.remove(&id);
                if self.drafts.remove(&id).is_some() {
                    self.list();
                }
            }
        }
    }

    fn exit(&mut self) {
        self.exit = true;
    }
}

/// The app's whole life on one connection: `initialize`, `module.register`, the Workbench
/// page, `module.ready`, the list, then the hub's calls until the pipe closes or
/// `module.exit`. Nothing runs between messages: no timer, no poll.
pub fn serve<R: BufRead, W: Write>(
    session: &mut Session<R, W>,
    service: &mut Service,
    token: &str,
) -> Result<(), SessionError> {
    let init = InitializeModule {
        id: ID.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        instance: service.instance.clone(),
        token: token.into(),
        hub: HUB.into(),
        api: Default::default(),
    };
    session.call_initialize(&init, service)?;
    session.call_register(&ModuleRegister::default(), service)?;
    let reg = service.registration();
    session.call("ui.register", &reg, service)?;
    session.ready(&service.instance.clone())?;
    service.list();
    service.flush(session)?;
    while let Some(line) = session.read_line()? {
        if !line.trim().is_empty() {
            session.handle_line(&line, service)?;
        }
        service.flush(session)?;
        if service.exit {
            break;
        }
    }
    Ok(())
}
