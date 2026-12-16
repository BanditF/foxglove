//! The Workbench app the hub hosts (A3 plan, slices S1 and S3): its page, the list of
//! conversations by folder under it, a new conversation's page with its folder, the store, and
//! the live conversations.
//!
//! - **The Workbench page** (panel `workbench`): its heading, how many conversations there are
//!   and the next step, the last delete's line and one line per copy a delete kept (with Try
//!   again or Show folder, S5), and the Engines section with Test (S2's [`crate::engines`]).
//! - **The list** (`ui.children`): one group per folder, newest first, with the hub's New button
//!   on top and a New button per folder. A row's title is the engine's title, else the first
//!   line of the first message, else "New conversation"; its mark says Working or Waits for you.
//! - **A new conversation** (a draft, in memory only): the folder (the last one used, or none)
//!   with Choose folder…, the route it runs on, what Claude asks before, and the composer.
//! - **Send** (S3): the message is written to the transcript first (on the disk before anything
//!   points at it), then the live limit is asked ([`Lifecycle::admit`]), then the engine starts
//!   off the page's thread ([`crate::live`]): the local route's preparation, the engine, its
//!   session (new, or resumed, else loaded), the safe mode and the route's model, and only then
//!   the message, after the session is in the index.
//! - **The local route's warm-up** (S2b, [`crate::route_local::warm`]): a Workbench page in
//!   sight warms it, its status line is drawn on the Workbench page and a new conversation's,
//!   and an engine's start waits for it on the start's own thread (`Warm::for_turn`) instead of
//!   preparing the route again. A turn is counted on the model from its start (or, on a live
//!   engine, its prompt) until it ends; idle counts only between turns.
//! - **Every event** the engine sends is written to the transcript (append-only), folded into
//!   the conversation, drawn on its page if the page is open (at most one `ui.child.set` a page
//!   per 100 ms, with no timer when nothing changed) and shown as the row's mark.
//! - **Cards**: an answer is written to the transcript before it goes to the engine.
//! - **Delete forever** (S5): each saved row carries the hub's Delete with its confirm
//!   (contract 1.38). The confirmed `ui.child.action` removes the index entry and records the
//!   cleanup in one write, ends the conversation's engine, answers `{}` and sends
//!   `ui.child.gone` and a fresh list. Once every engine of it has ended, with all of its
//!   processes (one still closing or starting is waited for; one that didn't end keeps the
//!   cleanup for Try again), off the page's thread the engine's own copy (by key,
//!   [`hideout_acp::forget::same_project`]), the transcript and Undo's copies go
//!   ([`crate::delete::cleanup`]). A copy Windows won't let go stays recorded and is tried again
//!   at the next start and on Try again; one in a folder Hideout doesn't manage offers Show
//!   folder.
//! - **Undo** (S4, [`crate::undo`]): a card's files are copied before the card is drawn, so
//!   before any answer can go; an edit announced without a card is copied when it is announced,
//!   and one never announced from its diff. A completed step that changed files gets Undo (and
//!   then Redo) on its line; the next message to Claude starts with one plain note about it.
//! - **After a restart** the list is read from the store; a draft is gone, and the hub is told
//!   so (`ui.child.gone`) when it asks for one. A conversation is folded from its transcript; a
//!   reply that was running ends as "Hideout closed during this reply", once.
//!
//! Every name (titles, folders) is untrusted plain text: written out with
//! [`hideout_acp::visible::one_line`] and cut before it reaches a tree or the list.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::quiet::Quiet;
use foxglove_plugin::hideout::{
    code, ChildGroup, ChildOpened, ChildRow, Handler, Incoming, InitializeModule, Mark,
    ModuleRegister, Register, RowAction, RpcError, Session, SessionError, UiChildAction,
    UiChildGone, UiChildOpen, UiChildSet, UiChildren, UiEvent, MAX_MESSAGE,
};
use hideout_acp::lifecycle::Activity;
use hideout_acp::model::{Answer, Approval, Failure, Item, ToolStatus, TurnEnd, INTERRUPTED};
use hideout_acp::{visible, EngineEvent, Lifecycle};
use serde_json::{json, Value};

use crate::conversation::{Conversation, Phase};
use crate::delete::{self, Cleanup, EngineCopy, Kept, KeptAction};
use crate::earlier::{self, Earlier, Effect};
use crate::generate::{self, Fx, Generate};
use crate::keyroute::{self, Route};
use crate::live::{self, Input, NotStarted, Setup, StartJob, Started};
use crate::memory::{self, Offer, Offering};
use crate::page::{folder_name, heading, page_from, COMPOSER};
use crate::route_local::warm::{self, Alarm, Server, Warm, Warmth};
use crate::route_local::{during_reservation, Readiness};
use crate::route_local::{Cause, Memory, NotPrepared, Prepared, Reload, Short};
use crate::store::{self, Entry, ModelPin, Pending, Store, TitleFrom};
use crate::transcript;
use crate::undo::{Refusal, Source, Undo};

/// The app's id (module.toml).
pub const ID: &str = "hideout.workbench";
/// The contract version the app is written for (module.toml `hub`).
pub const HUB: &str = "1.16";
/// The Workbench page panel; its children are `workbench.<conversation id>`.
pub const PANEL: &str = "workbench";
/// The list's caps (contract §5.10).
pub const GROUPS: usize = 32;
pub const ROWS: usize = 500;
pub const TITLE_CHARS: usize = 60;
pub const NOTE_CHARS: usize = 120;
/// The most drafts held at once: past it, New is refused (the hub opens 32 pages at most).
pub const DRAFTS: usize = 64;
/// The least time between two trees of one page (the hub's patch rate, plan A3 S3).
pub const PAGE_EVERY: Duration = Duration::from_millis(100);
/// The fact the gaming reservation is (Thicket's, contract §8.9).
pub const RESERVED_FACT: &str = "gpu.reserved";
/// The hub's Gaming mode fact (contract §8.8, 1.41). No value (an older hub) is not gaming.
pub const GAMING_FACT: &str = warm::GAMING_FACT;
/// A conversation's tree stays under these, well inside the hub's caps (2,000 nodes, a 256 KiB
/// message): older turns are left out past them.
const TREE_NODES: usize = 1_600;
const TREE_BYTES: usize = 200 * 1024;

/// The words of S1 and S3 (A3 plan §4.2). One place, so the tests and renders read the same.
pub mod words {
    pub const NEW: &str = "New conversation";
    pub const NEW_HERE: &str = "New conversation here";
    pub const WORKING: &str = "Working";
    pub const WAITS: &str = "Waits for you";
    pub const HEADING: &str = "Workbench";
    pub const EMPTY: &str = "Start a conversation with Claude about a folder on this PC.";
    pub const OPEN_ONE: &str = "Open one from the list, or press New conversation.";
    /// The page's New button, when there is no conversation yet.
    pub const NEW_BUTTON: &str = "New conversation";
    /// The answer to a plain press of it (an older hub draws the button without the
    /// new-page behaviour).
    pub const PRESS_NEW: &str =
        "This button needs a newer Hideout. Press New conversation at the top of the list instead.";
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
    // S3: the hub shows these on the page's refusal line, with the typed text kept.
    pub const BUSY: &str =
        "Claude is still working. Press Stop or wait for the reply to end, then press Send again.";
    pub const PAUSED: &str = "Sending is paused. Press Retry above first.";
    pub const NOT_RUNNING: &str =
        "Claude isn't running now. Send your message again to have Claude ask again.";
    pub const ANSWERED: &str = "This card was already answered. Send a message to go on.";
    pub const MODE_LATER: &str =
        "Mode changes once Claude is running. Send a message, then change Mode.";
    pub const STOPPED_CARD: &str =
        "You pressed Stop, so Claude was told no. Send your message again to have Claude ask again.";
    pub const MODE_REFUSED: &str =
        "Claude didn't switch Mode. Pick it again; if it still doesn't switch, press Stop first.";
    // S5: delete forever (§4.2 A, C, L).
    pub const DELETE: &str = "Delete";
    pub const DELETE_FOREVER: &str = "Delete forever";
    /// The refusal of a delete (`data.reason`, at most 64 bytes).
    pub const DELETE_FAILED: &str = "Couldn't delete it. Press Delete again.";

    /// "Deleted "{title}"." — no second stop after a title that ends in one.
    pub fn deleted(title: &str) -> String {
        if title.ends_with(['.', '?', '!', '\u{2026}']) {
            format!("Deleted \"{title}\"")
        } else {
            format!("Deleted \"{title}\".")
        }
    }

    /// Try again was pressed: the line says so until the cleanup ends.
    pub fn removing(engine: &str, title: &str) -> String {
        format!("Removing {engine}'s copy of \"{title}\"\u{2026}")
    }

    /// Try again kept it again.
    pub fn still_kept(engine: &str, title: &str) -> String {
        format!(
            "{engine}'s copy of \"{title}\" is still on this PC. The line below says what to do."
        )
    }

    /// Show folder found nothing left.
    pub fn already_gone(engine: &str, title: &str) -> String {
        format!("{engine}'s copy of \"{title}\" is already gone.")
    }

    /// Show folder: Explorer didn't open.
    pub fn no_explorer(path: &str) -> String {
        format!("Couldn't open the folder. Open {path} in File Explorer to remove it yourself.")
    }

    /// "Claude's copy of "{title}" is removed."
    pub fn copy_removed(engine: &str, title: &str) -> String {
        format!("{engine}'s copy of \"{title}\" is removed.")
    }

    /// "{n} conversations." or "1 conversation."
    pub fn count(n: usize) -> String {
        if n == 1 {
            "1 conversation.".into()
        } else {
            format!("{n} conversations.")
        }
    }

    /// A card whose time ran out as it was pressed.
    pub fn card_expired(minutes: u64, engine: &str) -> String {
        format!(
            "No answer in {minutes} minutes, so Hideout said no for you. Send your message again \
             to have {engine} ask again."
        )
    }

    /// "Runs on this PC with {model}."
    pub fn runs_on(model: &str) -> String {
        format!("Runs on this PC with {model}.")
    }

    /// The index and its copy couldn't be read, and the index couldn't be moved aside.
    pub fn stuck(folder: &str) -> String {
        format!(
            "Hideout can't read the list of conversations in {folder} or set it aside. Close what \
             has it open, then restart Hideout."
        )
    }

    /// Both copies of the list were unreadable; a new list was started.
    pub fn set_aside(folder: &str) -> String {
        format!(
            "Hideout couldn't read the list of conversations and started a new one. The old list \
             is kept in {folder}."
        )
    }

    /// The newest list was unreadable; the copy one save older was read.
    pub fn from_backup(folder: &str) -> String {
        format!(
            "Hideout couldn't read the newest list of conversations and used the copy before it. \
             The unread list is kept in {folder}."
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

/// A row's mark, from the conversation's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowMark {
    #[default]
    None,
    /// A turn runs (or its engine starts): "Working".
    Working,
    /// A card waits for the user: "Waits for you".
    Waits,
}

impl RowMark {
    /// The mark conversation `c` should show.
    pub fn of(c: &Conversation) -> RowMark {
        if c.thread.waiting() > 0 {
            RowMark::Waits
        } else if c.waiting_room {
            // Waiting for room isn't working: no mark until it starts (review 1764 S1).
            RowMark::None
        } else if matches!(c.phase, Phase::Starting | Phase::Working) {
            RowMark::Working
        } else {
            RowMark::None
        }
    }
}

/// What the app sends the hub next.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// `ui.register` again: the Workbench page changed.
    Register(Register),
    Children(UiChildren),
    Set(UiChildSet),
    Gone(UiChildGone),
    /// (A3 S7) The answer to a hub call the app answers later (an earlier conversation's
    /// Delete, once the earlier Workbench has answered).
    Reply(Value, Result<Value, RpcError>),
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
    /// (W3-4b) Where it runs: the last pick, or the user's pick on this page. It counts only
    /// while a usable key is saved ([`Service::draft_route`]).
    route: Route,
    /// (G2a) Which local model it asks for (a `[[role]]` id): the last pick, or the user's pick on
    /// this page. None where the data has no roles.
    role: Option<String>,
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

/// One conversation's engine, starting or running.
struct Runner {
    /// Which start this is: events of an earlier one are let go.
    gen: u64,
    /// Stop, for a start still preparing.
    stop: Arc<AtomicBool>,
    /// Once started.
    engine: Option<Arc<hideout_acp::Engine>>,
    /// The message the start is for, sent once the session is open.
    text: String,
    /// What the local route got ready for this engine: a Send on it checks its model is still
    /// loaded (SD1).
    prepared: Option<Prepared>,
    /// (W3-4b) A conversation with the user's own key: it touches nothing of the local route
    /// (no queue, no load, no hold) and Gaming mode leaves it alone.
    key: bool,
    /// (W3-4b) The key was replaced or removed while this ran: its engine closes when its
    /// reply ends (an idle one closed at once).
    retire: bool,
    /// (W3-4c) Which key this engine started with: a Replace or Remove makes it an older one,
    /// and what its turns show about the key no longer says anything about the new one.
    key_gen: u64,
}

/// The Workbench app.
pub struct Service {
    /// (G2a) The last local role picked, read from `workbench.toml` once and kept until a save
    /// of the settings (None: not read yet; Some(None): read, no pick).
    saved_role: std::sync::Mutex<Option<Option<String>>>,
    /// (W3-4c) Counts the Replaces and Removes of the key; runners carry the one they began in.
    key_gen: u64,
    store: Store,
    engine: Engine,
    instance: String,
    drafts: BTreeMap<String, Draft>,
    /// Conversations folded: those whose page the hub has open, and those with an engine.
    convs: HashMap<String, Conversation>,
    /// Child pages the hub has open (answered and not closed): only these get trees.
    visible: HashSet<String>,
    marks: HashMap<String, RowMark>,
    /// The folder last picked this run; else the newest conversation's.
    last_folder: Option<String>,
    /// A plain press of the page's New button reached the app (an older hub).
    new_pressed: bool,
    /// (C4a) Where the last save put an unreadable settings file, said on the page.
    settings_aside: Option<PathBuf>,
    out: Vec<Out>,
    pub exit: bool,
    // S3: the live side. None: nothing starts (S1's tests and renders).
    setup: Option<Arc<Setup>>,
    tx: Sender<Input>,
    rx: Receiver<Input>,
    runners: HashMap<String, Runner>,
    lifecycle: Lifecycle,
    /// (W3-4e) The deadlines of the key conversations that heard nothing: the status line's
    /// "Still waiting for Anthropic". In memory only.
    quiet: Quiet,
    gen: u64,
    /// The `gpu.reserved` fact as last told.
    reserved: bool,
    /// The `hub.gaming` fact as last told: while on, no model load is issued by any path.
    gaming: bool,
    /// The request id of the app's own `facts.get hub.gaming`, so its answer isn't taken for
    /// the reservation's.
    gaming_get: Option<i64>,
    /// Starts asked for before that answer: they begin (or are refused) when it arrives, so a
    /// page opened during a game never loads a model in the first moments.
    deferred_starts: Vec<(Arc<Setup>, StartJob)>,
    readiness: Readiness,
    /// Conversations whose message waits for room (the live limit), oldest first.
    room: VecDeque<String>,
    /// Page trees held back by the patch rate: when each may go.
    held: HashMap<String, Instant>,
    sent_at: HashMap<String, Instant>,
    /// (A3 S2b) The local route's warm-up and idle end, and the loop's one deadline.
    local: Option<(Warm, Alarm)>,
    /// (wake diagnosis) Where the app's diagnostic lines go: stderr, kept by the hub.
    diag: crate::diag::Sink,
    /// (A3 S2b) Conversations with a turn counted on the warm-up's model, until it ends.
    /// (G2a) Each with the role it was counted under, so the count is released by what was
    /// recorded, even when the entry is gone by then (a delete during the turn).
    warm_turns: HashMap<String, Option<String>>,
    /// (G2a) The role a conversation's start began with, kept from `start_engine` until its turn
    /// is released ([`Service::warm_turn_ended`]).
    start_roles: HashMap<String, Option<String>>,
    /// (SD1) Conversations whose Send on a running engine waits for the model check or reload:
    /// the start's number and the message.
    reloading: HashMap<String, (u64, String)>,
    /// (A3 S5) Opens Explorer on a folder: Show folder. Tests record it instead.
    show_folder: ShowFolder,
    /// (A3 S5) Deleted conversations whose cleanup runs now.
    forgetting: HashSet<String>,
    /// (A3 S5) Engines of a conversation still ending, off this thread (a close, a delete,
    /// or a start that was stopped and may still open a session): how many. A delete's
    /// cleanup waits for none to be left (review 1767 S1).
    closing: HashMap<String, usize>,
    /// (A3 S5) Starts stopped before their engine came: conversation and gen. Each counts in
    /// `closing` until it ends.
    stale_starts: HashSet<(String, u64)>,
    /// (A3 S5) Deleted conversations whose cleanup waits for their engines to end; false once
    /// one of them wasn't released (then nothing is removed: Try again).
    parked: HashMap<String, (Pending, bool)>,
    /// (A3 S5) Deleted conversations whose Try again runs now: its end is said.
    retrying: HashSet<String>,
    /// (A3 S5) The folders still in use, read by a cleanup just before it removes.
    in_use: delete::InUse,
    /// (A3 S5) Copies a delete kept, shown on the Workbench page with Try again or Show
    /// folder, oldest first.
    leftovers: Vec<(Pending, Kept)>,
    /// (A3 S5) The Workbench page's line about the last delete, and its tone.
    delete_status: Option<(String, &'static str)>,
    /// (A3 S4) Every conversation's undo journal, under `<data>\undo`.
    undo: Undo,
    /// (A3 S4) The last Undo or Redo press that was refused, per conversation and step.
    undo_refused: HashMap<String, HashMap<String, Refusal>>,
    /// (A3 S4) Show file.
    reveal: Reveal,
    /// (A3 S7) Thicket's conversations, read through its methods.
    earlier: Earlier,
    /// (W3-3) Which Long sizes are offered, read without the route's lock. None: no local route
    /// with a model file, so no Memory choice is drawn.
    offering: Option<Offering>,
    /// (W3-3) The last Engines default read, for a moment the settings file can't be.
    last_memory_default: std::cell::Cell<Memory>,
    /// (W3-4a) What the app knows of the saved API key: a yes or no, never the key.
    key: crate::key::Row,
    /// (W3-4b) Key starts waiting for the hub's answer to `secrets.get`.
    key_waits: Vec<keyroute::Wait>,
    /// (G5a) Pictures and videos: the jobs, the section and the job pages. Off in shipped data.
    generate: Generate,
}

/// How long a swap waits for the app's loop to close the idle engines (one event, one limit).
const CLOSE_IDLE_WAIT: Duration = Duration::from_secs(10);

/// Opens Explorer on a folder (Show folder), off the page's thread, and says how it went.
pub type ShowFolder = Arc<dyn Fn(&Path) -> Shown + Send + Sync>;

/// The Workbench page's line about the last delete: Try again and Show folder give it the
/// keyboard.
pub const DELETE_STATUS: &str = "wb-delete-status";

/// A kept copy's line and buttons on the Workbench page: `wb-kept-<id>`, `-again`, `-show`.
fn kept_node(id: &str, what: &str) -> String {
    if what.is_empty() {
        format!("wb-kept-{id}")
    } else {
        format!("wb-kept-{id}-{what}")
    }
}

/// Opens Explorer on `path` if it is a folder, else on the folder it is in. Only a folder is
/// ever opened (the shell's "explore" verb, the path ending in a separator), never a file,
/// which could run it. Blocks: call it off the page's thread.
pub fn open_folder(path: &Path) -> Shown {
    let folder = match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Shown::Gone,
        _ if path.is_dir() => path.to_path_buf(),
        _ => match path.parent() {
            Some(p) if p.is_dir() => p.to_path_buf(),
            _ => {
                log::warn!("workbench: no folder to show at {}", path.display());
                return Shown::Failed;
            }
        },
    };
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain([0]).collect() };
        let mut dir = folder.clone().into_os_string();
        if !dir.to_string_lossy().ends_with('\\') {
            dir.push("\\");
        }
        let (verb, file) = (wide("explore".as_ref()), wide(&dir));
        // SAFETY: COM is set up for this thread and undone below when it was; both strings are
        // NUL-terminated and live across the call.
        let r = unsafe {
            let com = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            let r = ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
            if com >= 0 {
                CoUninitialize();
            }
            r
        };
        // ShellExecute returns a value above 32 on success.
        if (r as isize) <= 32 {
            log::warn!(
                "workbench: Explorer didn't open {}: {}",
                folder.display(),
                r as isize
            );
            return Shown::Failed;
        }
        Shown::Opened
    }
    #[cfg(not(windows))]
    {
        log::info!("workbench: show {}", folder.display());
        Shown::Opened
    }
}

/// How Show folder went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Opened,
    /// Nothing is there any more.
    Gone,
    Failed,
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
pub(crate) fn group_id(folder: &str) -> String {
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

fn count_nodes(v: &Value) -> usize {
    1 + v["children"]
        .as_array()
        .map(|c| c.iter().map(count_nodes).sum())
        .unwrap_or(0)
}

/// A conversation's tree, under the hub's caps: the newest turns that fit.
pub fn conversation_tree(c: &Conversation) -> Value {
    let turns = c.thread.turns.len();
    let mut first = 0;
    loop {
        let tree = page_from(c, first);
        let fits = count_nodes(&tree) <= TREE_NODES
            && serde_json::to_vec(&tree).map_or(0, |b| b.len()) <= TREE_BYTES;
        if fits || first + 1 >= turns {
            return tree;
        }
        first += (turns - first).div_ceil(2).max(1);
        first = first.min(turns.saturating_sub(1));
    }
}

/// What a step's Undo row button does (A3 S4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UndoButton {
    Undo,
    Redo,
    Show,
}

/// A step's Undo row button's node id, `t{turn}-{item}-u-undo` (or `-u-redo`, `-u-show`), read.
fn undo_button(node: &str) -> Option<(usize, usize, UndoButton)> {
    let rest = node.strip_prefix('t')?;
    let (turn, rest) = rest.split_once('-')?;
    let (item, what) = rest.split_once("-u-")?;
    let what = match what {
        "undo" => UndoButton::Undo,
        "redo" => UndoButton::Redo,
        "show" => UndoButton::Show,
        _ => return None,
    };
    Some((turn.parse().ok()?, item.parse().ok()?, what))
}

/// Opens a file's folder in Explorer with the file selected (Show file, A3 S4); tests pass a
/// recorder instead, so no window opens.
pub type Reveal = Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>;

/// [`Reveal`] on this PC: `explorer.exe /select,"<path>"` from the Windows folder.
pub fn show_in_explorer(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let p = path.display().to_string();
        if p.contains('"') || !path.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a path Explorer can select",
            ));
        }
        let windows = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        // CREATE_NO_WINDOW: no console window; Explorer's own window still opens.
        std::process::Command::new(windows.join("explorer.exe"))
            .creation_flags(0x0800_0000)
            .raw_arg(format!("/select,\"{p}\""))
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Explorer is on Windows only",
        ))
    }
}

/// A card button's node id, `t{turn}-{item}-o{option}`, read.
fn card_button(node: &str) -> Option<(usize, usize, usize)> {
    let rest = node.strip_prefix('t')?;
    let (turn, rest) = rest.split_once('-')?;
    let (item, option) = rest.split_once("-o")?;
    Some((turn.parse().ok()?, item.parse().ok()?, option.parse().ok()?))
}

impl Service {
    /// The app with no live side: Send records the conversation and starts nothing.
    pub fn new(store: Store, engine: Engine, instance: &str) -> Service {
        let last_folder = store
            .entries()
            .iter()
            .max_by_key(|e| e.last_active)
            .map(|e| e.folder.clone());
        let (tx, rx) = mpsc::channel();
        let undo_root = store.dir().join(crate::undo::FOLDER);
        let mut generate = Generate::shipped(store.dir(), store.writable());
        generate.attach(tx.clone());
        Service {
            saved_role: std::sync::Mutex::new(None),
            key_gen: 0,
            store,
            engine,
            instance: instance.into(),
            drafts: BTreeMap::new(),
            convs: HashMap::new(),
            visible: HashSet::new(),
            marks: HashMap::new(),
            last_folder,
            new_pressed: false,
            settings_aside: None,
            out: Vec::new(),
            exit: false,
            setup: None,
            tx,
            rx,
            runners: HashMap::new(),
            lifecycle: Lifecycle::default(),
            quiet: Quiet::default(),
            gen: 0,
            reserved: false,
            gaming: false,
            gaming_get: None,
            deferred_starts: Vec::new(),
            readiness: Readiness::NotChecked,
            room: VecDeque::new(),
            held: HashMap::new(),
            sent_at: HashMap::new(),
            local: None,
            diag: crate::diag::stderr(),
            warm_turns: HashMap::new(),
            start_roles: HashMap::new(),
            reloading: HashMap::new(),
            undo: Undo::new(undo_root),
            undo_refused: HashMap::new(),
            reveal: Arc::new(show_in_explorer),
            show_folder: Arc::new(open_folder),
            forgetting: HashSet::new(),
            closing: HashMap::new(),
            stale_starts: HashSet::new(),
            parked: HashMap::new(),
            retrying: HashSet::new(),
            in_use: Arc::default(),
            leftovers: Vec::new(),
            delete_status: None,
            earlier: Earlier::new(),
            offering: None,
            last_memory_default: std::cell::Cell::new(Memory::Everyday),
            key: crate::key::Row::new(),
            key_waits: Vec::new(),
            generate,
        }
    }

    /// (G5a) Pictures and videos as `generate` has them: the tests' and renders' way in. The
    /// app's own is [`Generate::shipped`], which draws nothing.
    pub fn with_generate(mut self, mut generate: Generate) -> Service {
        generate.attach(self.tx.clone());
        self.generate = generate;
        self
    }

    /// (G5a) Pictures and videos.
    pub fn generate(&self) -> &Generate {
        &self.generate
    }

    /// (wake diagnosis) Where the app's diagnostic lines go (tests: a recorder).
    pub fn with_diag(mut self, sink: crate::diag::Sink) -> Service {
        if let Some(w) = self.warm() {
            w.set_diag(sink.clone());
        }
        self.diag = sink;
        self
    }

    /// (A3 S5) What Show folder does (tests record it).
    pub fn with_show_folder(mut self, show: ShowFolder) -> Service {
        self.show_folder = show;
        self
    }

    /// The app with its engines: Send starts one through `setup`.
    pub fn live(store: Store, engine: Engine, instance: &str, setup: Setup) -> Service {
        let mut s = Service::new(store, engine, instance);
        // (C5) What an earlier run left in the pause file is not true now: nothing is held
        // until the hub says so.
        if let Some(search) = &setup.search {
            search.write_pause(false, false);
        }
        // (W3-3) What the page needs to say which Long sizes are offered, taken once: the route
        // is idle here, and the page never takes its lock again.
        s.offering = setup.route().offering();
        s.setup = Some(Arc::new(setup));
        s
    }

    /// Sets what Show file does (tests: a recorder, so no window opens).
    pub fn set_reveal(&mut self, reveal: Reveal) {
        self.reveal = reveal;
    }

    /// (A3 S4) Removes conversation `id`'s undo copies and journal: delete forever (S5) calls
    /// this after the conversation's engine has ended.
    pub fn drop_undo(&mut self, id: &str) -> std::io::Result<()> {
        self.undo_refused.remove(id);
        self.undo.forget(id)
    }

    /// Sets the live limit and idle time (tests).
    pub fn set_lifecycle(&mut self, lifecycle: Lifecycle) {
        self.lifecycle = lifecycle;
    }

    /// (A3 S2b) With the local route's warm-up: pages coming into sight warm it, its status
    /// line is drawn, and the loop sleeps until `alarm` at most. Only when the engine's route
    /// warms up ([`warm::prewarms`]); an API-key route has none.
    pub fn with_local(mut self, warm: Warm, alarm: Alarm) -> Service {
        if warm::prewarms(&self.engine.route) {
            // (W3-3) A swap asks the loop to close the other idle engines, and waits for it.
            let tx = self.tx.clone();
            warm.set_closer(Arc::new(move |who: &str| {
                let (ack, done) = mpsc::channel();
                tx.send(Input::CloseIdle {
                    except: who.to_string(),
                    ack,
                })
                .is_ok()
                    && done.recv_timeout(CLOSE_IDLE_WAIT).is_ok()
            }));
            warm.set_diag(self.diag.clone());
            self.local = Some((warm, alarm));
            // (SD3) The user's sleep time, from the file, counts from the start (no restart is
            // ever needed for a pick; this is the app's own start and a hand-edited file).
            let _ = self.sleep_setting();
        }
        self
    }

    /// (SD3) The sleep setting as the file says it now, fed to the warm-up (so a hand edit is
    /// seen at the next draw or app start; a pick is fed at once by [`Service::sleep_changed`]).
    /// None where the app has no local route: it has no model to let go.
    fn sleep_setting(&self) -> Option<crate::sleep::Setting> {
        let w = self.warm()?;
        let setting =
            crate::sleep::Setting::read_keeping(self.store.dir(), w.data_idle_s(), w.idle_s());
        w.set_idle_s(setting.seconds);
        Some(setting)
    }

    /// The local route's warm-up, if this route has one.
    pub fn warm(&self) -> Option<&Warm> {
        self.local.as_ref().map(|(w, _)| w)
    }

    /// Where the app's loop hears everything ([`Input`]): the warm-up's wake sends
    /// [`Input::Wake`] here.
    pub fn sender(&self) -> Sender<Input> {
        self.tx.clone()
    }

    /// (G2a) The role `id` began with: what its start recorded, else its entry's.
    fn role_of(&self, id: &str) -> Option<String> {
        match self.start_roles.get(id) {
            Some(r) => r.clone(),
            None => self.store.get(id).and_then(|e| e.role.clone()),
        }
    }

    /// (G2a) Counts a turn for `id` once; the role it is counted under is kept. Some(role) when it
    /// was newly counted.
    fn count_turn(&mut self, id: &str) -> Option<Option<String>> {
        if self.warm_turns.contains_key(id) {
            return None;
        }
        let role = self.role_of(id);
        self.warm_turns.insert(id.to_string(), role.clone());
        Some(role)
    }

    /// Counts a turn for `id` on the warm-up's model as a Send on a live engine does, for tests
    /// that have no engine to run (G2a: the role it is counted under is the one recorded now).
    #[doc(hidden)]
    pub fn count_local_turn(&mut self, id: &str) {
        if let Some(role) = self.count_turn(id) {
            if let Some(w) = self.warm() {
                w.turn_began_for(role.as_deref());
            }
        }
    }

    /// (A3 S2b) `id`'s turn on the warm-up's model ended (its reply, a failed or stopped start,
    /// its engine closed): idle counts from now. Once per counted turn.
    fn warm_turn_ended(&mut self, id: &str) {
        self.start_roles.remove(id);
        if let Some(role) = self.warm_turns.remove(id) {
            if let Some(w) = self.warm() {
                w.turn_ended_for(role.as_deref());
            }
        }
    }

    /// (W3-4b) Whether conversation (or draft) `id` runs with the user's own key. A running
    /// engine's own flag counts first, then the index's route, then a draft's route as it is
    /// now.
    fn is_key(&self, id: &str) -> bool {
        if let Some(r) = self.runners.get(id) {
            return r.key;
        }
        if let Some(e) = self.store.get(id) {
            return Route::of(&e.route) == Route::Key;
        }
        self.drafts
            .get(id)
            .is_some_and(|d| self.draft_route(d) == Route::Key)
    }

    /// (W3-4b) A draft's route as it counts now: Anthropic only while a usable key is saved.
    fn draft_route(&self, d: &Draft) -> Route {
        if d.route == Route::Key && self.key.has_key() {
            Route::Key
        } else {
            Route::Local
        }
    }

    /// (G2a) The roles the last list shows, in the data's order (none before a list was read, or
    /// with no local route).
    fn offered(&self) -> Vec<crate::route_local::Offered> {
        self.warm().map(|w| w.roles().offered()).unwrap_or_default()
    }

    /// (G2a) The role a new conversation asks for: the last pick while its model is shown, else
    /// the first role shown; with no list read yet, the saved pick if the data has it. None where
    /// the data has no roles.
    fn default_role(&self) -> Option<String> {
        let w = self.warm()?;
        let saved = self.saved_role();
        let offered = w.roles().offered();
        let spec = w.roles().spec();
        if offered.is_empty() {
            return spec.resolve_role(saved.as_deref());
        }
        match saved {
            Some(r) if offered.iter().any(|o| o.id == r) => Some(r),
            _ => offered.first().map(|o| o.id.clone()),
        }
    }

    /// (G2a) The last role picked: read from the file once, then kept until the settings are
    /// saved (the draft pages ask on every redraw and every visibility event).
    fn saved_role(&self) -> Option<String> {
        let mut cache = self.saved_role.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .get_or_insert_with(|| keyroute::last_role(self.store.dir()))
            .clone()
    }

    /// (G2a) A draft's role as it counts now: its pick while the page still offers it.
    fn draft_role(&self, d: &Draft) -> Option<String> {
        let offered = self.offered();
        match &d.role {
            Some(r) if offered.is_empty() || offered.iter().any(|o| &o.id == r) => Some(r.clone()),
            _ => self.default_role(),
        }
    }

    /// (G2a) The role page `panel` asks for: a draft's, a conversation's (kept in its entry), or,
    /// for the Workbench page, what the data says it wakes.
    fn panel_role(&self, panel: &str) -> Option<String> {
        let w = self.warm()?;
        match Self::child_of(panel) {
            Some(id) => {
                if let Some(d) = self.drafts.get(id) {
                    self.draft_role(d)
                } else {
                    w.roles()
                        .spec()
                        .resolve_role(self.store.get(id).and_then(|e| e.role.as_deref()))
                }
            }
            None => match w.roles().spec().page_wakes {
                crate::route_local::PageWakes::Wake => {
                    w.roles().spec().wake_role().or_else(|| self.default_role())
                }
                crate::route_local::PageWakes::Next => self.default_role(),
            },
        }
    }

    /// (G2a) The starts in progress plus the messages waiting for room, by role.
    fn local_holds_by(&self) -> std::collections::BTreeMap<String, usize> {
        let mut by = std::collections::BTreeMap::new();
        let Some(w) = self.warm() else { return by };
        let spec = w.roles().spec();
        let mut add = |id: &str| {
            let r = spec
                .resolve_role(self.store.get(id).and_then(|e| e.role.as_deref()))
                .unwrap_or_default();
            *by.entry(r).or_insert(0) += 1;
        };
        for (id, r) in &self.runners {
            if !r.key && r.engine.is_none() {
                add(id);
            }
        }
        for id in self.room.iter().filter(|id| !self.is_key(id)) {
            add(id);
        }
        by
    }

    /// (G2a) The model name shown for a conversation of `role`: the one the last list shows for
    /// it, else the engine's.
    fn role_model_name(&self, role: &Option<String>) -> String {
        let offered = self.offered();
        // With fewer than two models listed the page says the engine's name (as `local_options`
        // does), so the header never differs from the option.
        if offered.len() < 2 {
            return self.engine.model_name.clone();
        }
        offered
            .into_iter()
            .find(|o| Some(&o.id) == role.as_ref())
            .map(|o| o.model)
            .unwrap_or_else(|| self.engine.model_name.clone())
    }

    /// (G2a) The role an entry keeps: none for the first role, so a first-role conversation's
    /// entry is as it was.
    fn new_entry_role(&self, role: &Option<String>) -> Option<String> {
        let w = self.warm()?;
        let first = w.roles().spec().resolve_role(None);
        role.clone().filter(|r| Some(r) != first.as_ref())
    }

    /// (W3-4b) What a new draft starts as: the last pick, when a key can be used.
    fn default_route(&self) -> Route {
        if self.key.has_key() {
            keyroute::last_pick(self.store.dir())
        } else {
            Route::Local
        }
    }

    /// (W3-4b) Whether a page of the hub (`panel`) is one Claude on this PC cares about: the
    /// Workbench page, or a conversation or draft that runs on this PC.
    fn wakes_local(&self, panel: &str) -> bool {
        match Self::child_of(panel) {
            Some(id) => !self.is_key(id),
            None => true,
        }
    }

    /// (W3-4b) The engine starts in progress that run on this PC (a key start holds nothing of
    /// the route).
    fn local_starts(&self) -> usize {
        self.runners
            .values()
            .filter(|r| !r.key && r.engine.is_none())
            .count()
    }

    /// (W3-4b) No engine of the local route runs or starts (key conversations don't count).
    fn local_runners_none(&self) -> bool {
        self.runners.values().all(|r| r.key)
    }

    /// (W3-4b) The messages waiting for room that run on this PC.
    fn local_room(&self) -> usize {
        self.room.iter().filter(|id| !self.is_key(id)).count()
    }

    /// (W3-4b) A failure of `id`'s start or reply, in the words of the gaming or reservation
    /// hold only for a conversation on this PC: a key conversation says its real cause.
    fn during_hold(&self, id: &str, f: Failure, reserved: bool) -> Failure {
        if self.is_key(id) {
            f
        } else {
            during_reservation(f, reserved, self.gaming)
        }
    }

    /// (A3 S2b) The local route's status line, when it has something to say: a live value
    /// (announced when its words change), with Retry after a start that failed.
    /// `model_shown`: the model is named a line above.
    /// For a page that asks for `role` (G2a).
    fn warm_line_for(&self, role: Option<&str>, model_shown: bool) -> Vec<Value> {
        let Some(line) = self.warm().and_then(|w| w.line_for(role, model_shown)) else {
            return Vec::new();
        };
        // On the Workbench page the Engines value announces the wake and the awake state; this
        // line is announced for the rest (the long wake, a failure, Gaming mode, the
        // reservation). A new conversation's page has no Engines value, so it announces all.
        let live = model_shown || !(line.text == warm::words::WAKING || line.tone == "off");
        let mut out = vec![node(
            "value",
            warm::LINE,
            json!({"value": line.text, "tone": line.tone, "live": live}),
        )];
        if line.retry {
            out.push(node(
                "button",
                warm::RETRY,
                json!({"label": warm::words::RETRY, "focus_after": warm::LINE}),
            ));
        }
        out
    }

    /// (A3 S2b) An answer to one of the app's own calls: the hub's word on the server, or the
    /// reservation as it is now.
    pub fn response(&mut self, method: &str, outcome: Result<Value, RpcError>) {
        let Some(w) = self.warm() else { return };
        match method {
            warm::START | warm::STOP => match outcome {
                Ok(v) => {
                    if let Some((state, ours)) = Server::read(&v, w.service()) {
                        Self::say_server(w, state, &v);
                        w.on_server(state, ours);
                    }
                }
                Err(e) => {
                    let denied = e.data.as_ref().is_some_and(|d| d["id"] == "local.denied");
                    let word = if denied {
                        Server::Denied
                    } else {
                        Server::Refused
                    };
                    w.on_server(word, false);
                }
            },
            "facts.get" => {
                if let Ok(v) = outcome {
                    w.on_reserved(v["value"] == true);
                }
            }
            _ => {}
        }
    }

    /// (wake diagnosis) The hub's word on the local server, when it is a failure: one line with
    /// its reason (the hub's own words).
    fn say_server(w: &Warm, state: Server, v: &Value) {
        if state == Server::Failed {
            let reason = v.get("reason").and_then(Value::as_str);
            w.say(&crate::diag::server_failed(w.service(), "failed", reason));
        }
    }

    /// (A3 S2b) Sends the warm-up's hub calls, draws its status line when it changed, and sets
    /// the loop's deadline.
    fn local_flush<R: BufRead, W: Write>(
        &mut self,
        session: &mut Session<R, W>,
    ) -> Result<(), SessionError> {
        let Some((w, alarm)) = self.local.clone() else {
            return Ok(());
        };
        // (SD1) What holds the idle timer: starts in progress and messages waiting for room.
        w.set_holds_by(
            self.local_starts(),
            self.local_room(),
            self.local_holds_by(),
        );
        w.tick();
        // (SD3) A wake that ran past its long time: the conversations waiting on it say so.
        if w.take_long() {
            self.long_wake_words();
        }
        for ask in w.take_asks() {
            session.request(ask.method(), json!({"service": w.service()}))?;
        }
        if w.take_changed() {
            self.page_changed();
            self.redraw_drafts();
        }
        alarm.set(w.deadline());
        Ok(())
    }

    /// (SD3) A wake that has run past its long time: a conversation whose status is the wake's
    /// says so (once; the lock wait and the engine's own start keep their words).
    fn long_wake_words(&mut self) {
        let ids: Vec<String> = self
            .convs
            .iter()
            .filter(|(_, c)| c.preparing.as_deref() == Some(warm::words::WAKING))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(c) = self.convs.get_mut(&id) {
                c.preparing = Some(warm::words::STILL_WAKING_TURN.into());
            }
            self.changed(&id);
        }
    }

    /// (SD3) Gaming mode or the reservation began: no conversation says it is waking.
    fn clear_wake_words(&mut self) {
        let ids: Vec<String> = self
            .convs
            .iter()
            .filter(|(_, c)| {
                matches!(
                    c.preparing.as_deref(),
                    Some(warm::words::WAKING | warm::words::STILL_WAKING_TURN)
                )
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(c) = self.convs.get_mut(&id) {
                c.preparing = None;
            }
            self.changed(&id);
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Conversation `id` as folded now, if it is.
    pub fn conversation(&self, id: &str) -> Option<&Conversation> {
        self.convs.get(id)
    }

    /// Whether conversation `id` has an engine (starting or running).
    pub fn is_live(&self, id: &str) -> bool {
        self.runners.contains_key(id)
    }

    /// (A3 S5) Whether a deleted conversation's cleanup runs or waits for its start.
    pub fn cleaning(&self) -> bool {
        !self.forgetting.is_empty() || !self.parked.is_empty()
    }

    /// (A3 S5) The copies deletes kept, as the Workbench page shows them.
    pub fn kept(&self) -> &[(Pending, Kept)] {
        &self.leftovers
    }

    /// What waits to be sent, oldest first.
    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// Sets a row's mark and lists again.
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

    /// The Workbench page: its heading, states B (no conversations) and C (some), and the
    /// Engines section.
    pub fn page_tree(&self) -> Value {
        let n = self.store.entries().len();
        let mut kids = vec![heading("wb-heading", 1, words::HEADING)];
        if let Some(line) = self.store_words() {
            kids.push(node(
                "label",
                "wb-store",
                json!({"text": line, "tone": "attention"}),
            ));
        }
        kids.extend(self.warm_line_for(self.panel_role(PANEL).as_deref(), false));
        if n == 0 {
            kids.push(node("label", "wb-lead", json!({"text": words::EMPTY})));
            kids.push(with_children(
                node("row", "wb-new-row", json!({})),
                vec![node(
                    "button",
                    "wb-new",
                    json!({"label": words::NEW_BUTTON, "new": true}),
                )],
            ));
            if self.new_pressed {
                kids.push(node(
                    "value",
                    "wb-new-hint",
                    json!({"value": words::PRESS_NEW, "live": true}),
                ));
            }
        } else {
            kids.push(node("label", "wb-count", json!({"text": words::count(n)})));
            kids.push(node("label", "wb-lead", json!({"text": words::OPEN_ONE})));
        }
        kids.extend(self.delete_lines());
        kids.extend(self.earlier.lines(DELETE_STATUS));
        let sleep = self.sleep_setting();
        let view = sleep.as_ref().map(|setting| crate::engines::SleepView {
            state: self.warm().and_then(Warm::sleep_state),
            setting,
        });
        // (W3-3) The default memory for new conversations: read now, so a hand edit is seen; the
        // warm-up asks for it too.
        let memory_view = self.memory_view();
        // (G5a) Pictures and videos: after the conversation lines, before the machinery. Not drawn
        // while there is no runtime and no job, so a PC without them sees nothing.
        kids.extend(self.generate.section(self.gaming));
        let mut engines = crate::engines::section_with(
            &self.readiness,
            self.reserved,
            self.gaming,
            &self.engine.short,
            view.as_ref(),
            memory_view.as_ref(),
        );
        // (W3-4a) The API-key block: after the local rows, before Long conversations.
        if let Some(rows) = engines["children"].as_array_mut() {
            rows.extend(self.key.rows());
        }
        kids.push(engines);
        // (C4a) What Claude does as a conversation grows long: read from the settings file now,
        // so the page shows what the next engine start will use.
        let mut long = crate::long::Long::read(self.store.dir(), &self.engine.id);
        long.aside.clone_from(&self.settings_aside);
        let folders = self.long_folders(&long);
        kids.push(crate::long::section(&long, self.search_hold(), &folders));
        with_children(node("column", "workbench", json!({})), kids)
    }

    /// (W3-3) The Long sizes offered now (one per model); none before the app read the server's
    /// list, or where the model file has no matching pass.
    fn memory_offers(&self) -> Vec<Offer> {
        self.offering
            .as_ref()
            .map(Offering::offers)
            .unwrap_or_default()
    }

    /// (W3-3) The Memory rows' view, read from the files now; the warm-up is told the default.
    fn memory_view(&self) -> Option<memory::View> {
        let offering = self.offering.as_ref()?;
        let defaults = memory::Defaults::read(self.store.dir());
        let view = memory::View::of(offering, &defaults);
        if let Some(w) = self.warm() {
            w.set_memory(
                view.offers
                    .first()
                    .map_or(Memory::Everyday, |(_, s)| s.choice),
            );
        }
        Some(view)
    }

    /// (W3-3) What a new conversation is made with: the default for the model Long is offered
    /// for, else Everyday.
    fn default_memory(&self) -> Memory {
        let Some(offer) = self.memory_offers().into_iter().next() else {
            return Memory::Everyday;
        };
        // A settings file another program holds open for a moment is read again; when it still
        // can't be, the last default seen stays (never Everyday for good because of a lock).
        match memory::Defaults::read_retrying(self.store.dir()) {
            Some(d) => {
                let choice = d.stored(&offer.model).choice;
                self.last_memory_default.set(choice);
                choice
            }
            None => self.last_memory_default.get(),
        }
    }

    /// (W3-3) The Engines choice changed: saved at once under `[memory]` as the model's own key,
    /// used for conversations made after it and by the next wake. A press the page no longer
    /// offers (the box went, or the sizes changed) redraws and says so; a refused save leaves the
    /// file as it was.
    fn memory_default_changed(&mut self, node: &str, value: &Value) -> Result<Value, RpcError> {
        let offers = self.memory_offers();
        let offer = (0..offers.len())
            .find(|i| memory::id_of(memory::CHOICE, *i) == node)
            .map(|i| &offers[i]);
        let pick = offer.and_then(|o| value.as_str().and_then(|said| o.pick(said)));
        let (Some(offer), Some(pick)) = (offer, pick) else {
            self.page_changed();
            return Err(refused(crate::long::STALE));
        };
        let model = offer.model.clone();
        let saved = self.save_setting(|t| memory::edit(&model, pick, t))?;
        if let Some(w) = self.warm() {
            w.set_memory(pick);
        }
        Ok(saved)
    }

    /// (W3-3) The header's Memory for conversation `id`'s model, when Long is offered for it.
    fn memory_header(&self, id: &str) -> Option<memory::Header> {
        let e = self.store.get(id)?;
        // (W3-4b) Memory is about the model loaded on this PC: a conversation with the user's
        // own key has no such choice.
        if Route::of(&e.route) == Route::Key {
            return None;
        }
        let name = self
            .convs
            .get(id)
            .and_then(|c| c.model_name.clone())
            .unwrap_or_else(|| e.model.name.clone());
        let offer = self.memory_offers().into_iter().find(|o| o.is_for(&name))?;
        Some(memory::Header {
            everyday: offer.everyday,
            long: offer.long,
            value: e.memory,
        })
    }

    /// (W3-3) The header's choice follows what is offered now, at every draw of the page.
    fn refresh_memory(&mut self, id: &str) {
        // While a reply streams the header is only drawn, never changed (it follows the file and
        // the list, which a reply doesn't touch): not on the hot path of every update.
        if self
            .convs
            .get(id)
            .is_some_and(|c| c.memory.is_some() && c.phase == Phase::Working)
        {
            return;
        }
        let header = self.memory_header(id);
        if let Some(c) = self.convs.get_mut(id) {
            c.memory = header;
        }
    }

    /// (W3-3) The conversation's Memory was changed in its header. Saved at once on its entry; an
    /// idle engine of this conversation is closed so the next message starts Claude at the new
    /// size, and the page says so until then. Refused, with the box put back: while a reply runs
    /// here; to Everyday when the last reading is above Everyday and Summarize is off; a press
    /// the page no longer offers.
    fn memory_picked(&mut self, id: &str, value: &Value) -> Result<Value, RpcError> {
        let Some(mut entry) = self.store.get(id).cloned() else {
            return Err(gone());
        };
        let Some(header) = self.memory_header(id) else {
            self.changed(id);
            return Err(refused(crate::long::LIST_CHANGED));
        };
        let Some(to) = value.as_str().and_then(|said| header.pick(said)) else {
            self.changed(id);
            return Err(refused(crate::long::LIST_CHANGED));
        };
        let busy = self
            .convs
            .get(id)
            .is_some_and(|c| matches!(c.phase, Phase::Starting | Phase::Working))
            || self.reloading.contains_key(id)
            || self.runners.get(id).is_some_and(|r| r.engine.is_none());
        if busy {
            return Err(refused(memory::REFUSE_RUNNING));
        }
        if to == entry.memory {
            return Ok(json!({}));
        }
        // The last reading of the context: a missing one is never 0, so it never refuses.
        let used = self
            .convs
            .get(id)
            .and_then(|c| c.thread.usage.as_ref())
            .and_then(|u| u.used)
            .filter(|n| *n > header.everyday);
        let summarize = crate::long::Long::read(self.store.dir(), &self.engine.id).auto_compact;
        if to == Memory::Everyday && used.is_some() && !summarize {
            return Err(refused(memory::REFUSE_TOO_LONG));
        }
        entry.memory = to;
        if self.store.put(entry).is_err() {
            return Err(refused(words::NOT_SAVED));
        }
        // An idle engine goes now; the next message starts one at the new size.
        if self.runners.get(id).is_some_and(|r| r.engine.is_some()) {
            self.close_engine_with(id, false);
        }
        if let Some(c) = self.convs.get_mut(id) {
            c.memory_next = Some(memory::next_words(
                to,
                header.everyday,
                header.long,
                used.is_some() && summarize,
            ));
            // The line about the last start is about a size that is no longer asked for.
            c.memory_short = None;
        }
        self.changed(id);
        Ok(json!({}))
    }

    /// (W3-3) Closes the idle engines of every conversation but `except`'s, for a swap: those
    /// with no turn, no reload and no start in progress. They start again at their next message,
    /// on whatever is loaded then.
    fn close_idle_engines(&mut self, except: &str) {
        let ids: Vec<String> = self
            .runners
            .iter()
            .filter(|(id, r)| {
                id.as_str() != except
                    && !r.key
                    && r.engine.is_some()
                    && !self.warm_turns.contains_key(*id)
                    && !self.reloading.contains_key(*id)
                    && self.convs.get(*id).is_some_and(|c| c.phase == Phase::Ready)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.close_engine_with(&id, false);
        }
    }

    /// (W3-3) The starts in progress and the messages waiting for room are told to the warm-up
    /// now, not at the next tick: a swap reads them.
    fn sync_holds(&self) {
        if let Some(w) = self.warm() {
            w.set_holds_by(
                self.local_starts(),
                self.local_room(),
                self.local_holds_by(),
            );
        }
    }

    /// (C4b) The folders of the conversations as the section lists them: most recent first, at
    /// most ten, each with what the search program last said about it (read from its status
    /// file now: no watch, no timer).
    fn long_folders(&self, long: &crate::long::Long) -> crate::long::Folders {
        // With search off the section draws no folders: nothing is listed or read.
        if !long.search {
            return crate::long::Folders::default();
        }
        let paths = crate::folders::distinct(self.store.entries());
        let search = self.store.dir().join("search");
        let handle = self.setup.as_ref().and_then(|s| s.search.as_ref());
        // (With no search handle the home folder isn't known, so it gets a toggle; no tool is
        // offered then, so nothing depends on it.)
        crate::long::folder_rows(&paths, long, &search, &|p| match handle {
            Some(s) => s.too_broad(p),
            None => crate::search::too_broad(p, None),
        })
    }

    /// (C4a) What holds project search, said under its toggle: Gaming mode, then the GPU
    /// reservation (both facts the app already has), then a missing search program (a start
    /// with no setup, as in the page's tests, says nothing).
    fn search_hold(&self) -> crate::long::Hold {
        use crate::long::Hold;
        if self.gaming {
            Hold::Gaming
        } else if self.reserved {
            Hold::Reserved
        } else if self
            .setup
            .as_ref()
            .is_some_and(|s| !s.search.as_ref().is_some_and(|f| f.program_found()))
        {
            Hold::NoProgram
        } else {
            Hold::None
        }
    }

    /// (C4a) A control of the Long conversations section changed: saved at once to
    /// `workbench.toml`, which the next engine start reads. A save that fails is refused with
    /// the page's line (the hub puts the control back); the file is as it was.
    fn long_changed(&mut self, node: &str, value: &Value) -> Result<Value, RpcError> {
        let dir = self.store.dir().to_path_buf();
        let id = self.engine.id.clone();
        let now = crate::long::Long::read(&dir, &id);
        let is_folder = node.starts_with(crate::long::FOLDER_PREFIX);
        let folders = if is_folder {
            self.long_folders(&now)
        } else {
            crate::long::Folders::default()
        };
        let Some(change) = crate::long::Change::from_event(node, value, &now, &folders) else {
            if !crate::long::Change::is_control(node) {
                return Err(RpcError::new(code::INVALID_PARAMS, "no such control"));
            }
            // A value the page no longer offers (the file changed after it was drawn): draw it
            // again as it is now and say so.
            self.page_changed();
            // A folder that left the list says so; a value the page no longer offers says the
            // settings changed.
            let listed = node
                .strip_prefix(crate::long::FOLDER_PREFIX)
                .is_some_and(|k| folders.rows.iter().any(|r| r.key == k && !r.broad));
            return Err(refused(if is_folder && !listed {
                crate::long::LIST_CHANGED
            } else {
                crate::long::STALE
            }));
        };
        self.save_setting(|t| change.edit(&id, t))
    }

    /// (C4a, SD3) Saves one edit of the settings file through [`crate::settings::save`], and
    /// draws the page; a refusal carries the page's words (the hub puts the control back).
    fn save_setting(&mut self, edit: impl FnOnce(&mut toml::Table)) -> Result<Value, RpcError> {
        let dir = self.store.dir().to_path_buf();
        let id = self.engine.id.clone();
        // The next read of the role pick sees the file as this save leaves it.
        *self.saved_role.lock().unwrap_or_else(|e| e.into_inner()) = None;
        match crate::settings::save(&dir, &id, edit) {
            Ok(saved) => {
                if let crate::settings::Saved::SetAside(to) = saved {
                    log::warn!(
                        "workbench: the settings file couldn't be read; it was kept as {}",
                        to.display()
                    );
                    self.settings_aside = Some(to);
                }
                self.page_changed();
                Ok(json!({}))
            }
            Err(e) => {
                log::warn!("workbench: the setting wasn't saved: {e}");
                Err(refused(&if e.locked {
                    crate::long::save_locked_words(&dir.join(crate::settings::FILE))
                } else {
                    crate::long::SAVE_FAILED.to_string()
                }))
            }
        }
    }

    /// (SD3) The sleep choice changed: saved at once as `local_sleep_after_s`, and the idle timer
    /// counts again from now with no restart. A value the page no longer shows is stale (the
    /// page is drawn again and says so); a refused save leaves the file and the timer as they
    /// were.
    fn sleep_changed(&mut self, value: &Value) -> Result<Value, RpcError> {
        let Some(w) = self.warm().cloned() else {
            return Err(RpcError::new(code::INVALID_PARAMS, "no such control"));
        };
        let now =
            crate::sleep::Setting::read_keeping(self.store.dir(), w.data_idle_s(), w.idle_s());
        let Some(seconds) = value.as_str().and_then(|said| now.pick(said)) else {
            self.page_changed();
            return Err(refused(crate::long::STALE));
        };
        let saved = self.save_setting(|t| crate::sleep::edit(seconds, t))?;
        w.set_idle_s(seconds);
        Ok(saved)
    }

    /// (A3 S5) The last delete's line, then one line per copy a delete kept, each with Try
    /// again or Show folder (§4.2 C, L).
    fn delete_lines(&self) -> Vec<Value> {
        let mut out = Vec::new();
        if let Some((text, tone)) = &self.delete_status {
            out.push(node(
                "value",
                DELETE_STATUS,
                json!({"value": text, "tone": tone, "live": true}),
            ));
        }
        for (p, kept) in &self.leftovers {
            let action = kept.action();
            // Try again says what happens on the status line; Show folder leaves the keyboard
            // on the line it is about (both always there when pressed).
            let (button, focus) = match action {
                KeptAction::TryAgain => (kept_node(&p.id, "again"), DELETE_STATUS.to_string()),
                KeptAction::ShowFolder => (kept_node(&p.id, "show"), kept_node(&p.id, "")),
            };
            out.push(with_children(
                node("column", &kept_node(&p.id, "box"), json!({})),
                vec![
                    node(
                        "label",
                        &kept_node(&p.id, ""),
                        json!({
                            "text": kept.words(&self.engine.short, &pending_title(p)),
                            "tone": "attention",
                        }),
                    ),
                    with_children(
                        node("row", &kept_node(&p.id, "buttons"), json!({})),
                        vec![node(
                            "button",
                            &button,
                            json!({"label": action.label(), "focus_after": focus}),
                        )],
                    ),
                ],
            ));
        }
        out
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

    fn row(&self, id: &str, title: String, action: Option<RowAction>) -> ChildRow {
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
            action,
        }
    }

    /// (A3 S5) A saved conversation's row action: Delete, with the hub's confirm.
    fn delete_action(&self, e: &Entry, title: &str) -> RowAction {
        let name = shown(&folder_name(Path::new(&e.folder)), TITLE_CHARS);
        let folder = if name.is_empty() {
            shown(&e.folder, TITLE_CHARS)
        } else {
            name
        };
        RowAction {
            label: words::DELETE.into(),
            ask: delete::ask(title, &folder, &self.engine.short),
            confirm: words::DELETE_FOREVER.into(),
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
            let title = Self::row_title(e);
            let action = Some(self.delete_action(e, &title));
            add(&e.folder, e.last_active, self.row(&e.id, title, action));
        }
        // A draft has nothing to delete: closing its page drops it.
        for (id, d) in &self.drafts {
            if let Some(folder) = &d.folder {
                add(folder, d.created, self.row(id, words::NEW.into(), None));
            }
        }
        groups.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        // (A3 S7) Thicket's conversations go last, in a group of their own; the
        // app's own take the rest of the caps.
        let earlier = self.earlier.group();
        // (G5a) Pictures and videos stand among the folders by their newest row's activity, and
        // are sent even with no rows (so that their New works on a PC that made nothing yet).
        let made = self.generate.group();
        let mut left = ROWS
            .saturating_sub(earlier.as_ref().map_or(0, |g| g.rows.len()))
            .saturating_sub(made.as_ref().map_or(0, |(g, _)| g.rows.len()));
        let mut out = Vec::new();
        let mut activity = Vec::new();
        for (folder, newest, mut rows) in groups
            .into_iter()
            .take(GROUPS - usize::from(earlier.is_some()) - usize::from(made.is_some()))
        {
            if left == 0 {
                break;
            }
            activity.push(newest);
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
        if let Some((group, newest)) = made {
            let at = activity
                .iter()
                .position(|a| *a < newest)
                .unwrap_or(out.len());
            out.insert(at, group);
        }
        out.extend(earlier);
        UiChildren {
            panel: PANEL.into(),
            new: Some(words::NEW.into()),
            groups: out,
            more: None,
        }
    }

    fn list(&mut self) {
        self.share_in_use();
        let list = self.children();
        // An earlier conversation's New button carries its folder's group, when it has one.
        let ids = list.groups.iter().map(|g| g.id.clone()).collect();
        self.earlier.set_groups(ids);
        // One list waiting is enough: a newer one replaces it.
        self.out.retain(|o| !matches!(o, Out::Children(_)));
        self.out.push(Out::Children(list));
    }

    fn page_changed(&mut self) {
        let reg = self.registration();
        self.out.retain(|o| !matches!(o, Out::Register(_)));
        self.out.push(Out::Register(reg));
    }

    /// A new conversation's page (state D), as a new draft would start: on the last pick.
    pub fn draft_tree(&self, folder: Option<&str>) -> Value {
        self.draft_tree_for(folder, self.default_route())
    }

    /// (G2a) The local options the choice shows: one per role the last list shows when there are
    /// two or more (N1), else the one of today. Each is the role it means and its words.
    fn local_options(&self) -> Vec<(Option<String>, String)> {
        let offered = self.offered();
        if offered.len() < 2 {
            let model = shown(&self.engine.model_name, 120);
            return vec![(None, keyroute::local_option(&model))];
        }
        offered
            .iter()
            .map(|o| {
                (
                    Some(o.id.clone()),
                    keyroute::role_option(o.words.as_deref(), &shown(&o.model, 120)),
                )
            })
            .collect()
    }

    /// (W3-4b) Draft `id`'s page, as it is now.
    fn draft_page(&self, id: &str) -> Option<Value> {
        let d = self.drafts.get(id)?;
        Some(self.draft_tree_role(d.folder.as_deref(), self.draft_route(d), self.draft_role(d)))
    }

    /// (W3-4b) Every draft's page again (the key came or went, or the local route's line moved).
    fn redraw_drafts(&mut self) {
        let ids: Vec<String> = self.drafts.keys().cloned().collect();
        for id in ids {
            if let Some(tree) = self.draft_page(&id) {
                self.set_page(&id, words::NEW.into(), tree);
            }
        }
    }

    /// A new conversation's page on `route`: with a usable key a choice, "Runs on", between this
    /// PC and Anthropic; without one today's line, and no choice (the step, saving a key in
    /// Engines, is said there). On Anthropic the page has no line about this PC.
    pub fn draft_tree_for(&self, folder: Option<&str>, route: Route) -> Value {
        self.draft_tree_role(folder, route, self.default_role())
    }

    /// [`Service::draft_tree_for`] with the local role asked for (G2a): two or more local
    /// options make the choice even with no key saved, and a note (N3) under it.
    fn draft_tree_role(&self, folder: Option<&str>, route: Route, role: Option<String>) -> Value {
        let model = shown(&self.engine.model_name, 120);
        let on_key = route == Route::Key && self.key.has_key();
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
        let locals = self.local_options();
        let many = locals.len() > 1;
        let runs_on = if self.key.has_key() || many {
            let mut options: Vec<String> = locals.iter().map(|(_, t)| t.clone()).collect();
            let value = if on_key {
                keyroute::KEY_OPTION.to_string()
            } else {
                locals
                    .iter()
                    .find(|(r, _)| *r == role)
                    .unwrap_or(&locals[0])
                    .1
                    .clone()
            };
            if self.key.has_key() {
                options.push(keyroute::KEY_OPTION.to_string());
            }
            node(
                "choice",
                keyroute::CHOICE,
                json!({"label": keyroute::LABEL, "options": options, "value": value}),
            )
        } else {
            node(
                "label",
                keyroute::CHOICE,
                json!({"text": words::runs_on(&model)}),
            )
        };
        let mut kids = vec![pick, runs_on];
        if !on_key {
            if many {
                let offered = self.offered();
                let n = crate::route_local::roles::switch_seconds(&offered);
                kids.push(node(
                    "label",
                    keyroute::SWITCH_NOTE,
                    json!({"text": keyroute::switch_note(n), "tone": "off"}),
                ));
            }
            kids.extend(self.warm_line_for(role.as_deref(), true));
        }
        kids.extend([
            node("label", "wb-asks", json!({"text": words::ASKS})),
            node(
                "text_input",
                COMPOSER,
                json!({"label": words::MESSAGE, "hint": words::HINT, "multiline": true,
                       "send": words::SEND, "home": true, "activity": true}),
            ),
        ]);
        with_children(node("column", "wb-new", json!({})), kids)
    }

    /// Conversation `e` folded from its transcript (no engine runs for it). A reply that was
    /// running when the app stopped ends as interrupted, and that end is written once.
    fn fold(&self, e: &Entry) -> Result<Conversation, std::io::Error> {
        let mut c = Conversation::new(
            PathBuf::from(&e.folder),
            &self.engine.short,
            &self.engine.safe_mode,
        );
        c.model_name = Some(e.model.name.clone());
        c.session = e.session.clone();
        // (W3-4b) The engine it began with: its title says so, and the cost so far is shown.
        c.key_route = Route::of(&e.route) == Route::Key;
        c.show_cost = c.key_route;
        let lines = match self.store.read_transcript(&e.id) {
            Ok(l) => l,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err),
        };
        transcript::fold(&mut c, &lines);
        if transcript::open_turn(&c) {
            let end = TurnEnd::Stopped(INTERRUPTED.into());
            if let Err(err) = self.store.append(&e.id, &transcript::end_line(&end)) {
                log::warn!("workbench: couldn't write the interrupted turn's end: {err}");
            }
            c.thread.end(end);
        }
        // An engine had this conversation once: it was closed (to save memory, or with the app).
        if c.session.is_some() {
            c.phase = Phase::Closed;
        }
        Ok(c)
    }

    fn child_of(panel: &str) -> Option<&str> {
        let (parent, child) = panel.split_once('.')?;
        (parent == PANEL && store::id_ok(child)).then_some(child)
    }

    /// (A3 S7) The earlier Workbench's id of child page `panel` (`workbench.e-<id>`).
    fn earlier_of(panel: &str) -> Option<&str> {
        let (parent, child) = panel.split_once('.')?;
        (parent == PANEL).then_some(())?;
        earlier::of_child(child)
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
        let route = self.default_route();
        let role = self.default_role();
        let tree = self.draft_tree_role(folder.as_deref(), route, role.clone());
        self.drafts.insert(
            id.clone(),
            Draft {
                folder,
                created: store::now_ms(),
                route,
                role,
            },
        );
        self.visible.insert(id.clone());
        self.list();
        Ok(ChildOpened {
            child: Some(id),
            title: words::NEW.into(),
            tree,
        })
    }

    fn set_page(&mut self, id: &str, title: String, tree: Value) {
        let panel = format!("{PANEL}.{id}");
        // A newer tree of the same page replaces one not sent yet.
        self.out
            .retain(|o| !matches!(o, Out::Set(s) if s.panel == panel));
        self.out.push(Out::Set(UiChildSet {
            panel,
            title: Some(title),
            tree,
        }));
        self.sent_at.insert(id.to_string(), Instant::now());
        self.held.remove(id);
    }

    /// Conversation `id`'s page changed: its tree goes now, or when the patch rate allows (at
    /// most one a page per [`PAGE_EVERY`]). Only open pages get trees.
    fn touch_page(&mut self, id: &str) {
        if !self.visible.contains(id) || !self.convs.contains_key(id) {
            return;
        }
        let now = Instant::now();
        match self.sent_at.get(id) {
            Some(at) if now.duration_since(*at) < PAGE_EVERY => {
                self.held.entry(id.to_string()).or_insert(*at + PAGE_EVERY);
            }
            _ => self.send_page(id),
        }
    }

    fn send_page(&mut self, id: &str) {
        let (Some(c), Some(e)) = (self.convs.get(id), self.store.get(id)) else {
            return;
        };
        let (title, tree) = (Self::row_title(e), conversation_tree(c));
        self.set_page(id, title, tree);
    }

    /// (A3 S4) The Undo rows of conversation `id`, from its journal and the last refused
    /// presses.
    fn refresh_undo(&mut self, id: &str) {
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        let Some(j) = self.undo.journal(id, &c.folder) else {
            return;
        };
        let mut view = j.view(&c.thread);
        for (tool, r) in self.undo_refused.get(id).into_iter().flatten() {
            if let Some(v) = view.get_mut(tool) {
                v.refusal = Some(r.clone());
            }
        }
        c.undo = view;
    }

    /// The row's mark follows the conversation, and its page is drawn again.
    fn changed(&mut self, id: &str) {
        self.refresh_undo(id);
        self.refresh_memory(id);
        if let Some(c) = self.convs.get(id) {
            let m = RowMark::of(c);
            if self.marks.get(id).copied().unwrap_or_default() != m {
                self.mark(id, m);
            }
        }
        self.touch_page(id);
    }

    /// When the app's loop must wake next with nothing to read: a held page tree, an idle
    /// engine's close. None: wait for input only.
    pub fn next_wake(&self) -> Option<Instant> {
        let page = self.held.values().min().copied();
        let idle = self
            .setup
            .as_ref()
            .and_then(|_| self.lifecycle.next_deadline());
        // (A3 S2b) The local route's one idle deadline.
        let warm = self.warm().and_then(Warm::deadline);
        // (A3 S7) A call to the earlier Workbench not answered, a Delete the hub waits on.
        let earlier = self.earlier.deadline();
        // (W3-4e) A key conversation's quiet time, one deadline each.
        let quiet = self.quiet.next();
        [page, idle, warm, earlier, quiet]
            .into_iter()
            .flatten()
            .min()
    }

    /// (W3-4e) The rule for "Still waiting for Anthropic", read at every moment the engine says
    /// something or the turn changes: the conversation has a deadline of
    /// [`crate::quiet::STILL_WAITING_AFTER`] from `now` if and only if it runs with the user's
    /// key, is working, is not paused or stopped, shows no card waiting and has no tool running
    /// (compaction is one). Otherwise it has none. Either way the line goes back to "working".
    fn requiet(&mut self, id: &str, now: Instant) {
        let live = self
            .runners
            .get(id)
            .is_some_and(|r| !r.stop.load(Ordering::SeqCst));
        let arm = live
            && self.convs.get_mut(id).is_some_and(|c| {
                c.still_waiting = false;
                c.key_route
                    && c.phase == Phase::Working
                    && !c.held()
                    && c.thread.waiting() == 0
                    && !c.tool_running()
            });
        if arm {
            self.quiet.arm(id, now);
        } else {
            self.quiet.clear(id);
            if let Some(c) = self.convs.get_mut(id) {
                c.still_waiting = false;
            }
        }
    }

    /// (W3-4e) `id`'s quiet deadline, for tests.
    pub fn quiet_deadline(&self, id: &str) -> Option<Instant> {
        self.quiet.deadline(id)
    }

    /// (W3-4e) The running engine's start number for `id`, for tests that say what the engine
    /// says without a process.
    pub fn engine_gen(&self, id: &str) -> Option<u64> {
        self.runners.get(id).map(|r| r.gen)
    }

    /// The time came: held trees go, idle engines close.
    pub fn wake(&mut self, now: Instant) {
        let due: Vec<String> = self
            .held
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            self.send_page(&id);
        }
        // (W3-4e) A quiet time ran out: the line says so, once; nothing re-arms it until the
        // engine says something.
        for id in self.quiet.due(now) {
            if let Some(c) = self.convs.get_mut(&id) {
                if c.key_route && c.phase == Phase::Working {
                    c.still_waiting = true;
                    self.changed(&id);
                }
            }
        }
        if self.earlier.deadline().is_some_and(|at| at <= now) {
            self.earlier.expire(now);
            self.earlier_effects();
        }
        if self.setup.is_some() {
            for id in self.lifecycle.due(now) {
                self.close_engine(&id);
            }
        }
    }

    /// Every held tree goes now (tests and renders).
    pub fn flush_pages(&mut self) {
        let ids: Vec<String> = self.held.keys().cloned().collect();
        for id in ids {
            self.send_page(&id);
        }
    }

    /// Writes one line to `id`'s transcript. A line that can't be written is logged: the
    /// conversation goes on, and the page shows what happened.
    fn record(&self, id: &str, line: &Value) {
        if let Err(e) = self.store.append(id, line) {
            log::warn!("workbench: couldn't write to the transcript of {id}: {e}");
        }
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
        if let Some(tree) = self.draft_page(id) {
            self.set_page(id, words::NEW.into(), tree);
        }
        self.list();
        Ok(json!({}))
    }

    /// (W3-4b) The user picked where draft `id` runs. Saved at once as the default for the next
    /// new conversation (C4a's save refusals as they are); This PC again wakes Claude on this PC
    /// as opening the page does, Anthropic leaves it alone. A press the page no longer offers
    /// (the key went) redraws and says so.
    fn route_picked(&mut self, id: &str, value: &Value) -> Result<Value, RpcError> {
        if !self.drafts.contains_key(id) {
            return Err(refused(words::GONE));
        }
        let said = value.as_str();
        let locals = self.local_options();
        // (G2a) A local option is one of the words on the page now; Anthropic only with a key.
        let local = said.and_then(|t| locals.iter().find(|(_, o)| o == t));
        let pick = match (said, local) {
            (_, Some(_)) => Some(Route::Local),
            (Some(t), None) if t == keyroute::KEY_OPTION && self.key.has_key() => Some(Route::Key),
            _ => None,
        };
        let Some(pick) = pick else {
            if let Some(tree) = self.draft_page(id) {
                self.set_page(id, words::NEW.into(), tree);
            }
            return Err(refused(crate::long::STALE));
        };
        let role = local.and_then(|(r, _)| r.clone());
        self.save_setting(|t| {
            keyroute::edit(pick, t);
            if let Some(r) = &role {
                keyroute::edit_role(r, t);
            }
        })?;
        if let Some(d) = self.drafts.get_mut(id) {
            d.route = pick;
            if role.is_some() {
                d.role = role.clone();
            }
        }
        let panel = format!("{PANEL}.{id}");
        let asks = self.panel_role(&panel);
        if let Some(w) = self.warm() {
            match pick {
                Route::Key => {
                    w.visibility(&panel, "hidden");
                }
                Route::Local => {
                    w.visibility_for(&panel, "visible", asks.as_deref());
                    // A pick is the user's own act on the page (the page opening is not one,
                    // #1946): the model it wants wakes now.
                    w.begin_for(asks.as_deref());
                }
            }
        }
        if let Some(tree) = self.draft_page(id) {
            self.set_page(id, words::NEW.into(), tree);
        }
        Ok(json!({}))
    }

    /// The user pressed Send with `text` on child `id`.
    fn submit(&mut self, id: &str, text: &str) -> Result<Value, RpcError> {
        if text.trim().is_empty() {
            return Ok(json!({}));
        }
        // (A3 S2b) Send during warm-up waits for it; Send with nothing warm starts it.
        // A Send on a running engine only counts as input: its model is checked, and loaded
        // again under its own name, by the reload (SD1), never by a new warm-up beside it.
        let running = self.runners.get(id).is_some_and(|r| r.engine.is_some());
        // (W3-4b) A conversation with the user's own key leaves Claude on this PC alone.
        let key = self.is_key(id);
        if let (Some(w), false) = (self.warm(), key) {
            if running {
                w.input();
            } else {
                w.begin_for(self.panel_role(&format!("{PANEL}.{id}")).as_deref());
            }
        }
        // A store that can't be written refuses before anything is written, transcripts too.
        if !self.store.writable() {
            return Err(refused(
                &self
                    .store_words()
                    .unwrap_or_else(|| words::NOT_SAVED.into()),
            ));
        }
        let prompt = transcript::prompt_line(text);
        if let Some(draft) = self.drafts.get(id).cloned() {
            let route = self.draft_route(&draft);
            let draft_role = self.draft_role(&draft);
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
            // (W3-4b) The engine it begins with, kept for good: a key only while one is usable.
            let key = route == Route::Key;
            let entry = Entry {
                id: id.into(),
                title,
                title_from: TitleFrom::Message,
                folder: folder.clone(),
                route: if key {
                    Route::Key.name().into()
                } else {
                    self.engine.route.clone()
                },
                engine: self.engine.id.clone(),
                engine_version: self.engine.version.clone(),
                // The engine's own list of Claude models says which model a key conversation
                // runs: no pin and no name of ours.
                model: if key {
                    ModelPin {
                        pin: None,
                        name: String::new(),
                    }
                } else {
                    ModelPin {
                        pin: self.engine.pin.clone(),
                        name: self.role_model_name(&draft_role),
                    }
                },
                session: None,
                user_mode: None,
                created: now,
                last_active: now,
                // (W3-3) The Engines default at this moment, kept for good (a key conversation
                // has no Memory choice: Claude's own window).
                memory: if key {
                    Memory::Everyday
                } else {
                    self.default_memory()
                },
                // (G2a) Kept for good; the first role is not written (as `memory`).
                role: if key {
                    None
                } else {
                    self.new_entry_role(&draft_role)
                },
            };
            // The transcript first: an index entry never points at a message that is lost.
            if self.store.append(id, &prompt).is_err() {
                let _ = self.store.drop_transcript(id);
                return Err(refused(words::NOT_SAVED));
            }
            if self.store.put(entry).is_err() {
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
            if key {
                c.key_route = true;
                c.show_cost = true;
            } else {
                c.model_name = Some(self.role_model_name(&draft_role));
            }
            c.send(text);
            self.convs.insert(id.into(), c);
            self.visible.insert(id.into());
            self.go(id, text);
            self.list();
            self.page_changed();
            return Ok(json!({}));
        }
        let Some(mut entry) = self.store.get(id).cloned() else {
            return Err(gone());
        };
        if !self.convs.contains_key(id) {
            let c = self.fold(&entry).map_err(|_| refused(words::CANT_READ))?;
            self.convs.insert(id.into(), c);
        }
        let c = self.convs.get(id).expect("folded above");
        if c.held() {
            return Err(refused(words::PAUSED));
        }
        if matches!(c.phase, Phase::Starting | Phase::Working) {
            return Err(refused(words::BUSY));
        }
        if self.store.append(id, &prompt).is_err() {
            return Err(refused(words::NOT_SAVED));
        }
        entry.last_active = store::now_ms();
        // The message is in the transcript; a failed index write only leaves the order stale.
        let _ = self.store.put(entry);
        if let Some(c) = self.convs.get_mut(id) {
            if c.phase == Phase::Closed {
                c.phase = Phase::Ready;
            }
            c.send(text);
        }
        self.go(id, text);
        self.list();
        Ok(json!({}))
    }

    /// Message `text` (on the page and in the transcript already) goes to `id`'s engine: at
    /// once to a running one, else a start, or it waits for room (the live limit).
    fn go(&mut self, id: &str, text: &str) {
        let Some(setup) = self.setup.clone() else {
            // No live side: recorded only (S1).
            self.changed(id);
            return;
        };
        let _ = setup;
        let now = Instant::now();
        self.lifecycle.touch(id, now);
        let running = self
            .runners
            .get(id)
            .and_then(|r| r.engine.clone())
            .zip(self.convs.get(id).and_then(|c| c.session.clone()));
        if let Some((engine, session)) = running {
            // A Stop of an earlier reply holds no card of this one.
            if let Some(r) = self.runners.get(id) {
                r.stop.store(false, Ordering::SeqCst);
            }
            // (SD1) The local route's model may have been let go since this engine started:
            // it is checked, and loaded again if need be, before the message goes.
            if let (Some(w), Some(p), Some(gen)) = (
                self.warm().cloned(),
                self.runners.get(id).and_then(|r| r.prepared.clone()),
                self.runners.get(id).map(|r| r.gen),
            ) {
                // (W3-3) A start that was shorter than the conversation asks (our own memory
                // shortage or a busy model, never another program's load) may be swapped for
                // the larger size at this message, if it fits now.
                let upgrade = p
                    .short
                    .is_some_and(|s| matches!(s.cause, Cause::Memory | Cause::Busy))
                    .then(|| self.store.get(id).map(|e| e.memory))
                    .flatten();
                self.begin_reload(id, text, w, p, gen, upgrade);
                self.changed(id);
                return;
            }
            self.send_live(id, text, &engine, &session);
            self.changed(id);
            return;
        }
        self.admit_and_start(id, text);
        self.changed(id);
    }

    /// Message `text` goes to `id`'s running engine now.
    fn send_live(
        &mut self,
        id: &str,
        text: &str,
        engine: &Arc<hideout_acp::Engine>,
        session: &str,
    ) {
        let now = Instant::now();
        let (out, noted) = self.outgoing(id, text);
        match engine.prompt(session, &out) {
            Ok(()) => {
                self.noted(id, noted);
                // (A3 S2b) A turn on a live engine: idle waits until it ends.
                if self.warm().is_some() && !self.is_key(id) {
                    if let Some(role) = self.count_turn(id) {
                        if let Some(w) = self.warm() {
                            w.turn_began_for(role.as_deref());
                        }
                    }
                }
                if let Some(c) = self.convs.get_mut(id) {
                    c.phase = Phase::Working;
                }
                self.lifecycle.set(id, Activity::Working, now);
                self.requiet(id, now);
            }
            Err(e) => self.end_turn(id, TurnEnd::Failed(e.failure())),
        }
    }

    /// (SD1) A Send on a running engine of the local route: a turn is counted on the model at
    /// once (no spindown runs meanwhile), and off this thread its model is looked for and loaded
    /// again if it is gone ([`Warm::reload`]). The answer comes back as [`Input::Reloaded`].
    fn begin_reload(
        &mut self,
        id: &str,
        text: &str,
        warm: Warm,
        p: Prepared,
        gen: u64,
        upgrade: Option<Memory>,
    ) {
        let stop = self
            .runners
            .get(id)
            .map(|r| r.stop.clone())
            .unwrap_or_default();
        if let Some(role) = self.count_turn(id) {
            warm.turn_began_for(role.as_deref());
        }
        // (SD3) A model that is gone (spun down, or being unloaded now) is a wake from the moment
        // of the Send; one that is there shows nothing more than the start's own words.
        let waking = matches!(warm.warmth(), Warmth::Cold | Warmth::Failed(_)) && !warm.held_now();
        if let Some(c) = self.convs.get_mut(id) {
            c.phase = Phase::Starting;
            c.preparing = waking.then(|| {
                if warm.long_wake() {
                    warm::words::STILL_WAKING_TURN.to_string()
                } else {
                    warm::words::WAKING.to_string()
                }
            });
        }
        self.lifecycle.set(id, Activity::Working, Instant::now());
        self.quiet.clear(id);
        if let Some(c) = self.convs.get_mut(id) {
            c.still_waiting = false;
        }
        self.reloading
            .insert(id.to_string(), (gen, text.to_string()));
        // This turn is counted: the swap's holds are read against it.
        self.sync_holds();
        live::reload(warm, p, id.to_string(), gen, stop, self.tx.clone(), upgrade);
    }

    /// (SD1) The reload's answer: the message goes on a model that is there, or the idle engine
    /// is closed and the start is the ordinary one, or the turn fails with the refusal's words.
    fn reloaded(&mut self, id: &str, gen: u64, result: Reload, short: Option<Short>) {
        let mine = self.reloading.get(id).is_some_and(|(g, _)| *g == gen);
        if !mine || !self.current(id, gen) {
            // Stopped, closed or deleted meanwhile: nothing more is done for it.
            if mine {
                self.reloading.remove(id);
            }
            return;
        }
        let Some((_, text)) = self.reloading.remove(id) else {
            return;
        };
        let now = Instant::now();
        // (W3-3) A Long size that failed to load: the line, and every later message, know it.
        if let Some(s) = short {
            if let Some(p) = self.runners.get_mut(id).and_then(|r| r.prepared.as_mut()) {
                p.short = Some(s);
            }
            if let Some(c) = self.convs.get_mut(id) {
                c.memory_short = Some(crate::route_local::ladder::short_words(&s));
            }
        }
        match result {
            Reload::Present | Reload::Reloaded => {
                let live = self
                    .runners
                    .get(id)
                    .and_then(|r| r.engine.clone())
                    .zip(self.convs.get(id).and_then(|c| c.session.clone()));
                match live {
                    Some((engine, session)) => {
                        if let Some(c) = self.convs.get_mut(id) {
                            c.preparing = None;
                        }
                        self.send_live(id, &text, &engine, &session)
                    }
                    None => self.end_turn(id, TurnEnd::Failed(Failure::EngineStopped)),
                }
            }
            Reload::Restart => self.restart_engine(id, &text),
            Reload::Refused(NotPrepared::Refused(f)) => {
                let f = during_reservation(f, self.reserved, self.gaming);
                self.end_turn(id, TurnEnd::Failed(f));
                self.lifecycle.set(id, Activity::Idle, now);
            }
            Reload::Refused(NotPrepared::Stopped) => {
                self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
                self.lifecycle.set(id, Activity::Idle, now);
            }
        }
        self.changed(id);
    }

    /// (SD1) `id`'s idle engine can't be given its model again: it is let go (its session kept,
    /// the model not unloaded for it) and message `text` starts the ordinary way, which resumes
    /// the session.
    fn restart_engine(&mut self, id: &str, text: &str) {
        let Some(old) = self.runners.remove(id) else {
            return;
        };
        old.stop.store(true, Ordering::SeqCst);
        self.lifecycle.closed(id);
        self.warm_turn_ended(id);
        let session = self.convs.get(id).and_then(|c| c.session.clone());
        if let Some(c) = self.convs.get_mut(id) {
            c.engine_live = false;
        }
        // The new start first: the model is not unloaded for the engine that goes.
        self.admit_and_start(id, text);
        self.after_close(Some(id), old.engine, session, false);
    }

    /// `id`'s message starts an engine, waits for room, or closes another engine first.
    fn admit_and_start(&mut self, id: &str, text: &str) {
        match self.lifecycle.admit(id) {
            hideout_acp::Admit::Wait => {
                if let Some(c) = self.convs.get_mut(id) {
                    c.phase = Phase::Starting;
                    c.waiting_room = true;
                }
                if !self.room.iter().any(|r| r == id) {
                    self.room.push_back(id.to_string());
                }
            }
            hideout_acp::Admit::CloseFirst(other) => {
                self.close_engine(&other);
                self.start_engine(id, text);
            }
            hideout_acp::Admit::Start | hideout_acp::Admit::Live => self.start_engine(id, text),
        }
    }

    /// Starts `id`'s engine for message `text` (off this thread).
    fn start_engine(&mut self, id: &str, text: &str) {
        let (Some(setup), Some(entry)) = (self.setup.clone(), self.store.get(id).cloned()) else {
            return;
        };
        self.gen += 1;
        self.start_roles.insert(id.to_string(), entry.role.clone());
        let stop = Arc::new(AtomicBool::new(false));
        // (W3-4b) A conversation with the user's own key: nothing of the local route is read,
        // asked, queued or held for it.
        let key = Route::of(&entry.route) == Route::Key;
        self.runners.insert(
            id.to_string(),
            Runner {
                gen: self.gen,
                stop: stop.clone(),
                engine: None,
                text: text.to_string(),
                prepared: None,
                key,
                retire: false,
                key_gen: self.key_gen,
            },
        );
        self.share_in_use();
        // A start counts against the live limit from now.
        self.lifecycle.started(id, Instant::now());
        if key {
            // A small process using no graphics card: Gaming mode never closes it.
            self.lifecycle.unaffected_by_gaming(id);
        }
        if let Some(c) = self.convs.get_mut(id) {
            c.phase = Phase::Starting;
            c.preparing = None;
            c.waiting_room = false;
            c.route_note = None;
            c.memory_short = None;
            c.memory_next = None;
        }
        // This start is a hold the warm-up reads at once (a swap in another conversation).
        if !key {
            self.sync_holds();
        }
        let job = StartJob {
            id: id.to_string(),
            gen: self.gen,
            folder: PathBuf::from(&entry.folder),
            session: entry.session.clone(),
            reserved: self.reserved,
            stop,
            memory: entry.memory,
            warm: if key { None } else { self.warm().cloned() },
            key,
            role: entry.role.clone(),
        };
        if key {
            // The key is read from the hub for this start (its answer begins the start); the
            // first read of Gaming mode is not waited for, a key start loads nothing.
            self.key_waits.push(keyroute::Wait {
                id: id.to_string(),
                gen: job.gen,
                job: Some((setup, job)),
                req: None,
            });
            return;
        }
        // The first read of Gaming mode is still out: the start waits for its answer.
        if self.gaming_get.is_some() {
            self.deferred_starts.push((setup, job));
            return;
        }
        self.begin_start(setup, job, None);
    }

    /// Starts the engine, or, with Gaming mode on, no engine starts and no model loads, from
    /// Send, Retry or the queue. Only a start on this PC is refused: a start with the user's own
    /// key (`key` is its key, read for this start) uses no graphics card and loads nothing, so
    /// Gaming mode never stops it. The refusal comes back as a start's own, so the turn fails
    /// with its words and Retry.
    fn begin_start(&mut self, setup: Arc<Setup>, job: StartJob, key: Option<hideout_acp::Secret>) {
        if let Some(key) = key {
            live::start_key(setup, job, key, self.tx.clone());
            return;
        }
        if job.key {
            // A key start with no key never reaches this PC's route.
            let _ = self.tx.send(Input::Started {
                id: job.id,
                gen: job.gen,
                result: Err(live::NotStarted::Refused(Failure::NeedsKey)),
            });
            return;
        }
        if self.gaming {
            let _ = self.tx.send(Input::Started {
                id: job.id,
                gen: job.gen,
                result: Err(live::NotStarted::Refused(Failure::Gaming)),
            });
            return;
        }
        live::start(setup, job, self.tx.clone());
    }

    /// (W3-4b) The hub's answer to a key start's `secrets.get`. A start no longer current (Stop,
    /// a second press, a delete) drops the key and starts nothing; otherwise a key of the right
    /// shape begins the start, and anything else ends it with the plan's words. The key goes
    /// into the start's thread and from there only into the engine's environment.
    fn key_read_answered(&mut self, wait: keyroute::Wait, outcome: Result<Value, RpcError>) {
        let keyroute::Wait { id, gen, job, .. } = wait;
        let read = keyroute::read(outcome);
        if !self.current(&id, gen) {
            // `read` drops here: zeroed. A delete that waited for this start is let go.
            self.started(&id, gen, Err(NotStarted::Stopped));
            return;
        }
        let Some((setup, job)) = job else { return };
        match read {
            Ok(secret) => self.begin_start(setup, job, Some(secret)),
            Err(f) => {
                // The Engines row learns what the hub says now (an event, no timer).
                self.key.want_read();
                self.started(&id, gen, Err(NotStarted::Refused(f)));
            }
        }
    }

    /// (W3-4c) What a key conversation's turn showed about the key: Anthropic refused it
    /// (Engines says so until a Save, a Remove or a reply that works), or a reply came back
    /// (the refusal is over). Other turns and conversations on this PC say nothing about it.
    fn key_news(&mut self, id: &str, end: &TurnEnd) {
        if !self.is_key(id) {
            return;
        }
        // An engine that began with a key since replaced or removed says nothing of the new one.
        if self
            .runners
            .get(id)
            .is_some_and(|r| r.key_gen != self.key_gen)
        {
            return;
        }
        let before = self.key.is_refused();
        match end {
            TurnEnd::Failed(Failure::KeyRefused) => self.key.key_refused(),
            // Anthropic took the key only if a reply came back: text or a tool call.
            TurnEnd::Stopped(why)
                if matches!(why.as_str(), "end_turn" | "max_tokens" | "refusal")
                    && self.produced_reply(id) =>
            {
                self.key.key_worked()
            }
            _ => {}
        }
        if before != self.key.is_refused() {
            self.page_changed();
        }
    }

    /// Whether the conversation's latest turn holds a reply: some text or a tool call.
    fn produced_reply(&self, id: &str) -> bool {
        self.convs
            .get(id)
            .and_then(|c| c.thread.turns.last())
            .is_some_and(|t| {
                t.items.iter().any(|i| match i {
                    Item::Text(x) => !x.trim().is_empty(),
                    Item::Tool(_) => true,
                    _ => false,
                })
            })
    }

    /// Ends `id`'s running turn with `end`, written first.
    fn end_turn(&mut self, id: &str, end: TurnEnd) {
        self.warm_turn_ended(id);
        self.quiet.clear(id);
        let Some(c) = self.convs.get_mut(id) else {
            return;
        };
        c.still_waiting = false;
        if !transcript::open_turn(c) {
            c.phase = Phase::Ready;
            return;
        }
        let line = transcript::end_line(&end);
        let for_key = end.clone();
        c.thread.end(end);
        c.phase = Phase::Ready;
        // "Still working" is no longer true.
        if let Some(said) = self.undo_refused.get_mut(id) {
            said.retain(|_, r| !matches!(r, Refusal::Running { .. }));
        }
        c.preparing = None;
        c.waiting_room = false;
        self.record(id, &line);
        self.key_news(id, &for_key);
    }

    /// Closes `id`'s engine (idle, the live limit, gaming): off this thread, the session closed
    /// first. With the last local engine gone, the route unloads what it loaded.
    fn close_engine(&mut self, id: &str) {
        self.close_engine_with(id, true);
    }

    /// [`Service::close_engine`]; with `release` false the model is not unloaded when this was
    /// the last engine (W3-3: a Memory change or a swap closes an engine whose model is about
    /// to be used again, and a background unload landing after the next start's load would take
    /// it from under it).
    fn close_engine_with(&mut self, id: &str, release: bool) {
        let Some(r) = self.runners.remove(id) else {
            return;
        };
        // (W3-4b) A key engine closing never unloads what Claude on this PC loaded.
        let release = release && !r.key;
        r.stop.store(true, Ordering::SeqCst);
        self.reloading.remove(id);
        self.lifecycle.closed(id);
        self.quiet.clear(id);
        self.warm_turn_ended(id);
        let session = self.convs.get(id).and_then(|c| c.session.clone());
        if let Some(c) = self.convs.get_mut(id) {
            c.engine_live = false;
            c.still_waiting = false;
            if matches!(c.phase, Phase::Ready) && c.session.is_some() {
                c.phase = Phase::Closed;
            }
        }
        if !self.visible.contains(id) {
            self.convs.remove(id);
        }
        match r.engine {
            Some(engine) => {
                self.after_close_with(Some(id), Some(engine), session, false, release);
            }
            None => {
                // Still starting: it may open a session yet, which `started` ends.
                self.stale_start(id, r.gen);
                self.after_close_with(None, None, None, false, release);
            }
        }
        self.changed(id);
    }

    /// A start of `id` (`gen`) was stopped before its engine came: it counts as an engine
    /// still ending until `started` hears from it.
    fn stale_start(&mut self, id: &str, gen: u64) {
        if self.stale_starts.insert((id.to_string(), gen)) {
            *self.closing.entry(id.to_string()).or_default() += 1;
        }
    }

    /// An engine is let go, off this thread: its reply cancelled (`cancel`), its session
    /// closed, then the engine and every process of its job ended and waited for; then, when
    /// no engine is left, the route's own loads unloaded. With `id`, the engine counts in
    /// `closing` until [`Input::Closed`] says it ended.
    fn after_close(
        &mut self,
        id: Option<&str>,
        engine: Option<Arc<hideout_acp::Engine>>,
        session: Option<String>,
        cancel: bool,
    ) {
        self.after_close_with(id, engine, session, cancel, true);
    }

    fn after_close_with(
        &mut self,
        id: Option<&str>,
        engine: Option<Arc<hideout_acp::Engine>>,
        session: Option<String>,
        cancel: bool,
        release: bool,
    ) {
        if let Some(id) = id {
            *self.closing.entry(id.to_string()).or_default() += 1;
        }
        let release = release && self.local_runners_none();
        let setup = self.setup.clone();
        let warm = self.warm().cloned();
        let tx = self.tx.clone();
        let tracked = id.map(str::to_string);
        let said = session.clone();
        let started = live::background("workbench-close", move || {
            let released = match engine {
                Some(e) => end_engine(e, session.as_deref(), cancel),
                None => true,
            };
            if let Some(id) = tracked {
                let _ = tx.send(Input::Closed {
                    id,
                    session,
                    released,
                });
            }
            if let (true, Some(setup)) = (release, setup) {
                setup.route().release(&*setup.machine);
                // (A3 S2b) The next Send warms up again.
                if let Some(w) = warm {
                    w.released();
                }
            }
        });
        if let (false, Some(id)) = (started, id) {
            self.on_closed(id, said, false);
        }
    }

    /// (A3 S5) One of `id`'s engines ended (`released`: all of its processes too). A delete
    /// waiting for it learns the session it had, and its cleanup runs once none is left.
    fn on_closed(&mut self, id: &str, session: Option<String>, released: bool) {
        if let Some(n) = self.closing.get_mut(id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.closing.remove(id);
            }
        }
        if let Some((p, all)) = self.parked.get_mut(id) {
            *all &= released;
            if let (None, Some(s)) = (&p.session, session) {
                p.session = Some(s);
                // The cleanup record names the session the engine opened meanwhile.
                if let Err(e) = self.store.remove(&p.id, p.clone()) {
                    log::warn!("workbench: couldn't record the new session: {e}");
                }
            }
        }
        if self.closing.contains_key(id) {
            return;
        }
        if let Some((p, all)) = self.parked.remove(id) {
            if all {
                self.launch_cleanup(p);
            } else {
                // An engine that may still hold or write its files: nothing is removed.
                log::warn!("workbench: {id}'s engine didn't end: its cleanup waits");
                self.forgetting.insert(id.to_string());
                self.forgot(
                    id,
                    Err(Kept::Busy {
                        path: PathBuf::from(&p.folder),
                        why: delete::Why::Other,
                        removed: Vec::new(),
                        ours: false,
                    }),
                );
            }
        }
    }

    /// One message waiting for room may start now.
    fn next_in_room(&mut self) {
        while let Some(id) = self.room.front().cloned() {
            match self.lifecycle.admit(&id) {
                hideout_acp::Admit::Wait => return,
                hideout_acp::Admit::CloseFirst(other) => self.close_engine(&other),
                _ => {}
            }
            self.room.pop_front();
            let text = self
                .convs
                .get(&id)
                .and_then(|c| c.thread.turns.last().map(|t| t.user.clone()))
                .unwrap_or_default();
            self.start_engine(&id, &text);
            self.changed(&id);
        }
    }

    /// Something from a start, an engine or a Test.
    pub fn on_input(&mut self, input: Input) {
        match input {
            Input::Hub(_) | Input::Wake => {}
            Input::CloseIdle { except, ack } => {
                self.close_idle_engines(&except);
                let _ = ack.send(());
            }
            Input::Step { id, gen, words } => {
                // (SD3) A wake that is already long says so from the first word.
                let words =
                    if words == warm::words::WAKING && self.warm().is_some_and(Warm::long_wake) {
                        warm::words::STILL_WAKING_TURN.to_string()
                    } else {
                        words
                    };
                if self.current(&id, gen) {
                    if let Some(c) = self.convs.get_mut(&id) {
                        c.preparing = Some(words);
                    }
                    self.changed(&id);
                }
            }
            Input::Prepared {
                id,
                gen,
                note,
                short,
                model,
            } => {
                // (A3 S2b) The start's `for_turn` counted a turn on the warm-up's model: it is
                // this conversation's until its turn ends; a start no longer current gives it
                // back at once.
                if let Some(w) = self.warm().cloned() {
                    let role = self.role_of(&id);
                    let counted = self.current(&id, gen) && self.count_turn(&id).is_some();
                    if !counted {
                        w.turn_ended_for(role.as_deref());
                    }
                }
                if self.current(&id, gen) {
                    if let Some(c) = self.convs.get_mut(&id) {
                        c.preparing = None;
                        c.route_note = note;
                        c.memory_short = short;
                        c.model_name = Some(model.clone());
                    }
                    if let Some(mut e) = self.store.get(&id).cloned() {
                        if e.model.name != model {
                            e.model.name = model;
                            let _ = self.store.put(e);
                        }
                    }
                    self.changed(&id);
                }
            }
            Input::Started { id, gen, result } => self.started(&id, gen, result),
            Input::Reloaded {
                id,
                gen,
                result,
                short,
            } => self.reloaded(&id, gen, result, short),
            Input::Engine { id, gen, ev } => self.engine_event(&id, gen, ev),
            Input::Tested(r) => {
                self.readiness = r;
                self.page_changed();
            }
            Input::Forgot { id, result } => self.forgot(&id, result),
            Input::Closed {
                id,
                session,
                released,
            } => self.on_closed(&id, session, released),
            Input::Shown { id, path, shown } => self.shown_folder(&id, &path, shown),
            Input::Earlier(made) => {
                self.earlier.made(made);
                self.earlier_effects();
            }
            Input::Generate(made) => {
                self.generate.made(made);
                self.generate_effects();
            }
        }
    }

    fn current(&self, id: &str, gen: u64) -> bool {
        self.runners.get(id).is_some_and(|r| r.gen == gen)
    }

    fn started(&mut self, id: &str, gen: u64, result: Result<Box<Started>, NotStarted>) {
        if !self.current(id, gen) {
            // Stopped, closed or deleted meanwhile: an engine that started anyway ends, and
            // a delete waiting for it learns its session (A3 S5).
            let stale = self.stale_starts.remove(&(id.to_string(), gen));
            if let Ok(s) = result {
                let session = Some(s.opened.session.clone());
                let deleted = self.parked.contains_key(id);
                // A key engine (no preparation) never unloads the local route's model.
                let release = s.prepared.is_some();
                self.after_close_with(Some(id), Some(s.engine), session, deleted, release);
            }
            if stale {
                self.on_closed(id, None, true);
            }
            return;
        }
        let s = match result {
            Ok(s) => s,
            Err(why) => {
                let key = self.is_key(id);
                self.runners.remove(id);
                self.lifecycle.closed(id);
                self.warm_turn_ended(id);
                match why {
                    NotStarted::Refused(f) => {
                        let f = self.during_hold(id, f, false);
                        if let Some(c) = self.convs.get_mut(id) {
                            c.engine_live = false;
                        }
                        self.end_turn(id, TurnEnd::Failed(f));
                    }
                    NotStarted::Stopped => {
                        self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
                    }
                }
                if !key && self.local_runners_none() {
                    // A start that loaded and then failed leaves nothing loaded behind.
                    self.after_close(None, None, None, false);
                }
                self.changed(id);
                self.next_in_room();
                return;
            }
        };
        let session = s.opened.session.clone();
        // The session is in the index before any prompt: a crash still leaves delete something
        // to find (plan A3 §2.1).
        if let Some(mut e) = self.store.get(id).cloned() {
            if e.session.as_deref() != Some(session.as_str()) || e.user_mode.is_some() {
                e.session = Some(session.clone());
                // Resume and load set the safe mode again.
                e.user_mode = None;
                if let Err(err) = self.store.put(e) {
                    log::warn!("workbench: couldn't write the session to the index: {err}");
                }
            }
        }
        let mode = s.opened.modes.as_ref().map(|m| m.current.as_str());
        self.record(id, &transcript::opened_line(&session, s.how, mode));
        if let Some(c) = self.convs.get_mut(id) {
            // A new engine run: the cost of the earlier ones is kept (it never falls).
            c.thread.engine_began();
        }
        // A load replays the whole history: only what the transcript lacks is kept and drawn,
        // in the turn it belongs to (plan A3 §2.2.5; review 1764 S5).
        if !s.replayed.is_empty() {
            let lines = self.store.read_transcript(id).unwrap_or_default();
            let missing = transcript::missing(&lines, &s.replayed);
            for u in &missing {
                self.record(id, &transcript::recovered_line(u));
            }
            if let Some(c) = self.convs.get_mut(id) {
                transcript::recover(c, &missing);
            }
        }
        let text = self
            .runners
            .get(id)
            .map(|r| r.text.clone())
            .unwrap_or_default();
        let stop = self
            .runners
            .get(id)
            .is_some_and(|r| r.stop.load(Ordering::SeqCst));
        if let Some(r) = self.runners.get_mut(id) {
            r.engine = Some(s.engine.clone());
            r.prepared = s.prepared.clone();
        }
        if let Some(c) = self.convs.get_mut(id) {
            c.opened(&s.opened, s.show_cost);
            c.user_mode = None;
            c.engine_live = true;
            c.preparing = None;
        }
        let now = Instant::now();
        if stop {
            self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
            self.lifecycle.set(id, Activity::Idle, now);
        } else {
            let (out, noted) = self.outgoing(id, &text);
            match s.engine.prompt(&session, &out) {
                Ok(()) => {
                    self.noted(id, noted);
                    if let Some(c) = self.convs.get_mut(id) {
                        c.phase = Phase::Working;
                    }
                    self.lifecycle.set(id, Activity::Working, now);
                    self.requiet(id, now);
                }
                Err(e) => {
                    self.end_turn(id, TurnEnd::Failed(e.failure()));
                    self.lifecycle.set(id, Activity::Idle, now);
                }
            }
        }
        self.changed(id);
    }

    fn engine_event(&mut self, id: &str, gen: u64, ev: EngineEvent) {
        if !self.current(id, gen) {
            return;
        }
        let Some(engine) = self.runners.get(id).and_then(|r| r.engine.clone()) else {
            return;
        };
        if !self.convs.contains_key(id) {
            // A live conversation is always folded; one dropped meanwhile is folded again.
            let Some(e) = self.store.get(id).cloned() else {
                return;
            };
            match self.fold(&e) {
                Ok(mut c) => {
                    c.phase = Phase::Working;
                    c.engine_live = true;
                    self.convs.insert(id.to_string(), c);
                }
                Err(_) => return,
            }
        }
        let now = Instant::now();
        // A reply's failure while the GPU is set aside is the reservation's (Thicket's Free GPU
        // unloaded the model under it).
        let ev = match ev {
            EngineEvent::TurnEnded {
                session,
                end: TurnEnd::Failed(f),
            } => EngineEvent::TurnEnded {
                session,
                end: TurnEnd::Failed(self.during_hold(id, f, self.reserved)),
            },
            ev => ev,
        };
        match &ev {
            EngineEvent::Stderr(line) => {
                log::debug!("workbench: engine of {id}: {line}");
                return;
            }
            EngineEvent::Ended => {
                self.record(id, &transcript::event_line(&ev).expect("kept"));
                let failure = self.during_hold(id, Failure::EngineStopped, self.reserved);
                if self.convs.get(id).is_some_and(transcript::open_turn) {
                    self.end_turn(id, TurnEnd::Failed(failure));
                }
                if let Some(c) = self.convs.get_mut(id) {
                    c.on_event(&ev, &*engine);
                    c.engine_live = false;
                    if c.session.is_some()
                        && c.thread
                            .turns
                            .last()
                            .is_some_and(|t| !matches!(t.end, Some(TurnEnd::Failed(_))))
                    {
                        c.phase = Phase::Closed;
                    }
                }
                let key = self.is_key(id);
                self.runners.remove(id);
                self.requiet(id, now);
                self.lifecycle.closed(id);
                self.after_close_with(Some(id), Some(engine), None, false, !key);
                self.changed(id);
                self.next_in_room();
                return;
            }
            _ => {}
        }
        // (A3 S4) A card's files are copied before the card is drawn, so before any answer can
        // go: in Manual mode the engine writes only after the answer.
        if let EngineEvent::Permission { params, .. } = &ev {
            self.copy_for_card(id, params);
        }
        if let Some(line) = transcript::event_line(&ev) {
            self.record(id, &line);
        }
        if let Some(c) = self.convs.get_mut(id) {
            c.on_event(&ev, &*engine);
        }
        // (A3 S4) An edit announced (copied now, racing the write) or ended (its mark).
        if let EngineEvent::Update { update, .. } = &ev {
            self.journal_step(id, update);
        }
        match &ev {
            EngineEvent::Permission { .. } => self.lifecycle.set(id, Activity::Waiting, now),
            EngineEvent::PermissionExpired { .. } => {
                let waiting = self.convs.get(id).is_some_and(|c| c.thread.waiting() > 0);
                if !waiting {
                    self.lifecycle.set(id, Activity::Working, now);
                }
            }
            EngineEvent::TurnEnded { end, .. } => {
                self.key_news(id, end);
                if let Some(r) = self.runners.get_mut(id) {
                    r.text.clear();
                }
                self.lifecycle.set(id, Activity::Idle, now);
                // (A3 S2b) Idle on the warm-up's model counts from here.
                self.warm_turn_ended(id);
                self.next_in_room();
                self.requiet(id, now);
                // (W3-4b) The key changed during the reply: this engine goes now.
                if self.runners.get(id).is_some_and(|r| r.retire) {
                    self.close_engine_with(id, false);
                    return;
                }
            }
            EngineEvent::Update { update, .. }
                if update["sessionUpdate"] == "session_info_update" =>
            {
                if let Some(t) = update["title"].as_str() {
                    self.engine_title(id, t);
                }
            }
            _ => {}
        }
        // (W3-4e) Anything the engine said (not its stderr, which returned above) is news.
        self.requiet(id, now);
        self.changed(id);
    }

    /// (A3 S4) The card's files are copied, before the card is drawn or answered.
    fn copy_for_card(&mut self, id: &str, params: &Value) {
        let Some(c) = self.convs.get(id) else {
            return;
        };
        let known = params
            .pointer("/toolCall/toolCallId")
            .and_then(Value::as_str)
            .and_then(|t| c.thread.tool(t));
        let Some(a) = Approval::parse(params, known) else {
            return;
        };
        if let Some(j) = self.undo.journal(id, &c.folder) {
            j.before(&a.tool, Source::Card);
        }
        self.undo.trim();
    }

    /// (A3 S4) A tool call's update: an edit still running is copied if it isn't yet (Accept
    /// edits and Auto raise no card); one that ended gets its mark, or its copies go.
    fn journal_step(&mut self, id: &str, update: &Value) {
        if !matches!(
            update["sessionUpdate"].as_str(),
            Some("tool_call" | "tool_call_update")
        ) {
            return;
        }
        let Some(c) = self.convs.get(id) else {
            return;
        };
        let Some(id_of) = update["toolCallId"].as_str() else {
            return;
        };
        let Some(mut tool) = c.thread.tool(id_of).cloned() else {
            return;
        };
        // A step whose line came only from its updates keeps its kind and files on its card.
        if !tool.kind.changes_files() {
            let card = c
                .thread
                .turns
                .iter()
                .flat_map(|t| &t.items)
                .find_map(|i| match i {
                    Item::Approval { approval, .. } if approval.tool.id == id_of => {
                        Some(approval.tool.clone())
                    }
                    _ => None,
                });
            if let Some(card) = card {
                let status = tool.status;
                tool = card;
                tool.status = status;
            }
        }
        let Some(j) = self.undo.journal(id, &c.folder) else {
            return;
        };
        match tool.status {
            ToolStatus::Pending | ToolStatus::InProgress => j.before(&tool, Source::Pending),
            ToolStatus::Completed | ToolStatus::Failed => {
                j.ended(&tool, update.get("content").is_some())
            }
        }
        self.undo.trim();
    }

    /// (A3 S4) The message as it goes to Claude: after an Undo or Redo not told yet, one plain
    /// note first (Hub decision Q4). The note, when one goes with it.
    fn outgoing(&mut self, id: &str, text: &str) -> (String, Option<String>) {
        let Some(folder) = self.convs.get(id).map(|c| c.folder.clone()) else {
            return (text.to_string(), None);
        };
        let Some(note) = self.undo.journal(id, &folder).and_then(|j| j.note()) else {
            return (text.to_string(), None);
        };
        (format!("{note}\n\n{text}"), Some(note))
    }

    /// (A3 S4) The note went out: written to the transcript (once, as it went), and it isn't
    /// said again.
    fn noted(&mut self, id: &str, note: Option<String>) {
        let Some(note) = note else {
            return;
        };
        self.record(id, &transcript::note_line(&note));
        let Some(folder) = self.convs.get(id).map(|c| c.folder.clone()) else {
            return;
        };
        if let Some(j) = self.undo.journal(id, &folder) {
            j.noted();
        }
    }

    /// (A3 S4) Undo, Redo or Show file on step `item` of turn `turn`. A refusal is drawn on the
    /// step's line with what to do next, so the press itself is answered `{}`.
    fn undo_press(
        &mut self,
        id: &str,
        turn: usize,
        item: usize,
        what: UndoButton,
    ) -> Result<Value, RpcError> {
        if !self.convs.contains_key(id) {
            let Some(e) = self.store.get(id).cloned() else {
                return Err(gone());
            };
            let c = self.fold(&e).map_err(|_| refused(words::CANT_READ))?;
            self.convs.insert(id.to_string(), c);
        }
        let c = &self.convs[id];
        let Some(tool) = c
            .thread
            .turns
            .get(turn)
            .and_then(|t| t.items.get(item))
            .and_then(crate::page::item_tool)
            .map(str::to_string)
        else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let (folder, busy) = (
            c.folder.clone(),
            matches!(c.phase, Phase::Starting | Phase::Working),
        );
        let mut lines = Vec::new();
        let said = self.undo_refused.entry(id.to_string()).or_default();
        match what {
            UndoButton::Show => {
                if let Some(Refusal::Drift { path, redo } | Refusal::RevealFailed { path, redo }) =
                    said.get(&tool).cloned()
                {
                    let there = crate::undo::inside(&folder, &path).is_ok() && path.is_file();
                    if !there {
                        said.insert(tool, Refusal::Gone { redo, path });
                    } else if let Err(e) = (self.reveal)(&path) {
                        log::warn!("workbench: Show file: {e}");
                        said.insert(tool, Refusal::RevealFailed { redo, path });
                    } else {
                        said.insert(tool, Refusal::Drift { redo, path });
                    }
                }
            }
            UndoButton::Undo | UndoButton::Redo if busy => {
                said.insert(
                    tool,
                    Refusal::Running {
                        redo: what == UndoButton::Redo,
                    },
                );
            }
            UndoButton::Undo | UndoButton::Redo => {
                let redo = what == UndoButton::Redo;
                let Some(j) = self.undo.journal(id, &folder) else {
                    return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
                };
                let r = if redo { j.redo(&tool) } else { j.undo(&tool) };
                let paths = j.paths(&tool);
                match r {
                    Ok(false) => {
                        said.remove(&tool);
                    }
                    Ok(true) => {
                        for p in paths {
                            lines.push(transcript::undo_line(redo, &tool, &p));
                        }
                        said.remove(&tool);
                    }
                    Err(r) => {
                        said.insert(tool, r);
                    }
                }
            }
        }
        for l in &lines {
            self.record(id, l);
        }
        self.undo.trim();
        self.changed(id);
        Ok(json!({}))
    }

    /// The engine titled the conversation (`session_info_update`).
    fn engine_title(&mut self, id: &str, title: &str) {
        let title: String = title.trim().chars().take(store::TITLE_KEPT).collect();
        let Some(mut e) = self.store.get(id).cloned() else {
            return;
        };
        if title.is_empty() || (e.title == title && e.title_from == TitleFrom::Engine) {
            return;
        }
        e.title = title;
        e.title_from = TitleFrom::Engine;
        if self.store.put(e).is_ok() {
            self.list();
        }
    }

    /// A card's option was pressed: the answer is written, then sent.
    fn answer(
        &mut self,
        id: &str,
        turn: usize,
        item: usize,
        option: usize,
    ) -> Result<Value, RpcError> {
        // After Stop every card was answered no: a press in the moment before the page lost
        // its buttons records nothing (review 1764 M1).
        if self
            .runners
            .get(id)
            .is_some_and(|r| r.stop.load(Ordering::SeqCst))
        {
            return Err(refused(words::STOPPED_CARD));
        }
        let Some(c) = self.convs.get(id) else {
            return Err(refused(words::NOT_RUNNING));
        };
        let Some(Item::Approval {
            approval,
            answer: None,
        }) = c.thread.turns.get(turn).and_then(|t| t.items.get(item))
        else {
            return Err(refused(words::ANSWERED));
        };
        let Some(opt) = approval.options.get(option) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let tool = approval.tool.id.clone();
        let (Some(ticket), Some(engine)) = (
            c.ticket_of(&tool),
            self.runners.get(id).and_then(|r| r.engine.clone()),
        ) else {
            return Err(refused(words::NOT_RUNNING));
        };
        let answer = Answer::Selected(opt.id.clone());
        let minutes = (c.card_limit.as_secs() / 60).max(1);
        // The card is taken first, so no deadline or cancel answers it meanwhile; one no
        // longer held (its time ran out a moment ago) records nothing (review 1764 S4).
        let Some(card) = engine.take(ticket) else {
            return Err(refused(&words::card_expired(minutes, &self.engine.short)));
        };
        // Written (and on the disk) before the engine hears it.
        if self
            .store
            .append(id, &transcript::answer_line(ticket, &tool, &answer))
            .is_err()
        {
            // A taken card is always answered: no, as nothing could be kept.
            let _ = engine.answer_taken(card, Answer::Cancelled);
            if let Some(c) = self.convs.get_mut(id) {
                c.answered(ticket, Answer::Cancelled);
            }
            self.changed(id);
            return Err(refused(words::NOT_SAVED));
        }
        if engine.answer_taken(card, answer.clone()).is_err() {
            return Err(refused(words::NOT_RUNNING));
        }
        if let Some(c) = self.convs.get_mut(id) {
            c.answered(ticket, answer);
            if c.thread.waiting() == 0 {
                self.lifecycle.set(id, Activity::Working, Instant::now());
            }
        }
        self.requiet(id, Instant::now());
        self.changed(id);
        Ok(json!({}))
    }

    /// Stop: a message waiting for room is let go, a start is stopped (nothing more loads),
    /// a running reply is cancelled (its cards answered no).
    fn stop(&mut self, id: &str) -> Result<Value, RpcError> {
        if let Some(at) = self.room.iter().position(|r| r == id) {
            self.room.remove(at);
            self.record(id, &transcript::stop_line());
            self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
            self.changed(id);
            return Ok(json!({}));
        }
        let Some(r) = self.runners.get(id) else {
            return Ok(json!({}));
        };
        r.stop.store(true, Ordering::SeqCst);
        // (W3-4e) Gone at the press, not at the engine's answer.
        self.requiet(id, Instant::now());
        self.record(id, &transcript::stop_line());
        // (SD1) Stop while the model is checked or loaded again for this Send: the page is free
        // at once, the engine stays, and what the check still does is let go when it ends.
        if self.reloading.remove(id).is_some() {
            self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
            self.lifecycle.set(id, Activity::Idle, Instant::now());
            self.changed(id);
            return Ok(json!({}));
        }
        // Every waiting card is answered no on the page and in the file now, before the cancel
        // answers it in the engine: its buttons go at once (review 1764 M1).
        let waiting = self
            .convs
            .get(id)
            .map(Conversation::waiting_tickets)
            .unwrap_or_default();
        for (ticket, tool) in waiting {
            self.record(
                id,
                &transcript::answer_line(ticket, &tool, &Answer::Cancelled),
            );
            if let Some(c) = self.convs.get_mut(id) {
                c.answered(ticket, Answer::Cancelled);
            }
        }
        let Some(r) = self.runners.get(id) else {
            return Ok(json!({}));
        };
        match (
            r.engine.clone(),
            self.convs.get(id).and_then(|c| c.session.clone()),
        ) {
            (Some(engine), Some(session)) => {
                if engine.cancel(&session).is_err() {
                    self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
                }
            }
            _ => {
                // Still starting: the page is free at once; what the start still does is let go
                // when it ends.
                self.runners.remove(id);
                self.lifecycle.closed(id);
                if let Some(c) = self.convs.get_mut(id) {
                    c.engine_live = false;
                }
                self.end_turn(id, TurnEnd::Stopped("cancelled".into()));
                self.next_in_room();
            }
        }
        self.changed(id);
        Ok(json!({}))
    }

    /// The user picked a mode on the chip.
    fn pick_mode(&mut self, id: &str, value: &Value) -> Result<Value, RpcError> {
        let Some(c) = self.convs.get(id) else {
            return Err(refused(words::MODE_LATER));
        };
        let Some(modes) = &c.modes else {
            return Err(refused(words::MODE_LATER));
        };
        let name = value.as_str().unwrap_or_default();
        let Some(mode) = modes
            .available
            .iter()
            .map(|(m, _)| m)
            .find(|m| modes.name_of(m) == name || *m == name)
            .cloned()
        else {
            return Err(RpcError::new(code::INVALID_PARAMS, "no such mode"));
        };
        let (Some(engine), Some(session)) = (
            self.runners.get(id).and_then(|r| r.engine.clone()),
            c.session.clone(),
        ) else {
            return Err(refused(words::MODE_LATER));
        };
        if let Err(e) = engine.set_mode(&session, &mode) {
            log::warn!("workbench: the engine refused mode {mode:?}: {e}");
            return Err(refused(words::MODE_REFUSED));
        }
        self.record(id, &transcript::mode_line(&mode));
        if let Some(c) = self.convs.get_mut(id) {
            c.picked_mode(&mode);
        }
        if let Some(mut e) = self.store.get(id).cloned() {
            e.user_mode = (mode != self.engine.safe_mode).then_some(mode);
            let _ = self.store.put(e);
        }
        self.changed(id);
        Ok(json!({}))
    }

    /// Retry on a failed turn: its message is sent again.
    fn retry_turn(&mut self, id: &str, turn: usize) -> Result<Value, RpcError> {
        let text = self
            .convs
            .get(id)
            .and_then(|c| c.thread.turns.get(turn))
            .map(|t| t.user.clone())
            .ok_or_else(|| RpcError::new(code::UNSUPPORTED, "no such control"))?;
        self.submit(id, &text)
    }

    /// Retry on the paused line: the mode or the model is set back.
    fn retry_notice(&mut self, id: &str) -> Result<Value, RpcError> {
        let Some(engine) = self.runners.get(id).and_then(|r| r.engine.clone()) else {
            return Err(refused(words::NOT_RUNNING));
        };
        if let Some(c) = self.convs.get_mut(id) {
            c.retry(&*engine);
        }
        self.changed(id);
        Ok(json!({}))
    }

    /// The Engines section's Test: off this thread; it never loads a model.
    fn test(&mut self) -> Result<Value, RpcError> {
        let Some(setup) = self.setup.clone() else {
            return Ok(json!({}));
        };
        self.readiness = Readiness::Checking;
        self.page_changed();
        let tx = self.tx.clone();
        live::background("workbench-test", move || {
            let installed = crate::engines::engine_installed(&setup.spec, setup.install.as_deref());
            let r = setup.route().test(&*setup.machine, installed);
            let _ = tx.send(Input::Tested(r));
        });
        Ok(json!({}))
    }

    /// The `gpu.reserved` fact changed. On: idle engines close now, and with no local reply
    /// running the route unloads what it loaded. A running reply isn't cut from here.
    pub fn set_reserved(&mut self, on: bool) {
        if on == self.reserved {
            return;
        }
        let before = self.reserved || self.gaming;
        self.reserved = on;
        self.hold_changed(before);
    }

    /// The `hub.gaming` fact changed (or was read at start). On: the same as the reservation,
    /// with no new mechanics: idle engines close now, the route unloads what it loaded when no
    /// local reply runs, a running reply isn't cut, and every new load is refused until it is
    /// off. Off: the page redraws and the refusal clears; nothing is sent again by itself.
    pub fn set_gaming(&mut self, on: bool) {
        // The route's flag, read live by every load, is set even when nothing else changes.
        if let Some(setup) = &self.setup {
            setup.machine.set_gaming(on);
        }
        if on == self.gaming {
            return;
        }
        let before = self.reserved || self.gaming;
        self.gaming = on;
        if let Some(w) = self.warm() {
            w.on_gaming(on);
        }
        self.hold_changed(before);
    }

    /// Whether Gaming mode is on, as last told.
    pub fn gaming(&self) -> bool {
        self.gaming
    }

    /// Notes the request id of the app's own `facts.get hub.gaming`.
    pub fn gaming_requested(&mut self, id: i64) {
        self.gaming_get = Some(id);
        if let Some(w) = self.warm() {
            w.gaming_wait();
        }
    }

    /// The reservation or Gaming mode changed.
    fn hold_changed(&mut self, before: bool) {
        let held = self.reserved || self.gaming;
        if held {
            // (SD3) A wake is not said under Gaming mode or the reservation.
            self.clear_wake_words();
        }
        // (C5) Project search pauses with either, and says which.
        if let Some(search) = self.setup.as_ref().and_then(|s| s.search.as_ref()) {
            search.write_pause(self.gaming, self.reserved);
        }
        if self.setup.is_some() && held != before {
            let now = Instant::now();
            for id in self.lifecycle.set_gaming(held, now) {
                self.close_engine(&id);
            }
            if held {
                // A reply with the user's own key doesn't hold the model: only local ones count.
                let working = self.runners.iter().any(|(id, r)| {
                    !r.key
                        && matches!(
                            self.lifecycle.activity(id),
                            Some(Activity::Working | Activity::Waiting)
                        )
                });
                if let Some(setup) = self.setup.clone() {
                    live::background("workbench-reserved", move || {
                        setup.route().on_reserved(&*setup.machine, working);
                    });
                }
            }
        }
        self.page_changed();
    }

    /// The app quits: every engine ends (held cards answered no), then the route unloads what
    /// it loaded. Bounded by the engines' own stop and the route's unload limits.
    pub fn shutdown(&mut self) {
        // The hub is gone: its answers to a key read never come.
        self.key_waits.clear();
        let engines: Vec<_> = self
            .runners
            .drain()
            .filter_map(|(_, r)| {
                r.stop.store(true, Ordering::SeqCst);
                r.engine
            })
            .collect();
        drop(engines);
        if let Some(setup) = &self.setup {
            setup.route().release(&*setup.machine);
        }
    }

    /// How many key reads wait for the hub's answer (tests).
    pub fn key_reads_pending(&self) -> usize {
        self.key_waits.len()
    }

    /// One thing from the app's channel, waiting at most `limit` (tests: the hub's calls go
    /// through [`Handler`], everything else through here). False when nothing came.
    pub fn pump(&mut self, limit: Duration) -> bool {
        match self.rx.recv_timeout(limit) {
            Ok(i) => {
                self.on_input(i);
                true
            }
            Err(_) => false,
        }
    }

    /// Sends what waits: lists, page trees due, gone children, a new registration.
    pub fn flush<R: BufRead, W: Write>(
        &mut self,
        session: &mut Session<R, W>,
    ) -> Result<(), SessionError> {
        self.wake(Instant::now());
        self.local_flush(session)?;
        // (A3 S7) Thumbnails first, so a page that names one finds it; then the calls.
        for asset in self.earlier.take_assets() {
            match session.asset_put(&asset) {
                Err(SessionError::Protocol(e)) => {
                    log::warn!("workbench: a picture wasn't sent: {e}")
                }
                r => {
                    r?;
                }
            }
        }
        // (G5a) Pictures and videos: their thumbnails, only for pages in sight.
        for asset in self.generate.take_assets() {
            match session.asset_put(&asset) {
                Err(SessionError::Protocol(e)) => {
                    log::warn!("workbench: a picture wasn't sent: {e}")
                }
                r => {
                    r?;
                }
            }
        }
        for ask in self.earlier.take_asks() {
            let id = session.request(ask.method(), ask.params())?;
            self.earlier.sent(id, ask, Instant::now());
        }
        // (W3-4a) The key row's calls. The key is in a `Secret` until here, serialised from it
        // without another copy of ours, and dropped (zeroed) when the call has gone.
        for call in self.key.take_calls() {
            let wire = call.wire();
            let id = session.request_secret(wire.method, &wire)?;
            self.key.sent(id, call.kind());
        }
        // (W3-4b) The key starts that wait for their key: one read each, at start only.
        for wait in self.key_waits.iter_mut().filter(|w| w.req.is_none()) {
            let get = crate::key::Call::Get.wire();
            wait.req = Some(session.request(get.method, &get)?);
        }
        for o in self.take_out() {
            match o {
                Out::Register(r) => {
                    session.ui_register(&r)?;
                }
                Out::Children(c) => session.ui_children(&c)?,
                Out::Set(s) => match session.ui_child_set(&s) {
                    // A tree too big for one message is let go, never the connection.
                    Err(SessionError::Protocol(e)) => {
                        log::warn!("workbench: a page's tree wasn't sent: {e}")
                    }
                    r => r?,
                },
                Out::Gone(g) => session.ui_child_gone(&g)?,
                Out::Reply(id, outcome) => session.respond(id, outcome)?,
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
            // (G5a) The Generate page comes with G5b: until then New of the pictures group is a
            // press the app can't answer, and the hub says so in its own words.
            if open.group.as_deref() == Some(generate::GROUP) {
                return Err(RpcError::new(code::UNSUPPORTED, "no Generate page yet"));
            }
            return self.new_draft(open.group.as_deref());
        }
        // (G5a) A job's page: its state now, its picture as it is made.
        if let Some(id) = Generate::job_of(&open.panel, PANEL) {
            let opened = self.generate.open(&id);
            if opened.is_err() {
                // A job that is no more: its tabs close.
                self.out.push(Out::Gone(UiChildGone {
                    panel: open.panel.clone(),
                }));
                self.generate_effects();
                return Err(gone());
            }
            self.generate_effects();
            return opened;
        }
        // (A3 S7) An earlier conversation: its frame now, its messages as they are read.
        if let Some(id) = Self::earlier_of(&open.panel).map(str::to_string) {
            let opened = self.earlier.open(&id);
            self.earlier_effects();
            return opened;
        }
        let Some(id) = Self::child_of(&open.panel).map(str::to_string) else {
            return Err(gone());
        };
        if let Some(tree) = self.draft_page(&id) {
            self.visible.insert(id);
            return Ok(ChildOpened {
                child: None,
                title: words::NEW.into(),
                tree,
            });
        }
        let Some(entry) = self.store.get(&id).cloned() else {
            // A draft from before a restart, or a conversation that is no more.
            self.out.push(Out::Gone(UiChildGone {
                panel: open.panel.clone(),
            }));
            return Err(gone());
        };
        if !self.convs.contains_key(&id) {
            let c = self.fold(&entry).map_err(|_| refused(words::CANT_READ))?;
            self.convs.insert(id.clone(), c);
        }
        self.refresh_undo(&id);
        let tree = conversation_tree(&self.convs[&id]);
        self.visible.insert(id.clone());
        self.sent_at.insert(id.clone(), Instant::now());
        self.held.remove(&id);
        Ok(ChildOpened {
            child: None,
            title: Self::row_title(&entry),
            tree,
        })
    }

    fn ui_event(&mut self, event: UiEvent) -> Result<Value, RpcError> {
        // (A3 S2b) The local route's Retry, on the Workbench page or a new conversation's.
        if event.node == warm::RETRY
            && (event.panel == PANEL || Self::child_of(&event.panel).is_some())
        {
            let role = self.panel_role(&event.panel);
            if let Some(w) = self.warm() {
                w.begin_for(role.as_deref());
            }
            return Ok(json!({}));
        }
        // (W3-4a) The key row. The event is moved in whole: a pasted key is dropped by the row and
        // is never logged or kept here.
        if event.panel == PANEL && event.node.starts_with(crate::key::PREFIX) {
            let UiEvent {
                node, kind, value, ..
            } = event;
            let had = self.key.has_key();
            self.key.event(&node, &kind, value);
            self.key_changed(had);
            self.page_changed();
            return Ok(json!({}));
        }
        // (G5a) The pictures section of the Workbench page, and a job's page.
        if event.panel == PANEL && event.node.starts_with("wb-gen-") {
            let answered = self.generate.event(&event.node, &event.kind, &event.value);
            self.generate_effects();
            return answered;
        }
        if let Some(id) = Generate::job_of(&event.panel, PANEL) {
            let answered = self.generate.job_event(&id, &event.node, &event.kind);
            self.generate_effects();
            return answered;
        }
        if event.panel == PANEL {
            return match (event.node.as_str(), event.kind.as_str()) {
                (crate::engines::TEST, "click") => self.test(),
                // A hub of contract 1.39 or older draws the New button plainly and sends this.
                ("wb-new", "click") => {
                    self.new_pressed = true;
                    self.page_changed();
                    Ok(json!({}))
                }
                (crate::sleep::CHOICE, "change") => self.sleep_changed(&event.value),
                (n, "change") if n.starts_with(memory::CHOICE) => {
                    self.memory_default_changed(n, &event.value)
                }
                (n, "change") if n.starts_with("wb-lc-") => self.long_changed(n, &event.value),
                (n, "click") if n.starts_with("wb-kept-") => self.kept_pressed(n),
                (n, "click") if self.earlier.try_again(n, Instant::now()) => {
                    self.earlier_effects();
                    Ok(json!({}))
                }
                _ => Err(RpcError::new(code::UNSUPPORTED, "no such control")),
            };
        }
        if let Some(id) = Self::earlier_of(&event.panel).map(str::to_string) {
            let answered = self.earlier.event(&id, &event.node, &event.kind);
            self.earlier_effects();
            return answered;
        }
        let Some(id) = Self::child_of(&event.panel).map(str::to_string) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let answered = self.child_event(&id, &event);
        // What the user just did shows at once: the patch rate holds back the engine's
        // stream, never the answer to a press.
        if self.held.contains_key(&id) {
            self.send_page(&id);
        }
        answered
    }

    fn notification(&mut self, method: &str, params: Value) {
        // (A3 S2b) A Workbench page in sight warms the local route; the hub's word on the
        // server and the reservation reach the warm-up.
        let role = self.panel_role(params["panel"].as_str().unwrap_or_default());
        if let Some(w) = self.warm() {
            match method {
                "ui.visibility" => {
                    let panel = params["panel"].as_str().unwrap_or_default();
                    let state = params["state"].as_str().unwrap_or_default();
                    // (W3-4b) A page of a conversation with the user's own key coming into sight
                    // wakes nothing on this PC; one going away is let go either way.
                    let wakes = state != "visible" || self.wakes_local(panel);
                    if (panel == PANEL || Self::child_of(panel).is_some()) && wakes {
                        w.visibility_for(panel, state, role.as_deref());
                    }
                }
                // (SD4) The composer's text changed: a head start for the wake. Only the
                // composer of a Workbench page; anything else is ignored. (#1946) Taking the
                // focus is not typing: the page may focus its composer by itself when it opens,
                // and opening a page loads no model.
                "ui.activity" => {
                    let panel = params["panel"].as_str().unwrap_or_default();
                    let known = panel == PANEL
                        || Self::child_of(panel).is_some_and(|id| {
                            self.convs.contains_key(id) || self.drafts.contains_key(id)
                        });
                    let kind = params["kind"].as_str();
                    if known
                        && params["node"] == COMPOSER
                        && kind == Some("typing")
                        && self.wakes_local(panel)
                    {
                        w.activity_for(role.as_deref());
                    }
                }
                warm::STATE => {
                    if let Some((state, ours)) = Server::read(&params, w.service()) {
                        Self::say_server(w, state, &params);
                        w.on_server(state, ours);
                    }
                }
                "facts.changed" if params["key"] == warm::RESERVED_FACT => {
                    w.on_reserved(params["value"] == true);
                }
                _ => {}
            }
        }
        // (G5a) What is in sight is sent thumbnails; a page closed lets go of its own.
        if method == "ui.visibility" {
            let panel = params["panel"].as_str().unwrap_or_default();
            let state = params["state"].as_str().unwrap_or_default();
            if panel == PANEL {
                self.generate.set_in_sight(state);
                self.generate_effects();
            } else if let Some(id) = Generate::job_of(panel, PANEL) {
                self.generate.job_visibility(&id, state);
                self.generate_effects();
            }
        }
        // (A3 S7) The Workbench page in sight: the earlier Workbench is asked for its list
        // (at most once per earlier::ASK_EVERY). An earlier conversation's page closed: what it
        // held goes.
        if method == "ui.visibility" {
            let panel = params["panel"].as_str().unwrap_or_default();
            if panel == PANEL && params["state"] == "visible" {
                self.earlier.ask_list(Instant::now(), false);
                self.earlier_effects();
            } else if params["state"] == "closed" {
                if let Some(id) = Self::earlier_of(panel) {
                    self.earlier.close(id);
                }
            }
        }
        // (W3-4a) Whether a key is saved: asked again when the Workbench page comes into sight and
        // when an Allow reached the running app. Events, no timer.
        if (method == "ui.visibility" && params["panel"] == PANEL && params["state"] == "visible")
            || method == foxglove_plugin::hideout::MODULE_GRANTS
        {
            self.key.want_read();
        }
        // A closed page: a draft goes (it was never sent), a conversation's fold is let go
        // unless its engine runs.
        if method == "ui.visibility" && params["state"] == "closed" {
            if let Some(id) = params["panel"].as_str().and_then(Self::child_of) {
                let id = id.to_string();
                self.visible.remove(&id);
                self.held.remove(&id);
                if !self.runners.contains_key(&id) && !self.room.contains(&id) {
                    self.convs.remove(&id);
                }
                if self.drafts.remove(&id).is_some() {
                    self.list();
                }
            }
        }
        if method == "facts.changed" && params["key"] == RESERVED_FACT {
            self.set_reserved(params["value"] == true);
        }
        if method == "facts.changed" && params["key"] == GAMING_FACT {
            self.set_gaming(params["value"] == true);
        }
    }

    fn exit(&mut self) {
        self.exit = true;
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            // (A3 S5, contract 1.38) The user confirmed a row's Delete.
            "ui.child.action" => {
                let a: UiChildAction = serde_json::from_value(params)
                    .map_err(|e| RpcError::new(code::INVALID_PARAMS, e.to_string()))?;
                // (A3 S7) An earlier conversation's is answered once the earlier Workbench has
                // answered (`hub_line`); one reaching here can't wait for that.
                if Self::earlier_of(&a.panel).is_some() {
                    return Err(refused(earlier::words::DELETE_BROKEN));
                }
                // (G5a) A picture's or video's row.
                if let Some(id) = Generate::job_of(&a.panel, PANEL) {
                    let answered = self.generate.delete_row(&id);
                    self.generate_effects();
                    return answered;
                }
                self.delete(&a.panel)
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("no method {method}"),
            )),
        }
    }
}

impl Service {
    /// (A3 S5) Delete forever, confirmed in the hub (plan A3 §2.4). In one index write the
    /// entry goes and its cleanup is recorded; then the engine ends and, off this thread, the
    /// engine's copy, the transcript and Undo's copies go ([`delete::cleanup`]). The answer
    /// `{}` and `ui.child.gone` close its tabs; a fresh list follows. What can't go yet stays
    /// recorded and is tried again at the next start and on Try again.
    fn delete(&mut self, panel: &str) -> Result<Value, RpcError> {
        let Some(id) = Self::child_of(panel).map(str::to_string) else {
            // Nothing of ours: nothing to delete.
            return Ok(json!({}));
        };
        if self.drafts.remove(&id).is_some() {
            self.forget_page(&id);
            self.gone(&id);
            return Ok(json!({}));
        }
        let Some(entry) = self.store.get(&id).cloned() else {
            // Already gone (a second press, another way): its tabs close all the same.
            self.forget_page(&id);
            self.gone(&id);
            return Ok(json!({}));
        };
        if !self.store.writable() {
            return Err(refused(words::DELETE_FAILED));
        }
        let pending = Pending {
            id: id.clone(),
            title: Self::row_title(&entry),
            folder: entry.folder.clone(),
            session: entry.session.clone(),
            since: store::now_ms(),
        };
        // The entry and its cleanup in one write: nothing is removed until this holds.
        if let Err(e) = self.store.remove(&id, pending.clone()) {
            log::warn!("workbench: couldn't delete {id} from the index: {e}");
            return Err(refused(words::DELETE_FAILED));
        }
        // Its engine ends first: a message waiting for room is let go, a start is stopped,
        // and an engine still closing or starting is waited for (review 1767 S1).
        self.room.retain(|r| r != &id);
        let key = Route::of(&entry.route) == Route::Key;
        let runner = self.runners.remove(&id);
        self.lifecycle.closed(&id);
        self.warm_turn_ended(&id);
        let live_session = self
            .convs
            .get(&id)
            .and_then(|c| c.session.clone())
            .or_else(|| entry.session.clone());
        self.forget_page(&id);
        self.leftovers.retain(|(p, _)| p.id != id);
        // (A3 S4) Its refused Undo presses go; its journal is let go when its cleanup runs.
        self.undo_refused.remove(&id);
        if let Some(r) = runner {
            r.stop.store(true, Ordering::SeqCst);
            match r.engine {
                Some(engine) => {
                    self.after_close_with(Some(&id), Some(engine), live_session, true, !key)
                }
                None => self.stale_start(&id, r.gen),
            }
        }
        self.cleanup_when_ended(pending);
        self.delete_status = Some((words::deleted(&Self::row_title(&entry)), "neutral"));
        self.gone(&id);
        self.page_changed();
        self.next_in_room();
        Ok(json!({}))
    }

    /// (A3 S7) Asks the earlier Workbench for its list now (the app's start).
    pub fn ask_earlier(&mut self) {
        self.earlier.ask_list(Instant::now(), true);
        self.earlier_effects();
    }

    /// (A3 S7) The earlier conversations as the list and the Workbench page show them.
    pub fn earlier(&self) -> &Earlier {
        &self.earlier
    }

    /// (G5a) Sends what pictures and videos changed: the Workbench page, the list, a job's page,
    /// a job gone; and starts the next thumbnails.
    fn generate_effects(&mut self) {
        self.generate.pump();
        for fx in self.generate.take_fx() {
            match fx {
                Fx::Page => self.page_changed(),
                Fx::List => self.list(),
                Fx::Set(id) => {
                    if let Some((title, tree)) = self.generate.job_tree(&id) {
                        let panel = format!("{PANEL}.{id}");
                        self.out
                            .retain(|o| !matches!(o, Out::Set(s) if s.panel == panel));
                        self.out.push(Out::Set(UiChildSet {
                            panel,
                            title: Some(title),
                            tree,
                        }));
                    }
                }
                Fx::Gone(id) => self.gone(&id),
            }
        }
    }

    /// (A3 S7) Does what the earlier conversations asked for: lists, pages, gone tabs,
    /// answers to the hub, the Workbench page's lines; and starts the next thumbnails.
    fn earlier_effects(&mut self) {
        // An effect may make more (a Show file that couldn't start): until there are none.
        loop {
            let effects = self.earlier.take_effects();
            if effects.is_empty() {
                break;
            }
            for e in effects {
                match e {
                    Effect::List => self.list(),
                    Effect::Set { id, title, tree } => {
                        let panel = format!("{PANEL}.{}", earlier::child_id(&id));
                        self.out
                            .retain(|o| !matches!(o, Out::Set(s) if s.panel == panel));
                        self.out.push(Out::Set(UiChildSet {
                            panel,
                            title: Some(title),
                            tree,
                        }));
                    }
                    Effect::Gone(id) => self.gone(&earlier::child_id(&id)),
                    Effect::Reply(call, outcome) => self.out.push(Out::Reply(call, outcome)),
                    Effect::Status(text, tone) => {
                        self.delete_status = Some((text, tone));
                        self.page_changed();
                    }
                    Effect::Workbench => self.page_changed(),
                    Effect::Show {
                        page,
                        gen,
                        index,
                        k,
                        path,
                    } => {
                        let (reveal, tx) = (self.reveal.clone(), self.tx.clone());
                        let (p, at) = (page.clone(), path.clone());
                        let started = live::background("workbench-show", move || {
                            let outcome = crate::pictures::check(&at, &p).map(|()| {
                                reveal(&at)
                                    .inspect_err(|e| log::warn!("workbench: Show file: {e}"))
                                    .is_ok()
                            });
                            let _ = tx.send(Input::Earlier(earlier::Made::Shown {
                                page: p,
                                gen,
                                index,
                                k,
                                outcome,
                            }));
                        });
                        if !started {
                            self.earlier.made(earlier::Made::Shown {
                                page,
                                gen,
                                index,
                                k,
                                outcome: Ok(false),
                            });
                        }
                    }
                }
            }
        }
        self.earlier.pump(earlier::to_loop(self.tx.clone()));
    }

    /// One line from the hub. An earlier conversation's Delete (`ui.child.action`) is answered
    /// later, once the earlier Workbench has answered; everything else goes through
    /// [`Handler`] at once, and answers to the app's own calls to [`Service::answered`].
    pub fn hub_line<R: BufRead, W: Write>(
        &mut self,
        session: &mut Session<R, W>,
        line: &str,
    ) -> Result<(), SessionError> {
        if line.trim().is_empty() {
            return Ok(());
        }
        // Only a line that may be a Delete is read twice (Thicket's answers run to 256 KiB).
        let maybe = line.contains("\"ui.child.action\"");
        if let Some(msg) = maybe
            .then(|| serde_json::from_str::<Value>(line).ok())
            .flatten()
        {
            if msg["method"] == "ui.child.action" && msg.get("id").is_some_and(|i| !i.is_null()) {
                let panel = msg["params"]["panel"].as_str().unwrap_or_default();
                if let Some(id) = Self::earlier_of(panel).map(str::to_string) {
                    // The hub waits 30 s; the hub's own deadline, when it says one, less room.
                    let budget = msg["params"]["_deadline_ms"]
                        .as_u64()
                        .map(|ms| Duration::from_millis(ms.saturating_sub(3_000)))
                        .unwrap_or(earlier::DELETE_WITHIN)
                        .min(earlier::DELETE_WITHIN);
                    self.earlier
                        .delete(&id, Some(msg["id"].clone()), budget, Instant::now());
                    self.earlier_effects();
                    return Ok(());
                }
            }
        }
        if let Incoming::Response {
            id,
            method,
            outcome,
            ..
        } = session.handle_line(line, self)?
        {
            self.answered(id, &method, outcome);
        }
        Ok(())
    }

    /// An answer to one of the app's own calls (request `id`).
    pub fn answered(&mut self, id: i64, method: &str, outcome: Result<Value, RpcError>) {
        // (wake diagnosis) Any call the hub refused or failed: one bounded line, no content.
        if let Err(e) = &outcome {
            (self.diag)(&crate::diag::call_failed(method, e));
        }
        if method == "ui.asset.put" {
            if let Err(e) = outcome {
                log::warn!("workbench: a picture was refused: {} {}", e.code, e.message);
            }
            return;
        }
        if self.earlier.owns(id) {
            self.earlier.answered(id, outcome, Instant::now());
            self.earlier_effects();
            return;
        }
        if method == "facts.get" && self.gaming_get == Some(id) {
            self.gaming_get = None;
            // No value, or a hub that refuses it, is not gaming (an older hub, or a permission
            // not granted yet): the app fails open, and says so once in its log.
            let on = match &outcome {
                Ok(v) if !v["value"].is_null() => v["value"] == true,
                _ => {
                    log::info!(
                        "workbench: no hub.gaming fact to read ({}): treated as not gaming",
                        outcome
                            .as_ref()
                            .err()
                            .map_or("no value", |e| e.message.as_str())
                    );
                    false
                }
            };
            self.set_gaming(on);
            if let Some(w) = self.warm() {
                w.gaming_answered(on);
            }
            for (setup, job) in std::mem::take(&mut self.deferred_starts) {
                self.begin_start(setup, job, None);
            }
            return;
        }
        // (W3-4b) A key start's read: the key goes to that start and nowhere else.
        if method == "secrets.get" {
            if let Some(at) = self.key_waits.iter().position(|w| w.req == Some(id)) {
                let wait = self.key_waits.remove(at);
                self.key_read_answered(wait, outcome);
                return;
            }
        }
        // (W3-4a) The API key row's own calls. The outcome is the row's to read and drop.
        if (method == "secrets.get" || method == "secrets.set") && self.key.owns(id) {
            let had = self.key.has_key();
            let changed = if method == "secrets.get" {
                self.key.got(id, outcome)
            } else {
                self.key.set_answered(id, outcome)
            };
            self.key_changed(had);
            if changed {
                self.page_changed();
            }
            return;
        }
        self.response(method, outcome);
    }

    /// (W3-4b) The key row changed (`had`: whether a usable key was saved before): the new
    /// conversation pages follow, and engines that hold a key the user just replaced or removed
    /// are let go: an idle one at once, a running one when its reply ends.
    fn key_changed(&mut self, had: bool) {
        if self.key.has_key() != had {
            self.redraw_drafts();
        }
        if !self.key.take_retired() {
            return;
        }
        self.key_gen += 1;
        // A start still waiting for its key reads the new one.
        let gen = self.key_gen;
        for w in &self.key_waits {
            if let Some(r) = self.runners.get_mut(&w.id) {
                r.key_gen = gen;
            }
        }
        let ids: Vec<String> = self
            .runners
            .iter()
            // A start still waiting for its key reads the new one: nothing to let go.
            .filter(|(id, r)| r.key && !self.key_waits.iter().any(|w| &w.id == *id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let idle = self.runners.get(&id).is_some_and(|r| r.engine.is_some())
                && self.lifecycle.activity(&id) == Some(Activity::Idle)
                && self
                    .convs
                    .get(&id)
                    .is_none_or(|c| c.phase != Phase::Working);
            if idle {
                self.close_engine_with(&id, false);
            } else if let Some(r) = self.runners.get_mut(&id) {
                r.retire = true;
            }
        }
    }

    /// (W3-4a) Asks the hub whether a key is saved: at start, after the user's Allow, after a
    /// Save or Remove, and when the Workbench page comes into sight.
    pub fn key_start(&mut self) {
        self.key.want_read();
    }

    /// (W3-4a) A conversation with the key ended with Anthropic not accepting it (W3-4c).
    pub fn key_refused(&mut self) {
        self.key.key_refused();
        self.page_changed();
    }

    /// (W3-4a) What the key row knows (never the key).
    pub fn key_row(&self) -> &crate::key::Row {
        &self.key
    }

    /// Child `id` is gone for good: `ui.child.gone`, then a list without it.
    fn gone(&mut self, id: &str) {
        let panel = format!("{PANEL}.{id}");
        self.out
            .retain(|o| !matches!(o, Out::Set(s) if s.panel == panel));
        self.out.push(Out::Gone(UiChildGone { panel }));
        self.list();
    }

    /// Everything held for child `id`'s page goes.
    fn forget_page(&mut self, id: &str) {
        self.quiet.clear(id);
        self.convs.remove(id);
        self.visible.remove(id);
        self.held.remove(id);
        self.sent_at.remove(id);
        self.marks.remove(id);
    }

    /// Deleted conversation `p`'s cleanup runs once none of its engines is still ending.
    fn cleanup_when_ended(&mut self, p: Pending) {
        if self.closing.contains_key(&p.id) {
            self.parked.entry(p.id.clone()).or_insert((p, true));
        } else {
            self.launch_cleanup(p);
        }
    }

    /// The folders of the conversations still using an engine's copy, for a cleanup that runs
    /// now (nothing is kept up while none runs).
    fn share_in_use(&self) {
        if self.forgetting.is_empty() && self.parked.is_empty() {
            return;
        }
        let list: Vec<(String, PathBuf)> = self
            .store
            .entries()
            .iter()
            .filter(|o| {
                o.session.is_some()
                    || self.runners.contains_key(&o.id)
                    || self.closing.contains_key(&o.id)
            })
            .map(|o| (o.id.clone(), PathBuf::from(&o.folder)))
            .collect();
        match self.in_use.lock() {
            Ok(mut l) => *l = list,
            Err(p) => *p.into_inner() = list,
        }
    }

    /// Runs deleted conversation `p`'s cleanup off this thread ([`delete::cleanup`]), its
    /// engines ended already. One at a time per conversation; the answer comes back as
    /// [`Input::Forgot`], also when the cleanup can't start or fails on its own.
    fn launch_cleanup(&mut self, p: Pending) {
        if !self.forgetting.insert(p.id.clone()) {
            return;
        }
        // (A3 S4) The loaded journal goes now; its copies go with the cleanup, off this thread.
        self.undo.close(&p.id);
        self.share_in_use();
        let engine_copy = match (&self.setup, &p.session) {
            (Some(setup), Some(session)) => Some(EngineCopy {
                config_dir: setup.config_dir.clone(),
                folder: PathBuf::from(&p.folder),
                session: session.clone(),
                in_use: self.in_use.clone(),
                parent: setup.parent.clone(),
            }),
            _ => None,
        };
        let job = Cleanup {
            id: p.id.clone(),
            transcript: self.store.transcript(&p.id),
            undo_dir: self.undo.dir(&p.id),
            engine: engine_copy,
        };
        let tx = self.tx.clone();
        let started = live::background("workbench-delete", move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| delete::cleanup(&job)))
                    .unwrap_or_else(|_| {
                        log::warn!("workbench: {}'s cleanup failed", job.id);
                        Err(couldnt_run(&job.transcript))
                    });
            let _ = tx.send(Input::Forgot {
                id: job.id.clone(),
                result,
            });
        });
        if !started {
            let path = self.store.transcript(&p.id);
            self.forgot(&p.id, Err(couldnt_run(&path)));
        }
    }

    /// A deleted conversation's cleanup ended.
    fn forgot(&mut self, id: &str, result: Result<(), Kept>) {
        self.forgetting.remove(id);
        let retried = self.retrying.remove(id);
        let shown = self.leftovers.iter().position(|(p, _)| p.id == id);
        match result {
            Ok(()) => {
                if let Err(e) = self.store.settle(id) {
                    log::warn!("workbench: couldn't record {id}'s cleanup as done: {e}");
                }
                if let Some(i) = shown {
                    let (p, _) = self.leftovers.remove(i);
                    let line = words::copy_removed(&self.engine.short, &pending_title(&p));
                    self.delete_status = Some((line, "ok"));
                    self.page_changed();
                }
            }
            Err(kept) => {
                let p = self
                    .store
                    .pending()
                    .into_iter()
                    .find(|p| p.id == id)
                    .or_else(|| shown.map(|i| self.leftovers[i].0.clone()));
                // A folder Hideout doesn't manage: trying again can't help, the user checks
                // it (Show folder). A busy one stays recorded for the next start.
                if kept.action() == KeptAction::ShowFolder {
                    if let Err(e) = self.store.settle(id) {
                        log::warn!("workbench: couldn't record {id}'s cleanup as done: {e}");
                    }
                }
                if let Some(p) = p {
                    if retried {
                        let line = words::still_kept(&self.engine.short, &pending_title(&p));
                        self.delete_status = Some((line, "attention"));
                    }
                    match shown {
                        Some(i) => self.leftovers[i] = (p, kept),
                        None => self.leftovers.push((p, kept)),
                    }
                }
                self.page_changed();
            }
        }
    }

    /// (A3 S5) Cleanups a delete couldn't finish are tried again, once, at the app's start
    /// (the next try is the user's Try again, or the next start). Never on a store another
    /// Workbench writes.
    pub fn retry_pending(&mut self) {
        if !self.store.writable() {
            return;
        }
        for p in self.store.pending() {
            if self.store.get(&p.id).is_none() {
                self.cleanup_when_ended(p);
            }
        }
    }

    /// Try again or Show folder on a kept copy's line.
    fn kept_pressed(&mut self, node: &str) -> Result<Value, RpcError> {
        let Some((i, what)) = self.leftovers.iter().enumerate().find_map(|(i, (p, _))| {
            if node == kept_node(&p.id, "again") {
                Some((i, KeptAction::TryAgain))
            } else if node == kept_node(&p.id, "show") {
                Some((i, KeptAction::ShowFolder))
            } else {
                None
            }
        }) else {
            return Err(RpcError::new(code::UNSUPPORTED, "no such control"));
        };
        let (p, kept) = self.leftovers[i].clone();
        let title = pending_title(&p);
        match what {
            KeptAction::TryAgain => {
                // Said at once, and again when it ends (UX review 1767 must-fix 4).
                self.retrying.insert(p.id.clone());
                let line = words::removing(&self.engine.short, &title);
                self.delete_status = Some((line, "neutral"));
                self.cleanup_when_ended(p);
            }
            KeptAction::ShowFolder => {
                let (reveal, tx, id) = (self.show_folder.clone(), self.tx.clone(), p.id.clone());
                let path = kept.path().to_path_buf();
                let at = path.clone();
                let started = live::background("workbench-show", move || {
                    let shown = reveal(&at);
                    let _ = tx.send(Input::Shown {
                        id,
                        path: at,
                        shown,
                    });
                });
                if !started {
                    self.shown_folder(&p.id, &path, Shown::Failed);
                }
            }
        }
        self.page_changed();
        Ok(json!({}))
    }

    /// Show folder ended: nothing more to say when Explorer opened.
    fn shown_folder(&mut self, id: &str, path: &Path, shown: Shown) {
        let Some(i) = self.leftovers.iter().position(|(p, _)| p.id == id) else {
            return;
        };
        let title = pending_title(&self.leftovers[i].0);
        match shown {
            Shown::Opened => return,
            Shown::Gone => {
                self.leftovers.remove(i);
                let line = words::already_gone(&self.engine.short, &title);
                self.delete_status = Some((line, "ok"));
            }
            Shown::Failed => {
                let at = shown_path(path);
                self.delete_status = Some((words::no_explorer(&at), "attention"));
            }
        }
        self.page_changed();
    }
}

/// A kept copy's conversation, as its line names it: the title the row had, read again (the
/// index is untrusted after a restart).
fn pending_title(p: &Pending) -> String {
    let t = shown(&p.title, TITLE_CHARS);
    if t.is_empty() {
        words::NEW.into()
    } else {
        t
    }
}

/// A path as a line shows it: one line, cut.
fn shown_path(path: &Path) -> String {
    shown(&path.display().to_string(), 200)
}

/// A cleanup that couldn't run: kept, Try again.
fn couldnt_run(path: &Path) -> Kept {
    Kept::Busy {
        path: path.to_path_buf(),
        why: delete::Why::Other,
        removed: Vec::new(),
        ours: true,
    }
}

/// An engine ends: its reply cancelled (`cancel`), its session closed, then the process and
/// every process of its job ended and waited for. True when all of them ended, so nothing of
/// it still holds or writes files (review 1767 S4).
fn end_engine(engine: Arc<hideout_acp::Engine>, session: Option<&str>, cancel: bool) -> bool {
    if let Some(s) = session {
        if cancel {
            let _ = engine.cancel(s);
        }
        if let Err(e) = engine.close_session(s) {
            log::info!("workbench: closing a session: {e}");
        }
    }
    match Arc::try_unwrap(engine) {
        Ok(e) => e.shutdown(),
        // Held elsewhere a moment longer: it ends when that lets go, and until then it
        // counts as not ended.
        Err(e) => {
            log::warn!("workbench: an engine that should end is still held");
            drop(e);
            false
        }
    }
}

impl Service {
    /// A control of child page `id` was used.
    fn child_event(&mut self, id: &str, event: &UiEvent) -> Result<Value, RpcError> {
        let id = id.to_string();
        match (event.node.as_str(), event.kind.as_str()) {
            ("wb-pick", "picked") => self.picked(&id, &event.value),
            (keyroute::CHOICE, "change") => self.route_picked(&id, &event.value),
            (COMPOSER, "submit") => {
                let text = event.value.as_str().unwrap_or_default().to_string();
                self.submit(&id, &text)
            }
            ("wb-stop", "click") => self.stop(&id),
            ("wb-retry", "click") => self.retry_notice(&id),
            ("wb-mode", "change") => self.pick_mode(&id, &event.value),
            (memory::HEADER, "change") => self.memory_picked(&id, &event.value),
            (n, "click") => {
                if let Some((turn, item, what)) = undo_button(n) {
                    return self.undo_press(&id, turn, item, what);
                }
                if let Some((turn, item, option)) = card_button(n) {
                    return self.answer(&id, turn, item, option);
                }
                if let Some(turn) = n
                    .strip_prefix('t')
                    .and_then(|r| r.strip_suffix("-retry"))
                    .and_then(|t| t.parse::<usize>().ok())
                {
                    return self.retry_turn(&id, turn);
                }
                Err(RpcError::new(code::UNSUPPORTED, "no such control"))
            }
            _ => Err(RpcError::new(code::UNSUPPORTED, "no such control")),
        }
    }
}

fn handshake_init(service: &Service, token: &str) -> InitializeModule {
    InitializeModule {
        id: ID.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        instance: service.instance.clone(),
        token: token.into(),
        hub: HUB.into(),
        api: Default::default(),
    }
}

/// The app's whole life on one connection, reading in this thread (tests): `initialize`,
/// `module.register`, the Workbench page, `module.ready`, the list, the reservation fact, then
/// the hub's calls until the pipe closes or `module.exit`.
pub fn serve<R: BufRead, W: Write>(
    session: &mut Session<R, W>,
    service: &mut Service,
    token: &str,
) -> Result<(), SessionError> {
    let init = handshake_init(service, token);
    session.call_initialize(&init, service)?;
    session.call_register(&ModuleRegister::default(), service)?;
    let reg = service.registration();
    session.call("ui.register", &reg, service)?;
    session.ready(&service.instance.clone())?;
    // Subscribed first, as `run` does, so no change falls between the read and the subscription.
    session.subscribe(RESERVED_FACT)?;
    session.subscribe(GAMING_FACT)?;
    // (A3 S2b) The reservation as it is now, for the warm-up (each change comes as a fact).
    if service.warm().is_some() {
        session.request("facts.get", json!({"key": RESERVED_FACT}))?;
    }
    // The Gaming mode fact as it is now (each change comes as a fact; no value is off).
    let id = session.request("facts.get", json!({"key": GAMING_FACT}))?;
    service.gaming_requested(id);
    // (W3-4a) Whether an API key is saved, for the Engines section.
    service.key_start();
    service.list();
    // (A3 S5) A delete's cleanup that didn't finish is tried again now.
    service.retry_pending();
    service.flush(session)?;
    // (A3 S7) Thicket's conversations, for the list.
    service.ask_earlier();
    service.flush(session)?;
    while let Some(mut line) = session.read_line()? {
        // An empty line is a wake from the warm-up or its deadline (route_local::warm::Feed).
        let handled = service.hub_line(session, &line);
        zero_line(&mut line);
        handled?;
        service.flush(session)?;
        if service.exit {
            break;
        }
    }
    Ok(())
}

/// A call of the app's during the handshake, its answer read from the app's channel.
fn call_via<W: Write>(
    session: &mut Session<std::io::Empty, W>,
    service: &mut Service,
    method: &str,
    params: impl serde::Serialize,
) -> Result<Value, SessionError> {
    let id = session.request(method, params)?;
    loop {
        let input = service.rx.recv().map_err(|_| SessionError::Closed)?;
        match input {
            Input::Hub(Some(mut line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                let handled = session.handle_line(&line, service);
                zero_line(&mut line);
                if let Incoming::Response {
                    id: got, outcome, ..
                } = handled?
                {
                    if got == id {
                        return outcome.map_err(SessionError::Rpc);
                    }
                }
            }
            Input::Hub(None) => return Err(SessionError::Closed),
            other => service.on_input(other),
        }
    }
}

/// Overwrites a line the hub sent once the app has handled it: an answer to `secrets.get` holds
/// the saved key in it. (The SDK's own copies are wiped by the SDK, #1806.)
fn zero_line(line: &mut String) {
    foxglove_plugin::wipe::wipe_string(line);
}

/// The hub's lines, read on a thread of their own into the app's channel (one blocking read
/// each); None when the pipe closes.
fn read_hub<R: BufRead + Send + 'static>(mut reader: R, tx: Sender<Input>) {
    live::background("workbench-hub", move || loop {
        // The line grows in a buffer that wipes the smaller ones (#1806); the loop wipes the line.
        match foxglove_plugin::wipe::read_line_wiped(&mut reader, MAX_MESSAGE + 2) {
            Ok(None) | Err(_) => {
                let _ = tx.send(Input::Hub(None));
                return;
            }
            Ok(Some(line)) => {
                if tx.send(Input::Hub(Some(line))).is_err() {
                    return;
                }
            }
        }
    });
}

/// The app's whole life on the hub's pipe, with its engines: the hub's lines and everything the
/// engines and starts send come through one channel, and the loop waits on it, until a held
/// page tree or an idle engine's close is due. No timer when nothing is pending, no poll.
pub fn run<R: BufRead + Send + 'static, W: Write>(
    reader: R,
    writer: W,
    service: &mut Service,
    token: &str,
) -> Result<(), SessionError> {
    read_hub(reader, service.tx.clone());
    let mut session = Session::new(std::io::empty(), writer);
    let init = handshake_init(service, token);
    call_via(&mut session, service, "initialize", &init)?;
    call_via(
        &mut session,
        service,
        "module.register",
        ModuleRegister::default(),
    )?;
    let reg = service.registration();
    call_via(&mut session, service, "ui.register", &reg)?;
    session.ready(&service.instance.clone())?;
    service.list();
    // (A3 S5) A delete's cleanup that didn't finish is tried again now.
    service.retry_pending();
    session.subscribe(RESERVED_FACT)?;
    session.subscribe(GAMING_FACT)?;
    // (A3 S2b) The reservation as it is now, for the warm-up (each change comes as a fact).
    if service.warm().is_some() {
        session.request("facts.get", json!({"key": RESERVED_FACT}))?;
    }
    // The Gaming mode fact as it is now (each change comes as a fact; no value is off).
    let id = session.request("facts.get", json!({"key": GAMING_FACT}))?;
    service.gaming_requested(id);
    // (W3-4a) Whether an API key is saved, for the Engines section.
    service.key_start();
    // (A3 S7) Thicket's conversations, for the list: after the app's own list, as in `serve`.
    service.flush(&mut session)?;
    service.ask_earlier();
    let ended = loop {
        if let Err(e) = service.flush(&mut session) {
            break Err(e);
        }
        if service.exit {
            break Ok(());
        }
        let input = match service.next_wake() {
            Some(at) => {
                let wait = at.saturating_duration_since(Instant::now());
                match service.rx.recv_timeout(wait) {
                    Ok(i) => Some(i),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break Ok(()),
                }
            }
            None => match service.rx.recv() {
                Ok(i) => Some(i),
                Err(_) => break Ok(()),
            },
        };
        match input {
            None => service.wake(Instant::now()),
            Some(Input::Hub(None)) => break Ok(()),
            // (A3 S2b) The hub's word on the server, or the reservation; (A3 S7) the earlier
            // Workbench's answers, and its conversations' Delete.
            Some(Input::Hub(Some(mut line))) => {
                let handled = service.hub_line(&mut session, &line);
                zero_line(&mut line);
                if let Err(e) = handled {
                    break Err(e);
                }
            }
            Some(other) => service.on_input(other),
        }
    };
    service.shutdown();
    ended
}
