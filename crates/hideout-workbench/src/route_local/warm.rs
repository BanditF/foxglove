//! The local route's warm-up, its server start through the hub, and its idle end (plan A3,
//! slice S2b, #1762).
//!
//! What must hold:
//! - **No prewarm on page open (#1946).** A Workbench page coming into sight
//!   (`ui.visibility visible`) starts no warm-up: no hub start, no model load; it only counts as
//!   input for the idle timer. A wake begins from the user's own Send ([`Warm::for_turn`]), a
//!   Retry, or typing in the composer ([`Warm::activity`]): when the server doesn't answer, the
//!   hub is asked to start it (`local.service.start`), then S2's [`LocalRoute::prepare`] loads
//!   the model under Thicket's GPU lock. An API-key route never warms ([`prewarms`]).
//! - **Games.** Nothing warms while the GPU is set aside for a game: the hub's `gpu.reserved`
//!   fact or Thicket's reservation file, the same two S2 and Thicket read. The hub has no fact
//!   for "a game is running" (`keyboard.game_mode` is a keyboard layer, and the contract says
//!   nothing acts on it alone), so the reservation is the only signal.
//! - **Gaming mode.** The hub's `hub.gaming` fact ([`GAMING_FACT`]) holds the warm-up the same
//!   way, in its own words ([`words::GAMING`]); no fact (an older hub) is not gaming. The
//!   flag is read live through [`Machine::gaming`], so it holds up to just before the load.
//! - **Send waits.** [`Warm::for_turn`] waits for a warm-up that runs (or starts one), and gets
//!   what it got ready, or S2's refusal (with its Retry) when the hub couldn't start the server.
//! - **Idle.** [`Warm::deadline`] is the one timer: the route's `idle_s` (data, default 2
//!   minutes) after the last input, while nothing holds it: no turn (a reply, a tool, an open
//!   permission card), no start or Retry in progress, no conversation waiting for room, no
//!   reload ([`Warm::set_holds`]). When it passes, the spindown begins, in two phases. Phase 1
//!   unloads the model loaded here, and decides to do so under the route's lock, the instant
//!   before it runs: a Send, a Retry, a page coming into sight or a hold that began before
//!   then cancels it ([`Warm::begin`], [`Warm::for_turn`], [`Warm::turn_began`]) and the model
//!   stays, the timer counting again from then. Once the unload runs it is finished, never left
//!   half done, and the next Send loads again straight after (its warm-up waits for the route's
//!   lock). Phase 2 stops the server through the hub (`local.service.stop`) only when the hub
//!   said it started it and no model is loaded at all, under the GPU lock, and a Send before
//!   the ask goes out cancels it. The hub refuses to stop what it didn't start, as a second guard.
//!   Only the loads of this app (`hideout-workbench-{pid}-{n}`) are ever unloaded.
//! - **Typing wakes (SD4).** `ui.activity` `typing` for the composer (the hub's report that its
//!   text changed, never any text; taking the focus wakes nothing, #1946) is input: [`Warm::activity`] counts the timer
//!   again and starts the warm-up when nothing is loaded, gated by Gaming mode and
//!   the reservation like every wake. A hub that doesn't send it changes nothing: the page's
//!   visibility and the Send wake as before.
//! - **Sleep setting and wake words (SD3).** The idle time in effect is the user's sleep setting
//!   ([`crate::sleep`], `local_sleep_after_s`), else the data's `idle_s`; a pick or a hand edit
//!   ([`Warm::set_idle_s`]) counts again from then, with no restart. A wake (a warm-up, or a
//!   Send's reload of a model that is gone) is said as "Waking Claude on this PC…"; past
//!   [`LONG_WAKE`] its words change once, by one one-shot deadline folded into [`Warm::deadline`]
//!   (no ticking). Ready, a failure, Gaming mode or the reservation end the wake and its deadline.
//! - **Reload.** [`Warm::reload`]: a Send on an engine that is still running checks its model is
//!   still loaded, and loads it again under the same name and context when it isn't, with the
//!   same gaming and reservation reads as any load, and a load that ends after gaming began is
//!   unloaded and refused.
//! - **Take-over.** [`Warm::adopt`] (SD2, once at start): a leftover load of a Workbench that is
//!   gone, found through the ownership record and still listed under its exact identifier, joins
//!   `ours` and spins down on the same timer. It never loads; while gaming or the reservation is
//!   on and no turn runs, it is unloaded at once by the reservation's own path.
//! - **Roles (G2a).** The warm-up is for a role: a conversation page wakes its own, a new
//!   conversation's page the picked one, the Workbench page with no conversation the role the
//!   data says ([`Warm::begin_for`]). What it got ready is handed only to a turn of a role it
//!   serves; for another role a fresh start runs, which swaps one model of ours for the other
//!   ([`LocalRoute::prepare_role`]). When a conversation of the other role is working, nothing is
//!   unloaded: the start fails with [`Failure::OtherModelBusy`] and a page says so
//!   ([`words::busy`]) until that reply is done.
//! - **No polling.** Each wait is one event or one deadline: the hub's answer and its
//!   `local.service.state` event wake the waiting thread through a condition variable; the
//!   app's loop sleeps on its [`Feed`] until a line from the hub, a [`Wake`], or the deadline.
//!
//! Hub calls go out on the app's loop thread (it owns the connection): a worker queues an
//! [`Ask`], wakes the loop, and the loop sends it ([`Warm::take_asks`]).

use std::io::{self, BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hideout_acp::model::Failure;
use serde_json::Value;

use super::{
    listed, LocalRoute, LocalSpec, Machine, Memory, NotPrepared, Prepared, Reload, Step, Swap,
    Upgrade,
};
use crate::diag::{Decisions, NoStart, Sink};
use crate::page::shown_name;
use std::collections::{BTreeMap, BTreeSet};

/// The hub's calls and event (contract §8.13, v1.39).
pub const START: &str = "local.service.start";
pub const STOP: &str = "local.service.stop";
pub const STATE: &str = "local.service.state";
/// The fact the reservation is told by.
pub const RESERVED_FACT: &str = "gpu.reserved";
/// The hub's Gaming mode fact (contract §8.8, 1.41): while it is on, no model is loaded.
pub const GAMING_FACT: &str = "hub.gaming";
/// The status line's node and its Retry button.
pub const LINE: &str = "wb-local";
pub const RETRY: &str = "wb-local-retry";

/// Slack on top of the hub's own limit for its answer and event to arrive.
const HUB_SLACK: Duration = Duration::from_secs(10);

/// A wake that takes longer than this says so, once (SD3): one one-shot deadline, no ticking.
pub const LONG_WAKE: Duration = Duration::from_secs(30);

/// Whether Claude's model is unloaded, loading or loaded, for the Engines value (SD3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sleep {
    Asleep,
    Waking,
    Awake,
}

/// The words of S2b. Each is the visible text and the accessible label.
pub mod words {
    use super::shown_name;

    /// A wake in progress: the status line of the Workbench page and of a conversation's wait.
    pub const WAKING: &str = "Waking Claude on this PC…";
    /// The same, past [`super::LONG_WAKE`], where nothing waits on it (the Workbench page and a
    /// new conversation's page).
    pub const STILL_WAKING: &str = "Still waking Claude on this PC. It can take a few minutes, \
                                    longest the first time after the PC starts.";
    /// The same, in a conversation whose message waits for it.
    pub const STILL_WAKING_TURN: &str = "Still waking Claude on this PC. It can take a few \
                                         minutes, longest the first time after the PC starts. \
                                         Press Stop to cancel; your message stays here.";
    pub const RESERVED: &str = "Claude on this PC waits while the graphics card is set aside for \
                                a game. It wakes when you send a message after the game.";
    /// Gaming mode is on: the same words as the failed turn and the Engines section.
    pub const GAMING: &str = crate::engines::GAMING_WORDS;
    pub const FAILED: &str = "Claude on this PC didn't wake. Press Retry.";
    /// Where the model is named a line above (a new conversation's page).
    pub const READY: &str = "Claude on this PC is awake.";
    /// The status line's Retry.
    pub const RETRY: &str = "Retry";

    /// (G2a, N5) The page of a conversation that would wake `wanted` while `busy` is answering in
    /// another conversation: both are role words ("deep thinker").
    pub fn busy(busy: &str, wanted: &str) -> String {
        format!(
            "Claude is answering in another conversation with the {}. Send your message here \
             when that reply is done, and the {} wakes.",
            shown_name(busy),
            shown_name(wanted)
        )
    }

    /// "Claude on this PC is awake: {model}."
    pub fn ready(model: &str) -> String {
        format!("Claude on this PC is awake: {}.", shown_name(model))
    }

    /// The hub refused to start the server for want of the app's permission: nothing failed, it
    /// was never allowed. No server name (the user says "Claude on this PC").
    pub fn denied(app: &str) -> String {
        format!(
            "Claude on this PC isn't allowed to start yet. Allow it in the {app}'s settings in \
             Hideout, then press Retry."
        )
    }
}

/// Whether a route warms up when its page comes into sight: only the local one. A route with an
/// API key has nothing on this PC to get ready.
pub fn prewarms(route: &str) -> bool {
    route == hideout_acp::ROUTE_LOCAL
}

/// A hub call a worker needs; the loop sends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Start,
    Stop,
}

impl Ask {
    pub fn method(self) -> &'static str {
        match self {
            Ask::Start => START,
            Ask::Stop => STOP,
        }
    }
}

/// What the hub said of the server: an answer to a call, or its `local.service.state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Server {
    Running,
    Starting,
    Failed,
    Stopped,
    /// The hub refused the call (an older hub, a withdrawn version, a lab hub).
    Refused,
    /// The hub refused it for want of the user's permission (`local.denied`).
    Denied,
}

impl Server {
    /// `{service, state, ours}` read: the state and whether the hub started it. None for
    /// another service or a shape this doesn't know.
    pub fn read(v: &Value, service: &str) -> Option<(Server, bool)> {
        if v.get("service").and_then(Value::as_str) != Some(service) {
            return None;
        }
        let state = match v.get("state").and_then(Value::as_str)? {
            "running" => Server::Running,
            "starting" => Server::Starting,
            "failed" => Server::Failed,
            "stopped" => Server::Stopped,
            _ => return None,
        };
        Some((state, v.get("ours").and_then(Value::as_bool) == Some(true)))
    }

    /// Whether a start being waited on is over.
    fn settled(self) -> bool {
        self != Server::Starting
    }
}

/// Where the local route stands, for the status line.
#[derive(Clone, Debug, PartialEq)]
pub enum Warmth {
    /// Nothing asked yet, or unloaded after idle.
    Cold,
    /// Skipped: the GPU is set aside for a game.
    Reserved,
    /// Skipped: Gaming mode is on.
    Gaming,
    /// The server is being started or the model loaded.
    Starting,
    Ready {
        model: String,
    },
    /// The last warm-up was refused; Send tries again.
    Failed(NotPrepared),
}

/// What the status line says: its words, its tone, and whether Retry goes with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub tone: &'static str,
    pub retry: bool,
}

impl Warmth {
    /// The status line; None when there is nothing to say. `model_shown`: the model is named
    /// a line above, so ready doesn't name it again. `denied`: the words for a start the hub
    /// refused for want of permission (`app` named). `long`: the wake has taken
    /// more than [`LONG_WAKE`].
    pub fn line(&self, model_shown: bool, denied: Option<&str>, long: bool) -> Option<Line> {
        let line = |text: String, tone, retry| Some(Line { text, tone, retry });
        match self {
            Warmth::Cold => None,
            Warmth::Reserved => line(words::RESERVED.into(), "attention", false),
            Warmth::Gaming => line(words::GAMING.into(), "attention", false),
            Warmth::Starting if long => line(words::STILL_WAKING.into(), "active", false),
            Warmth::Starting => line(words::WAKING.into(), "active", false),
            Warmth::Ready { .. } if model_shown => line(words::READY.into(), "off", false),
            Warmth::Ready { model } => line(words::ready(model), "off", false),
            // (G2a) The other model is answering: the page says what happens next, no Retry.
            Warmth::Failed(NotPrepared::Refused(Failure::OtherModelBusy { busy, wanted })) => {
                line(words::busy(busy, wanted), "off", false)
            }
            Warmth::Failed(_) => match denied {
                Some(app) => line(words::denied(app), "attention", true),
                None => line(words::FAILED.into(), "attention", true),
            },
        }
    }
}

/// Wakes the app's loop (a [`Feed`]'s [`Fed::Wake`] in the app).
pub type Wake = Arc<dyn Fn() + Send + Sync>;
/// The clock idle is measured by (the real one in the app, a hand-set one in tests).
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct Inner {
    warmth: Warmth,
    prepared: Option<Prepared>,
    /// The `gpu.reserved` fact as last told.
    reserved: bool,
    /// The `hub.gaming` fact as last told (no fact is false).
    gaming: bool,
    /// The app's first read of `hub.gaming` isn't answered yet: nothing warms until it is.
    gaming_wait: bool,
    /// (Gaming v2) Why Gaming mode holds, for the status line's words only.
    cause: crate::gaming::Cause,
    /// A warm-up was asked for while the read was out.
    begin_waiting: bool,
    /// (G2a) The role it was asked for.
    begin_role: Option<String>,
    /// The hub's last word on the start being waited on.
    server: Option<Server>,
    asks: Vec<Ask>,
    /// The hub said it started the server (its record): only then is it asked to stop it.
    ours: bool,
    /// Turns running on the model.
    turns: usize,
    last_used: Instant,
    /// The status line changed since the loop last drew it.
    changed: bool,
    /// The idle end runs.
    idling: bool,
    /// Workbench pages on screen.
    seen: std::collections::BTreeSet<String>,
    /// The hub refused the last start for want of permission.
    denied: bool,
    /// The spindown that may still be cancelled (its number): set when the timer fires, cleared
    /// by any input and by the spindown itself the instant before it unloads.
    spin: Option<u64>,
    spin_count: u64,
    /// Engine starts in progress (a Send, a Retry, a queued message that got room).
    starts: usize,
    /// Conversations waiting for room (the live limit).
    room: usize,
    /// A leftover load of a Workbench that is gone was taken over (SD2): the timer counts for it
    /// like for a ready model, until the spindown has let it go.
    adopted: bool,
    /// (SD3) The take-over of a dead Workbench's loads hasn't finished: a model may be loaded
    /// that the app doesn't know of yet, so "asleep" isn't said.
    adopting: bool,
    /// The hub's ask about the server waits for the first answer of the Gaming mode read.
    start_after_gaming: bool,
    /// (SD3) When the wake in progress began (a warm-up, or a Send's reload of a model that is
    /// gone); None when nothing wakes. The one long-wake deadline counts from it.
    wake_since: Option<Instant>,
    /// (SD3) The wake has run past [`LONG_WAKE`]: its words say so, once.
    long: bool,
    /// (SD3) `long` became true since the app last looked: conversations waiting on the wake
    /// change their words.
    long_new: bool,
    /// (W3-3) The memory the warm-up asks for: the Engines default for the model (Long only
    /// where it is offered, which the start checks again).
    memory: Memory,
    /// (G2a) The role the warm-up in progress is for ("" when the data lists no roles).
    starting: String,
    /// (G2a) The number of the last warm-up that began.
    run: u64,
    /// (G2a) What the page was (ready on the other role's model) before a warm-up for another
    /// role began: put back when that warm-up is refused because the other model is working.
    before: Option<Warmth>,
    /// (G2a) The last warm-up that was refused because the other model is working.
    busy_note: Option<BusyNote>,
    /// (G2a) Turns running on the model, by the role of their conversation.
    role_turns: BTreeMap<String, usize>,
    /// (G2a) Starts in progress and conversations waiting for room, by role (told by the
    /// service with [`Warm::set_holds_by`]).
    hold_by: BTreeMap<String, usize>,
    /// (G3a) The roles last told to the resident file as busy, and the number of that telling.
    busy_pub: BTreeSet<String>,
    busy_seq: u64,
}

/// (G2a) A warm-up refused because the other model is working: which role wanted it, which run,
/// and the refusal's words.
#[derive(Clone, Debug)]
struct BusyNote {
    wanted: String,
    run: u64,
    failure: Failure,
}

struct Shared {
    inner: Mutex<Inner>,
    cv: Condvar,
    /// A warm-up's Stop: set when the GPU is set aside.
    stop: AtomicBool,
}

/// The local route's warm-up and idle end. Clones share it.
#[derive(Clone)]
pub struct Warm {
    shared: Arc<Shared>,
    route: Arc<Mutex<LocalRoute>>,
    machine: Arc<dyn Machine + Send + Sync>,
    wake: Wake,
    clock: Clock,
    spec: Arc<LocalSpec>,
    /// (G2a) Which roles the last list shows, readable without the route's lock.
    roles: super::Roles,
    /// (SD3) The idle time in effect, in seconds: the user's sleep setting, else the data's
    /// `idle_s`. The route holds the same cell, so a load's `--ttl` follows it.
    idle: Arc<AtomicU64>,
    /// (W3-3) Closes the idle engines of other conversations before a swap (the app's loop does
    /// it). None: nothing can be closed, so nothing is swapped.
    closer: Arc<Mutex<Option<Closer>>>,
    /// (wake diagnosis) Why the hub's start was or wasn't asked, said when it changes.
    diag: Arc<Decisions>,
    /// (G3a) The resident file's writer, shared with the route: told which models are busy
    /// whenever a hold begins or ends. Nothing reads the file yet.
    gpu: Option<super::gpu::ledger::Own>,
}

/// (W3-3) Asks the app to close the idle engines of every conversation but `who`'s; true when
/// it was done.
pub type Closer = Arc<dyn Fn(&str) -> bool + Send + Sync>;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Warm {
    /// (G2a) The roles with a model in the last list read; never takes the route's lock.
    pub fn roles(&self) -> &super::Roles {
        &self.roles
    }

    pub fn new(
        route: LocalRoute,
        machine: Arc<dyn Machine + Send + Sync>,
        wake: Wake,
        clock: Clock,
    ) -> Warm {
        Warm::shared(Arc::new(Mutex::new(route)), machine, wake, clock)
    }

    /// [`Warm::new`] on a route the engines' starts share (S3's [`crate::live::Setup`]): one
    /// lock, one record of what was loaded.
    pub fn shared(
        route: Arc<Mutex<LocalRoute>>,
        machine: Arc<dyn Machine + Send + Sync>,
        wake: Wake,
        clock: Clock,
    ) -> Warm {
        let now = clock();
        let (spec, idle, roles, gpu) = {
            let r = locked(&route);
            (r.spec.clone(), r.idle_cell(), r.roles(), r.gpu_own())
        };
        Warm {
            gpu,
            idle,
            roles,
            closer: Arc::default(),
            diag: Arc::new(Decisions::new(crate::diag::stderr())),
            spec: Arc::new(spec),
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner {
                    warmth: Warmth::Cold,
                    prepared: None,
                    reserved: false,
                    gaming: false,
                    gaming_wait: false,
                    cause: crate::gaming::Cause::Unnamed,
                    begin_waiting: false,
                    begin_role: None,
                    server: None,
                    asks: Vec::new(),
                    ours: false,
                    turns: 0,
                    last_used: now,
                    changed: false,
                    idling: false,
                    seen: Default::default(),
                    denied: false,
                    spin: None,
                    spin_count: 0,
                    starts: 0,
                    room: 0,
                    adopted: false,
                    adopting: false,
                    start_after_gaming: false,
                    wake_since: None,
                    long: false,
                    long_new: false,
                    memory: Memory::Everyday,
                    starting: String::new(),
                    run: 0,
                    before: None,
                    busy_note: None,
                    role_turns: BTreeMap::new(),
                    hold_by: BTreeMap::new(),
                    busy_pub: BTreeSet::new(),
                    busy_seq: 0,
                }),
                cv: Condvar::new(),
                stop: AtomicBool::new(false),
            }),
            route,
            machine,
            wake,
            clock,
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        locked(&self.shared.inner)
    }

    /// (wake diagnosis) Where the diagnostic lines go (stderr unless a test sets another).
    pub fn set_diag(&self, sink: Sink) {
        self.diag.set_sink(sink);
    }

    /// (wake diagnosis) One diagnostic line, now (already bounded by [`crate::diag`]).
    pub fn say(&self, line: &str) {
        self.diag.say(line);
    }

    /// Any input: the timer counts from now and a spindown that hasn't unloaded yet is
    /// cancelled.
    fn touch(&self, g: &mut Inner) {
        g.last_used = (self.clock)();
        g.spin = None;
    }

    /// A Send on an engine that already runs: input, nothing more (its model is checked by
    /// [`Warm::reload`]).
    pub fn input(&self) {
        let mut g = self.inner();
        self.touch(&mut g);
    }

    /// Nothing holds the timer: no turn, no start, nobody waiting for room.
    fn free(g: &Inner) -> bool {
        g.turns == 0 && g.starts == 0 && g.room == 0 && !matches!(g.warmth, Warmth::Starting)
    }

    /// The service's holds, set before each tick: `starts` engine starts in progress and `room`
    /// conversations waiting for room. A hold that begins cancels a spindown that hasn't
    /// unloaded yet; one that ends counts idle from now.
    pub fn set_holds(&self, starts: usize, room: usize) {
        self.set_holds_by(starts, room, BTreeMap::new());
    }

    /// [`Warm::set_holds`] with the same holds told by role too (G2a: `by` is the starts in
    /// progress plus the conversations waiting for room, per role id; "" when the data lists no
    /// roles): a swap to another model reads only the holds of the other roles.
    pub fn set_holds_by(&self, starts: usize, room: usize, by: BTreeMap<String, usize>) {
        let mut g = self.inner();
        g.hold_by = by;
        if g.starts != starts || g.room != room {
            g.starts = starts;
            g.room = room;
            self.touch(&mut g);
            Warm::busy_over(&mut g);
        }
        self.publish_busy(g);
    }

    /// (G3a) The roles with a hold on the model: a reply, a tool, an open card, a start, or a
    /// wait for room. `""` when a hold exists that no role is told for (the data lists no roles).
    fn busy_roles(g: &Inner) -> BTreeSet<String> {
        let mut roles: BTreeSet<String> = g
            .role_turns
            .iter()
            .chain(g.hold_by.iter())
            .filter(|(_, n)| **n > 0)
            .map(|(r, _)| r.clone())
            .collect();
        if roles.is_empty() && (g.turns > 0 || g.starts > 0 || g.room > 0) {
            roles.insert(String::new());
        }
        roles
    }

    /// (G3a) Tells the resident file which models are busy, only when that changed since the
    /// last telling (a change edge, no timer). The file is written after the lock is let go.
    fn publish_busy(&self, mut g: MutexGuard<'_, Inner>) {
        let Some(own) = self.gpu.as_ref() else {
            return;
        };
        let now = Warm::busy_roles(&g);
        if now == g.busy_pub {
            return;
        }
        g.busy_pub = now.clone();
        g.busy_seq += 1;
        let seq = g.busy_seq;
        drop(g);
        own.set_busy(&now, seq);
    }

    /// (G2a) Nothing holds the model any more: the line about the other model working goes.
    fn busy_over(g: &mut Inner) {
        if g.busy_note.is_some() && Warm::free(g) {
            g.busy_note = None;
            g.changed = true;
        }
    }

    /// (G2a) Whether a conversation of a role other than `wanted` holds the model: a reply, a
    /// tool, an open card, a start, or a wait for room. Read live under the one lock.
    pub fn busy_other(&self, wanted: &str) -> bool {
        let g = self.inner();
        g.role_turns
            .iter()
            .chain(g.hold_by.iter())
            .any(|(role, n)| role != wanted && *n > 0)
    }

    /// The server's id (the manifest's `[[local_service]]`).
    pub fn service(&self) -> &str {
        &self.spec.service.id
    }

    pub fn warmth(&self) -> Warmth {
        self.inner().warmth.clone()
    }

    /// Whether the hub said it started the server.
    pub fn ours(&self) -> bool {
        self.inner().ours
    }

    /// The status line (`model_shown`: see [`Warmth::line`]); the app is the Workbench.
    pub fn line(&self, model_shown: bool) -> Option<Line> {
        self.line_for(None, model_shown)
    }

    /// [`Warm::line`] for a page of `role` (G2a): when a warm-up for that role was refused because
    /// the other model is working, the page says so (N5) until that reply is done.
    pub fn line_for(&self, role: Option<&str>, model_shown: bool) -> Option<Line> {
        let g = self.inner();
        if let Some(BusyNote {
            wanted,
            failure: Failure::OtherModelBusy { busy, wanted: name },
            ..
        }) = &g.busy_note
        {
            let mine = self.spec.resolve_role(role).unwrap_or_default();
            if *wanted == mine && !matches!(g.warmth, Warmth::Starting) {
                return Some(Line {
                    text: words::busy(busy, name),
                    tone: "off",
                    retry: false,
                });
            }
        }
        let denied = g.denied.then_some("Workbench");
        // Gaming mode (or the reservation) wins at once: a wake whose load is still finishing
        // isn't said (SD3).
        let warmth = match (&g.warmth, g.gaming, g.reserved) {
            (Warmth::Starting, true, _) => Warmth::Gaming,
            (Warmth::Starting, false, true) => Warmth::Reserved,
            // A Send's reload of a model that is gone is a wake too.
            (Warmth::Cold, false, false) if g.wake_since.is_some() => Warmth::Starting,
            // (W3-3) So is a swap of the load for a larger one: the model is unloaded and loaded
            // again, the slowest wake there is.
            (Warmth::Ready { .. }, false, false) if g.wake_since.is_some() => Warmth::Starting,
            (w, _, _) => w.clone(),
        };
        let mut line = warmth.line(model_shown, denied, g.long);
        // (Gaming v2) The hold names the game, or the toggle, and what to press.
        if let (Warmth::Gaming, Some(l)) = (&warmth, line.as_mut()) {
            l.text = g.cause.engine();
        }
        line
    }

    /// (SD3) Unloaded, loading or loaded, for the Engines value. None while Gaming mode or the
    /// reservation holds it, and after a failed start: no word is said for a state the app
    /// doesn't know.
    pub fn sleep_state(&self) -> Option<Sleep> {
        let g = self.inner();
        if g.gaming || g.reserved {
            return None;
        }
        match g.warmth {
            // Not read yet: the take-over may still find a loaded model.
            Warmth::Cold if g.adopting && !g.adopted && g.wake_since.is_none() => None,
            Warmth::Starting => Some(Sleep::Waking),
            _ if g.wake_since.is_some() => Some(Sleep::Waking),
            Warmth::Ready { .. } => Some(Sleep::Awake),
            Warmth::Cold if g.adopted => Some(Sleep::Awake),
            Warmth::Cold => Some(Sleep::Asleep),
            Warmth::Reserved | Warmth::Gaming | Warmth::Failed(_) => None,
        }
    }

    /// (SD3) The take-over of a dead Workbench's loads is about to run (`true`, set before its
    /// thread starts) or is over without it (`false`). Until then a cold model is not said to be
    /// asleep: a missing reading is never shown as one.
    pub fn adopting(&self, on: bool) {
        let mut g = self.inner();
        if g.adopting != on {
            g.adopting = on;
            g.changed = true;
            drop(g);
            (self.wake)();
        }
    }

    /// (SD3) The wake has run past [`LONG_WAKE`] (its words are the long ones).
    pub fn long_wake(&self) -> bool {
        self.inner().long
    }

    /// (SD3) True once after the wake ran past [`LONG_WAKE`]: a conversation waiting on it
    /// changes its status words.
    pub fn take_long(&self) -> bool {
        std::mem::take(&mut self.inner().long_new)
    }

    /// (SD3) The idle time in effect, in seconds.
    pub fn idle_s(&self) -> u64 {
        self.idle.load(Ordering::SeqCst)
    }

    /// (SD3) The data's idle time: what an untouched setting follows.
    pub fn data_idle_s(&self) -> u64 {
        self.spec.idle_s
    }

    /// (SD3) The user's sleep time took effect, or changed by hand: the timer counts again from
    /// now, at once and with no restart. A reply that runs is never cut and every hold still
    /// holds (the timer only counts when nothing does). True when the time changed.
    pub fn set_idle_s(&self, seconds: u64) -> bool {
        // Under the one lock, so a tick never compares the new time with the old last use.
        let mut g = self.inner();
        if self.idle.swap(seconds, Ordering::SeqCst) == seconds {
            return false;
        }
        self.touch(&mut g);
        // The page shows the new state; the loop takes the deadline again.
        g.changed = true;
        drop(g);
        (self.wake)();
        true
    }

    /// A wake begins: the one long-wake deadline counts from now (when none runs already).
    fn wake_began(&self, g: &mut Inner) {
        if g.wake_since.is_none() {
            g.wake_since = Some((self.clock)());
        }
    }

    /// A wake ended, for any reason: its deadline and its long words go with it.
    fn wake_ended(g: &mut Inner) {
        g.wake_since = None;
        g.long = false;
        g.long_new = false;
    }

    /// The status line's words and tone, as on the Workbench page.
    pub fn words(&self) -> Option<(String, &'static str)> {
        self.line(false).map(|l| (l.text, l.tone))
    }

    /// [`Warm::words`] for a page of `role` (G2a).
    pub fn words_for(&self, role: Option<&str>) -> Option<(String, &'static str)> {
        self.line_for(role, false).map(|l| (l.text, l.tone))
    }

    /// True once after the status line changed.
    pub fn take_changed(&self) -> bool {
        std::mem::take(&mut self.inner().changed)
    }

    /// The hub calls to send now.
    pub fn take_asks(&self) -> Vec<Ask> {
        let mut g = self.inner();
        let asks = std::mem::take(&mut g.asks);
        // A stop of the server is not sent once a Send has begun a warm-up (or any hold began)
        // since it was decided: the server is still ours and still wanted.
        let quiet = Warm::quiet(&g);
        asks.into_iter()
            .filter(|a| {
                let keep = *a != Ask::Stop || quiet;
                if !keep {
                    g.ours = true;
                }
                keep
            })
            .collect()
    }

    /// Nothing is using or about to use the model: it is cold or set aside, with no hold.
    fn quiet(g: &Inner) -> bool {
        matches!(g.warmth, Warmth::Cold | Warmth::Reserved | Warmth::Gaming) && Warm::free(g)
    }

    /// The longest [`Warm::for_turn`] waits: the hub's start, the lock and the load, each at
    /// the data's limit.
    pub fn turn_limit(&self) -> Duration {
        let s = &self.spec;
        LocalSpec::secs(s.service.start_s + s.check_s * 3 + s.lock_wait_s + s.load_s) + HUB_SLACK
    }

    /// A Workbench page's `ui.visibility`: one coming into sight counts as input (the idle timer
    /// counts again) and nothing else (#1946): opening the page never asks the hub for the
    /// server and never loads a model, so nothing is resident, and no 23 GB load happens, before
    /// the user sends. Always false: it starts no warm-up. A Send wakes ([`Warm::for_turn`]).
    pub fn visibility(&self, panel: &str, state: &str) -> bool {
        self.visibility_for(panel, state, None)
    }

    /// [`Warm::visibility`] for a page of `role` (G2a): the warm-up is for that role.
    pub fn visibility_for(&self, panel: &str, state: &str, role: Option<&str>) -> bool {
        // (#1946) The role no longer matters here: no warm-up starts for it.
        let _ = role;
        let mut g = self.inner();
        if state == "visible" {
            if g.seen.insert(panel.to_string()) {
                // A page coming into sight is input: the timer counts from now.
                self.touch(&mut g);
            }
        } else {
            g.seen.remove(panel);
        }
        false
    }

    /// (SD4) The user took the composer or typed in it (`ui.activity`): input that counts the
    /// timer again and starts the warm-up when nothing is loaded, as a page coming into sight
    /// does, so it is gated by Gaming mode and the reservation exactly as every wake. It starts no
    /// load while a turn runs or a spindown is under way (the next Send wakes it), and does not
    /// try again a warm-up that failed (Retry and Send do). True when it started a warm-up.
    pub fn activity(&self) -> bool {
        self.activity_for(None)
    }

    /// [`Warm::activity`] for a page of `role` (G2a).
    pub fn activity_for(&self, role: Option<&str>) -> bool {
        {
            let mut g = self.inner();
            self.touch(&mut g);
            let why = if g.turns > 0 {
                Some(NoStart::Turn)
            } else if g.idling {
                Some(NoStart::Idling)
            } else if matches!(g.warmth, Warmth::Failed(_)) {
                Some(NoStart::Failed)
            } else {
                None
            };
            if let Some(why) = why {
                drop(g);
                self.diag.no_start(why);
                return false;
            }
        }
        self.begin_for(role)
    }

    /// Starts the warm-up unless one runs, the model is ready, or the GPU is set aside. True
    /// when it started one.
    pub fn begin(&self) -> bool {
        self.begin_for(None)
    }

    /// [`Warm::begin`] for `role` (G2a; none asked is the first role). A model that is ready
    /// for the role is left as it is; one ready for another role is swapped for the role's by the
    /// warm-up ([`LocalRoute::prepare_role`]). A warm-up for another role that runs is not
    /// interrupted: the Send that wants this role waits for it and begins again.
    pub fn begin_for(&self, role: Option<&str>) -> bool {
        let want = self.spec.resolve_role(role);
        let mut g = self.inner();
        match &g.warmth {
            Warmth::Starting => {
                self.touch(&mut g);
                drop(g);
                self.diag.no_start(NoStart::InFlight);
                return false;
            }
            Warmth::Ready { .. }
                if g.prepared
                    .as_ref()
                    .is_none_or(|p| self.spec.serves(&p.model, want.as_deref())) =>
            {
                // A Send or Retry on a ready model: a spindown that hasn't unloaded yet is
                // cancelled.
                self.touch(&mut g);
                drop(g);
                self.diag.no_start(NoStart::Ready);
                return false;
            }
            _ => {}
        }
        if g.gaming_wait {
            // The first read of the Gaming mode fact is out: begin when it is answered.
            g.begin_waiting = true;
            g.begin_role = want;
            drop(g);
            self.diag.no_start(NoStart::GamingRead);
            return false;
        }
        if let Some(held) = self.held(&g) {
            let why = match held {
                Warmth::Gaming => NoStart::Gaming,
                _ => NoStart::Reserved,
            };
            if g.warmth != held {
                g.warmth = held;
                g.changed = true;
            }
            drop(g);
            self.diag.no_start(why);
            return false;
        }
        // (G2a) Ready on another role's model: put back if the swap is refused for a working reply.
        g.before = matches!(g.warmth, Warmth::Ready { .. }).then(|| g.warmth.clone());
        g.warmth = Warmth::Starting;
        g.starting = want.clone().unwrap_or_default();
        g.run += 1;
        g.busy_note = None;
        self.wake_began(&mut g);
        // A warm-up beginning is input: a spindown waiting for the route's lock is cancelled.
        self.touch(&mut g);
        g.server = None;
        g.denied = false;
        g.changed = true;
        self.shared.stop.store(false, Ordering::SeqCst);
        drop(g);
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("workbench-warm".into())
            .spawn(move || me.run(want));
        if spawned.is_err() {
            self.settle(Err(NotPrepared::Refused(Failure::ServerDown {
                server: self.spec.name.clone(),
            })));
        }
        true
    }

    /// What holds the warm-up now, read live: Gaming mode (its words win) or the reservation
    /// (the fact or Thicket's file). None when nothing does.
    fn held(&self, g: &Inner) -> Option<Warmth> {
        if g.gaming || self.machine.gaming() {
            Some(Warmth::Gaming)
        } else if g.reserved || self.machine.reserved_file() {
            Some(Warmth::Reserved)
        } else {
            None
        }
    }

    /// Whether Gaming mode or the reservation holds the warm-up now, read live (SD3: no wake is
    /// said for a load that will be refused).
    pub fn held_now(&self) -> bool {
        let g = self.inner();
        self.held(&g).is_some()
    }

    /// The warm-up, on its own thread.
    fn run(&self, role: Option<String>) {
        let got = self.warm_up(role.as_deref());
        self.settle(got);
    }

    fn settle(&self, got: Result<Prepared, NotPrepared>) {
        let now = (self.clock)();
        let mut g = self.inner();
        // A load that finished after Gaming mode (or the reservation) began isn't kept: the model
        // is unloaded below, and the page doesn't say ready for it.
        let got = match (got, self.held(&g)) {
            (Ok(_), Some(Warmth::Gaming)) => Err(NotPrepared::Refused(Failure::Gaming)),
            (Ok(_), Some(_)) => Err(NotPrepared::Refused(Failure::GpuReserved {
                during_reply: false,
            })),
            (got, _) => got,
        };
        let unload = matches!(got, Err(NotPrepared::Refused(_))) && g.turns == 0;
        Warm::wake_ended(&mut g);
        let before = g.before.take();
        g.warmth = match got {
            Ok(p) => {
                let model = p.model.clone();
                g.prepared = Some(p);
                g.last_used = now;
                g.spin = None;
                g.busy_note = None;
                Warmth::Ready { model }
            }
            // (G2a) The other model is working: it stays loaded and ready, and a Send that wanted
            // this role is told why (or this page says so).
            Err(NotPrepared::Refused(failure @ Failure::OtherModelBusy { .. })) => {
                g.last_used = now;
                g.busy_note = Some(BusyNote {
                    wanted: g.starting.clone(),
                    run: g.run,
                    failure: failure.clone(),
                });
                before.unwrap_or(Warmth::Failed(NotPrepared::Refused(failure)))
            }
            Err(NotPrepared::Refused(Failure::Gaming)) => Warmth::Gaming,
            Err(NotPrepared::Refused(Failure::GpuReserved { .. })) => Warmth::Reserved,
            Err(NotPrepared::Stopped) if g.gaming => Warmth::Gaming,
            Err(NotPrepared::Stopped) if g.reserved => Warmth::Reserved,
            Err(NotPrepared::Stopped) => Warmth::Cold,
            Err(e) => {
                // A server the hub started stays up until idle ends it.
                g.last_used = now;
                Warmth::Failed(e)
            }
        };
        g.changed = true;
        drop(g);
        self.shared.cv.notify_all();
        (self.wake)();
        // Held by anything `held` counts, Thicket's reservation file too, as the refusal was.
        if unload && self.held_now() {
            let me = self.clone();
            let _ = std::thread::Builder::new()
                .name("workbench-unload".into())
                .spawn(move || {
                    locked(&me.route).on_reserved(&*me.machine, false);
                });
        }
    }

    fn warm_up(&self, role: Option<&str>) -> Result<Prepared, NotPrepared> {
        let m = &*self.machine;
        let reserved = || {
            Err(NotPrepared::Refused(Failure::GpuReserved {
                during_reply: false,
            }))
        };
        if m.gaming() || self.inner().gaming {
            self.diag.no_start(NoStart::Gaming);
            return Err(NotPrepared::Refused(Failure::Gaming));
        }
        if self.inner().reserved || m.reserved_file() {
            self.diag.no_start(NoStart::Reserved);
            return reserved();
        }
        // The hub's start only when nothing answers and the server is installed: without its
        // tool, S2's words say to install it, and the hub's start would fail the same way.
        if m.list(LocalSpec::secs(self.spec.check_s)).is_some() {
            self.diag.no_start(NoStart::Answers);
        } else if !m.tool_present() {
            self.diag.no_start(NoStart::NoTool);
        } else {
            self.start_server();
        }
        let (fact, memory) = {
            let g = self.inner();
            (g.reserved, g.memory)
        };
        let mut route = locked(&self.route);
        // (G2a) Another model of ours may be swapped for this role's, unless one of its
        // conversations holds it. No conversation of ours is exempt: nothing here is a Send.
        let wanted = self.spec.resolve_role(role).unwrap_or_default();
        let busy = || self.busy_other(&wanted);
        let close = || self.close_idle("");
        let across = Swap {
            busy: &busy,
            close_idle: &close,
        };
        route.prepare_role(
            m,
            fact,
            &self.shared.stop,
            &mut |_| {},
            memory,
            None,
            role,
            Some(&across),
        )
    }

    /// (W3-3) The memory the warm-up asks for: the Engines default (the page and a pick set it).
    pub fn set_memory(&self, memory: Memory) {
        self.inner().memory = memory;
    }

    /// (W3-3) Where the app's loop closes idle engines for a swap.
    pub fn set_closer(&self, closer: Closer) {
        *locked(&self.closer) = Some(closer);
    }

    /// Closes the idle engines of every conversation but `who`'s; false when it can't be done.
    fn close_idle(&self, who: &str) -> bool {
        let closer = locked(&self.closer).clone();
        closer.is_some_and(|c| c(who))
    }

    /// (W3-3) Whether anything but the caller holds the model: more turns than `own_turns` (a
    /// reply, a tool, an open permission card) or more starts than `own_starts` (another
    /// conversation's start, or a Retry) or any conversation waiting for room. Read live under the
    /// one lock.
    pub fn busy(&self, own_turns: usize, own_starts: usize) -> bool {
        let g = self.inner();
        g.turns > own_turns || g.starts > own_starts || g.room > 0
    }

    /// Asks the hub to start the server and waits for its last word, at most the manifest's
    /// `start_s` and some slack. Whatever it says, [`LocalRoute::prepare`] then reads the list
    /// again: a server that still doesn't answer gets S2's refusal.
    fn start_server(&self) {
        let mut g = self.inner();
        g.server = None;
        g.asks.push(Ask::Start);
        drop(g);
        self.diag.start_asked();
        (self.wake)();
        let limit = LocalSpec::secs(self.spec.service.start_s) + HUB_SLACK;
        let g = self.inner();
        let shared = &self.shared;
        let _ = shared.cv.wait_timeout_while(g, limit, |i| {
            !i.server.is_some_and(Server::settled) && !shared.stop.load(Ordering::SeqCst)
        });
    }

    /// The hub's answer to a call, or its `local.service.state` event. `ours` is the hub's
    /// record, the only proof of who started the server.
    pub fn on_server(&self, state: Server, ours: bool) {
        let mut g = self.inner();
        match state {
            Server::Running | Server::Starting => g.ours = ours,
            Server::Failed | Server::Stopped => g.ours = false,
            Server::Refused => {}
            Server::Denied => g.denied = true,
        }
        g.server = Some(state);
        drop(g);
        self.shared.cv.notify_all();
    }

    /// `gpu.reserved` was told. Set aside: a warm-up stops before its lock and load, and the
    /// model loaded here is unloaded when no turn runs (S2's `on_reserved`). Free again: a page
    /// on screen warms up again.
    pub fn on_reserved(&self, reserved: bool) {
        let mut g = self.inner();
        if g.reserved == reserved {
            return;
        }
        g.reserved = reserved;
        self.hold_changed(g);
    }

    /// `hub.gaming` was told (a missing fact is off). The same as the reservation: on, a
    /// warm-up stops before its lock and load and the model loaded here is unloaded when no turn
    /// runs; off, nothing loads until the next Send (#1946).
    pub fn on_gaming(&self, on: bool) {
        self.machine.set_gaming(on);
        let mut g = self.inner();
        if g.gaming == on {
            return;
        }
        g.gaming = on;
        self.hold_changed(g);
    }

    /// (Gaming v2) Why Gaming mode holds, as the app was told: the status line's words and the
    /// log's, nothing else. Holds nothing and starts nothing.
    pub fn set_gaming_cause(&self, cause: crate::gaming::Cause) {
        self.diag.set_gaming_note(cause.diag());
        self.inner().cause = cause;
    }

    /// The app's first read of `hub.gaming` was sent: nothing warms until [`Warm::gaming_answered`].
    pub fn gaming_wait(&self) {
        self.inner().gaming_wait = true;
    }

    /// The first read of `hub.gaming` was answered (or refused, `on` false: no value is not
    /// gaming). A warm-up asked for meanwhile begins now, unless gaming holds it.
    pub fn gaming_answered(&self, on: bool) {
        self.inner().gaming_wait = false;
        self.on_gaming(on);
        let ask = {
            let mut g = self.inner();
            let held =
                g.gaming || g.reserved || self.machine.gaming() || self.machine.reserved_file();
            let ask = std::mem::take(&mut g.start_after_gaming) && !held;
            if ask {
                g.asks.push(Ask::Start);
            }
            ask
        };
        if ask {
            self.diag.start_asked();
            (self.wake)();
        }
        let (waiting, role) = {
            let mut g = self.inner();
            (
                std::mem::take(&mut g.begin_waiting),
                std::mem::take(&mut g.begin_role),
            )
        };
        if waiting {
            self.begin_for(role.as_deref());
        }
    }

    /// Whether Gaming mode is on, as last told.
    pub fn gaming(&self) -> bool {
        self.inner().gaming
    }

    /// The reservation or Gaming mode changed (the flag is already set).
    fn hold_changed(&self, mut g: MutexGuard<'_, Inner>) {
        let Some(held) = (if g.gaming {
            Some(Warmth::Gaming)
        } else if g.reserved {
            Some(Warmth::Reserved)
        } else {
            None
        }) else {
            let again = matches!(g.warmth, Warmth::Reserved | Warmth::Gaming);
            if again {
                g.warmth = Warmth::Cold;
                g.changed = true;
            }
            // (#1946) Not woken again here, even with a page in sight: that is a model loading
            // that nobody asked for. The next Send (or typing) wakes it.
            drop(g);
            return;
        };
        self.shared.stop.store(true, Ordering::SeqCst);
        // (SD3) Gaming mode (or the reservation) ends the wake's words and its deadline now.
        if g.wake_since.is_some() || g.long {
            Warm::wake_ended(&mut g);
            g.changed = true;
        }
        let unload = (matches!(g.warmth, Warmth::Ready { .. }) || g.adopted) && g.turns == 0;
        if unload {
            g.adopted = false;
        }
        if !matches!(g.warmth, Warmth::Starting) && (g.turns == 0) && g.warmth != held {
            g.warmth = held;
            g.prepared = None;
            g.changed = true;
        }
        drop(g);
        self.shared.cv.notify_all();
        if unload {
            let me = self.clone();
            let _ = std::thread::Builder::new()
                .name("workbench-unload".into())
                .spawn(move || {
                    locked(&me.route).on_reserved(&*me.machine, false);
                });
        }
    }

    /// Send: waits for the warm-up (starting one when there is none), at most `limit`, and
    /// counts a turn on the model until [`Warm::turn_ended`]. Never called on the app's loop
    /// thread: the hub's answers arrive there.
    pub fn for_turn(&self, limit: Duration) -> Result<Prepared, NotPrepared> {
        self.for_turn_with(
            limit,
            None,
            Memory::Everyday,
            &AtomicBool::new(false),
            &mut |_| {},
        )
    }

    /// [`Warm::for_turn`] for a conversation's Memory (W3-3). What the warm-up got ready is
    /// handed over only when its load is at least the size the conversation asks for; when it is
    /// smaller and ours, the conversation runs its own start instead: with `swap` (the
    /// conversation's id), the larger size is loaded in its place if it fits and nothing else
    /// holds the model ([`LocalRoute::prepare_full`]); a failure of that start is the answer. The
    /// swap runs before the turn is counted, and a panic in it ends as a refusal with nothing
    /// counted. The handed-over start is seen through the conversation's Memory
    /// ([`Prepared::for_memory`]).
    pub fn for_turn_with(
        &self,
        limit: Duration,
        swap: Option<&str>,
        memory: Memory,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
    ) -> Result<Prepared, NotPrepared> {
        self.for_turn_for(limit, swap, memory, stop, on_step, None)
    }

    /// [`Warm::for_turn_with`] for a conversation of `role` (G2a). What the warm-up got ready is
    /// handed over only when it serves the role; for another role a warm-up for this one begins
    /// (it swaps the model unless a conversation of the other role is working, then the answer is
    /// [`Failure::OtherModelBusy`]) and this Send waits for it. Another role's warm-up that runs
    /// is waited for first, never interrupted.
    pub fn for_turn_for(
        &self,
        limit: Duration,
        swap: Option<&str>,
        memory: Memory,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        role: Option<&str>,
    ) -> Result<Prepared, NotPrepared> {
        let mut tried = swap.is_none();
        let want = self.spec.resolve_role(role);
        let key = want.clone().unwrap_or_default();
        // A warm-up for another role at most ends once before this role's begins, and one more
        // for the Send's own: more than that is a state this can't make sense of.
        let mut rounds = 0;
        loop {
            rounds += 1;
            self.begin_for(role);
            let g = self.inner();
            let began = g.run;
            let (mut g, _) = self
                .shared
                .cv
                .wait_timeout_while(g, limit, |i| i.warmth == Warmth::Starting)
                .unwrap_or_else(|p| p.into_inner());
            // (G2a) The model of another role is working: nothing was unloaded, and this Send says
            // why. Only a refusal of a warm-up that began no earlier than this Send's own counts.
            if let Some(n) = g.busy_note.as_ref() {
                if n.wanted == key && n.run >= began {
                    return Err(NotPrepared::Refused(n.failure.clone()));
                }
            }
            match g.warmth.clone() {
                Warmth::Ready { .. } => {
                    let Some(p) = g.prepared.clone() else {
                        return Err(NotPrepared::Stopped);
                    };
                    if !self.spec.serves(&p.model, want.as_deref()) {
                        // Ready for another role: a warm-up for this one begins on the next round.
                        drop(g);
                        if rounds >= 4 {
                            return Err(NotPrepared::Refused(Failure::StartProblem));
                        }
                        continue;
                    }
                    if let (false, Some(who)) = (tried, swap) {
                        // An Everyday conversation asks what the warm-up just tried: its load is the
                        // usual start (a later message may upgrade it).
                        if memory == Memory::Long
                            && p.own
                            && p.context_known
                            && p.load < p.asks(memory)
                        {
                            tried = true;
                            drop(g);
                            // A failure of this start is this Send's answer (never a second
                            // load behind the user's back: a timed-out Long load may still
                            // finish); so is a Stop, which starts nothing more.
                            self.own_start(who, memory, stop, on_step, role)?;
                            if stop.load(Ordering::SeqCst) {
                                return Err(NotPrepared::Stopped);
                            }
                            continue;
                        }
                    }
                    g.turns += 1;
                    *g.role_turns.entry(key.clone()).or_default() += 1;
                    self.touch(&mut g);
                    let ready = p.for_memory(memory);
                    self.publish_busy(g);
                    return Ok(ready);
                }
                other => return self.not_ready(other, limit),
            }
        }
    }

    /// (#2123) The context `model` is loaded with now, read once from the server's list (the
    /// warm start's own number may be older than a reload by another program). None when it
    /// can't be read: the caller keeps what it had.
    pub fn loaded_context_now(&self, model: &str, api_id: &str) -> Option<u64> {
        super::loaded_context_now(&self.spec, &*self.machine, model, api_id)
    }

    /// (W3-3) The conversation's own start in place of a smaller warm-up load of ours: a start
    /// that may swap it. What it got is the warm-up's state from here (the old load is gone when
    /// it swapped), so everyone sees one model.
    fn own_start(
        &self,
        who: &str,
        memory: Memory,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        role: Option<&str>,
    ) -> Result<(), NotPrepared> {
        // A swap is a wake: from its first step the page says waking, and the long-wake words
        // come at their deadline (settle ends it).
        let mut began = false;
        let mut stepped = |step: Step| {
            if !began {
                began = true;
                {
                    let mut g = self.inner();
                    self.wake_began(&mut g);
                    g.changed = true;
                }
                (self.wake)();
            }
            on_step(step);
        };
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let fact = self.inner().reserved;
            let mut route = locked(&self.route);
            let busy = || self.busy(0, 1);
            let close = || self.close_idle(who);
            let sw = Swap {
                busy: &busy,
                close_idle: &close,
            };
            // (G2a) The same start may also swap the other role's model: held by that role's
            // conversations only.
            let wanted = self.spec.resolve_role(role).unwrap_or_default();
            let busy_other = || self.busy_other(&wanted);
            let across = Swap {
                busy: &busy_other,
                close_idle: &close,
            };
            route.prepare_role(
                &*self.machine,
                fact,
                stop,
                &mut stepped,
                memory,
                Some(&sw),
                role,
                Some(&across),
            )
        }))
        .unwrap_or_else(|payload| {
            // The Workbench has no logger: stderr reaches its log file.
            eprintln!(
                "hideout.workbench: the start before a Send panicked: {}",
                crate::live::panic_message(&*payload)
            );
            Err(NotPrepared::Refused(Failure::StartProblem))
        });
        let failed = got.as_ref().err().cloned();
        self.settle(got);
        failed.map_or(Ok(()), Err)
    }

    /// (#1848) The user's press to unload another program's models, on the start's own thread
    /// ([`LocalRoute::unload_others`]). A warm-up already running may have read the list before
    /// the unload: it is waited for (at most `limit`), so its refusal is never this press's answer
    /// (the start that follows begins a new one).
    pub fn unload_others(
        &self,
        named: &[(String, String)],
        limit: Duration,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        in_use: &super::InUse,
    ) -> Result<(), NotPrepared> {
        let fact = self.inner().reserved;
        locked(&self.route).unload_others(&*self.machine, named, fact, stop, on_step, in_use)?;
        let g = self.inner();
        drop(
            self.shared
                .cv
                .wait_timeout_while(g, limit, |i| i.warmth == Warmth::Starting)
                .unwrap_or_else(|p| p.into_inner()),
        );
        Ok(())
    }

    /// What `for_turn` says when the warm-up isn't ready.
    fn not_ready(&self, warmth: Warmth, limit: Duration) -> Result<Prepared, NotPrepared> {
        match warmth {
            Warmth::Ready { .. } => Err(NotPrepared::Stopped),
            Warmth::Failed(e) => Err(e),
            Warmth::Gaming => Err(NotPrepared::Refused(Failure::Gaming)),
            Warmth::Reserved => Err(NotPrepared::Refused(Failure::GpuReserved {
                during_reply: false,
            })),
            Warmth::Starting => Err(NotPrepared::Refused(Failure::LoadTimedOut {
                model: self.spec.model[0].name.clone(),
                server: self.spec.name.clone(),
                limit_s: limit.as_secs(),
            })),
            Warmth::Cold => Err(NotPrepared::Stopped),
        }
    }

    /// A turn began on an engine that is already live (its start's [`Warm::for_turn`] counted
    /// the first): idle waits until it ends.
    pub fn turn_began(&self) {
        self.turn_began_for(None);
    }

    /// [`Warm::turn_began`] for a conversation of `role` (G2a).
    pub fn turn_began_for(&self, role: Option<&str>) {
        let key = self.spec.resolve_role(role).unwrap_or_default();
        let mut g = self.inner();
        g.turns += 1;
        *g.role_turns.entry(key).or_default() += 1;
        self.touch(&mut g);
        self.publish_busy(g);
    }

    /// The engines' side unloaded what the route loaded (S3: the last engine closed): the next
    /// Send warms up again. A server the hub started stays up until idle ends it.
    pub fn released(&self) {
        self.cool(self.inner());
    }

    /// (#2086) How many warm-ups have begun: taken when an unload is decided, and given back to
    /// [`Warm::release_if`].
    pub fn runs(&self) -> u64 {
        self.inner().run
    }

    /// (#2086) [`Warm::released`] ahead of an unload, only if `unclaimed` still says so under
    /// the lock a Send takes to be handed the ready model, and no warm-up runs or has begun
    /// since `run`. False: nothing is to be unloaded. What a warm-up keeps from being unloaded
    /// is its own from here: the idle time (or Gaming mode, or the reservation) unloads it,
    /// however the warm-up ends.
    pub fn release_if(&self, unclaimed: &dyn Fn() -> bool, run: u64) -> bool {
        let mut g = self.inner();
        if !unclaimed() {
            return false;
        }
        if matches!(g.warmth, Warmth::Starting) || g.run != run {
            g.adopted = true;
            drop(g);
            // The idle deadline is taken again.
            (self.wake)();
            return false;
        }
        self.cool(g);
        true
    }

    fn cool(&self, mut g: MutexGuard<'_, Inner>) {
        if g.turns == 0 {
            // Whatever was adopted went with it.
            g.adopted = false;
        }
        if matches!(g.warmth, Warmth::Ready { .. }) && g.turns == 0 {
            g.warmth = Warmth::Cold;
            g.prepared = None;
            g.last_used = (self.clock)();
            g.changed = true;
            drop(g);
            (self.wake)();
        }
    }

    /// A turn on the model ended: idle counts from now.
    pub fn turn_ended(&self) {
        self.turn_ended_for(None);
    }

    /// [`Warm::turn_ended`] for a conversation of `role` (G2a).
    pub fn turn_ended_for(&self, role: Option<&str>) {
        let key = self.spec.resolve_role(role).unwrap_or_default();
        let mut g = self.inner();
        g.turns = g.turns.saturating_sub(1);
        if let Some(n) = g.role_turns.get_mut(&key) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                g.role_turns.remove(&key);
            }
        }
        self.touch(&mut g);
        Warm::busy_over(&mut g);
        self.publish_busy(g);
        (self.wake)();
    }

    /// Whether the idle timer counts: the model is ready, or a server the hub started is up,
    /// with nothing holding it and no spindown running.
    fn counting(g: &Inner) -> bool {
        let up = match g.warmth {
            Warmth::Ready { .. } => true,
            // (G2a) Refused for the other model working: that model is up and spins down as usual.
            Warmth::Failed(NotPrepared::Refused(Failure::OtherModelBusy { .. })) => true,
            Warmth::Cold | Warmth::Failed(_) | Warmth::Reserved | Warmth::Gaming => {
                g.ours || g.adopted
            }
            Warmth::Starting => false,
        };
        up && Warm::free(g) && !g.idling
    }

    /// When idle ends, if it is counting: `idle_s` after the last input, with nothing holding
    /// it, while the model is ready or a server the hub started is up.
    pub fn deadline(&self) -> Option<Instant> {
        let g = self.inner();
        let idle = Warm::counting(&g).then(|| g.last_used + LocalSpec::secs(self.idle_s()));
        // (SD3) The long-wake words' one deadline, folded into the same alarm.
        let long = g
            .wake_since
            .filter(|_| !g.long)
            .map(|since| since + LONG_WAKE);
        [idle, long].into_iter().flatten().min()
    }

    /// The loop woke (a line, a wake or its deadline): when idle has ended, the spindown begins
    /// on a thread of its own: the model loaded here is unloaded and, if the hub started the
    /// server and no model is loaded, the hub is asked to stop it. True when it began.
    pub fn tick(&self) -> bool {
        let now = (self.clock)();
        let gen = {
            let mut g = self.inner();
            // (SD3) A wake past its long time says so, once.
            if let Some(since) = g.wake_since {
                if !g.long && now >= since + LONG_WAKE {
                    g.long = true;
                    g.long_new = true;
                    g.changed = true;
                }
            }
            // Decided and marked under one lock: a Send cannot slip in between.
            let due = Warm::counting(&g) && now >= g.last_used + LocalSpec::secs(self.idle_s());
            if !due {
                return false;
            }
            g.idling = true;
            g.spin_count += 1;
            g.spin = Some(g.spin_count);
            g.spin_count
        };
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("workbench-idle".into())
            .spawn(move || me.spin_down(gen));
        if spawned.is_err() {
            let mut g = self.inner();
            g.idling = false;
            g.spin = None;
        }
        true
    }

    /// The spindown, on its own thread.
    fn spin_down(&self, gen: u64) {
        let m = &*self.machine;
        let mut route = locked(&self.route);
        // Phase 1's decision, under the route's lock and the instant before the unload: nothing
        // that began since the timer fired (a Send, a hold, a page) is unloaded under.
        let go = {
            let mut g = self.inner();
            let go = g.spin == Some(gen) && Warm::free(&g);
            g.spin = None;
            if go {
                g.adopted = false;
                if matches!(g.warmth, Warmth::Ready { .. } | Warmth::Failed(_)) {
                    g.warmth = Warmth::Cold;
                    g.changed = true;
                }
                g.prepared = None;
            } else {
                // Cancelled: the model stays, ready, and the timer counts again from the input.
                g.idling = false;
            }
            go
        };
        if !go {
            drop(route);
            (self.wake)();
            return;
        }
        route.release(m);
        drop(route);
        // Phase 2: the server, only when it is the hub's and nothing at all is loaded. The GPU
        // lock is held across the read and the decision, so another loader's load can't land
        // between them.
        let wants_server = self.inner().ours;
        let held = wants_server
            .then(|| {
                m.lock(
                    "Workbench: stop its server",
                    LocalSpec::secs(self.spec.unload_lock_wait_s),
                    &mut || {},
                )
            })
            .flatten();
        let none_loaded = held.is_some().then(|| {
            m.list(LocalSpec::secs(self.spec.check_s))
                .map(|b| listed(&self.spec.list, &b).iter().all(|l| !l.loaded))
        });
        let mut g = self.inner();
        g.idling = false;
        // Nothing begun meanwhile (a Send, a Retry, a hold: the warm-up is not cold).
        let quiet = Warm::quiet(&g);
        match none_loaded {
            _ if !wants_server => {}
            Some(Some(true)) if g.ours && quiet => {
                g.asks.push(Ask::Stop);
                g.ours = false;
            }
            Some(None) => {
                // Nothing answers: the server is down, whoever stopped it.
                g.ours = false;
            }
            // Another job's model is loaded on the hub's server, or the lock wasn't had: looked
            // at again one idle time later (one read per idle time, only while the hub's
            // server is up and in use).
            _ if g.ours && quiet => self.touch(&mut g),
            _ => {}
        }
        drop(g);
        drop(held);
        (self.wake)();
    }

    /// Takes over what a Workbench that is gone left loaded (SD2), once at start, on a thread of
    /// the caller's (it reads the server's list once, under the route's lock). What it takes joins
    /// `ours`, the timer counts for it from now, and it spins down on the ordinary idle time. The
    /// gaming flag, the reservation fact and Thicket's file are read live after the take-over:
    /// while any is on, and no turn runs, it is unloaded now by the reservation's own path
    /// ([`LocalRoute::on_reserved`]); a later turn on the hub's `hub.gaming` reaches it through
    /// the service's `on_reserved` and [`Warm::on_gaming`], like a load of ours. It never loads.
    /// When the record had entries and the server answers, the hub is asked once about the server
    /// (`local.service.start` runs nothing for one that is up and says whether it is the hub's),
    /// unless gaming or the reservation holds. Returns how many loads it took over.
    pub fn adopt(&self) -> usize {
        let m = &*self.machine;
        let mut route = locked(&self.route);
        let got = route.adopt(m);
        let mut g = self.inner();
        // The take-over is read: what it found is known, so the page may say asleep or awake.
        g.adopting = false;
        g.changed = true;
        let held = g.gaming || g.reserved || m.gaming() || m.reserved_file();
        if got.server_up && g.gaming_wait {
            // The first read of the Gaming mode fact is still out: ask when it is answered.
            g.start_after_gaming = true;
        } else if got.server_up && !held {
            g.asks.push(Ask::Start);
        }
        if got.taken > 0 {
            g.adopted = true;
            // Taking over counts as input: one idle time from now.
            self.touch(&mut g);
        }
        let unload = got.taken > 0 && held && g.turns == 0;
        if unload {
            g.adopted = false;
        }
        drop(g);
        if unload {
            route.on_reserved(m, false);
        }
        drop(route);
        (self.wake)();
        got.taken
    }

    /// (W3-3) What the route knows of a failed Long load for `p`'s model ([`LocalRoute::long_failed_short`]).
    pub fn long_failed_short(&self, p: &Prepared) -> Option<super::Short> {
        locked(&self.route).long_failed_short(p)
    }

    /// A Send on an engine that still runs (SD1): checks that its model is still loaded and
    /// loads it again, with the same name and context, when it isn't. The caller has counted a
    /// turn ([`Warm::turn_began`]) so no spindown runs meanwhile. [`Reload::Restart`] says to
    /// close the idle engine and start as usual; a refusal carries gaming's or the
    /// reservation's words, and a load that finished after either began is unloaded.
    pub fn reload(
        &self,
        p: &Prepared,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(super::Step),
    ) -> Reload {
        self.reload_with(p, stop, on_step, None)
    }

    /// [`Warm::reload`] with the upgrade of a message (W3-3): `upgrade` is the conversation's id
    /// and Memory, for a conversation whose start was shorter than it asks. Before the model is
    /// looked for, one read of the free memory says whether the larger size fits now
    /// ([`LocalRoute::upgrade`]); if so our smaller load is swapped for it and the answer is
    /// [`Reload::Restart`]: the idle engine is closed and the ordinary start finds the larger
    /// load there. Anything else leaves the load as it is and goes on as [`Warm::reload`] does.
    /// The caller has counted its own turn; nothing else may hold the model. A panic ends as the
    /// caller's refusal with the wake over (`reload_over`), and the turn is the caller's to end.
    pub fn reload_with(
        &self,
        p: &Prepared,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(super::Step),
        upgrade: Option<(&str, Memory)>,
    ) -> Reload {
        self.reload_for(p, stop, on_step, upgrade, None)
    }

    /// [`Warm::reload_with`] for conversation `who` (G2a): its model may be gone while a model of
    /// ours that serves another role was loaded since (the idle engine's model was let go, then
    /// the other role woke). The reload never loads beside it: it swaps it (the other idle
    /// engines are closed, `who`'s kept) unless a conversation of the other role is working, then
    /// the answer is a refusal with [`Failure::OtherModelBusy`] and nothing runs.
    pub fn reload_for(
        &self,
        p: &Prepared,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(super::Step),
        upgrade: Option<(&str, Memory)>,
        who: Option<&str>,
    ) -> Reload {
        let (fact, may_wake) = {
            let g = self.inner();
            (
                g.reserved,
                // A swap is a wake too: the model is unloaded and loaded again, the slowest
                // wake there is, so it reads as waking from its first step.
                (matches!(g.warmth, Warmth::Cold | Warmth::Failed(_))
                    || (upgrade.is_some() && matches!(g.warmth, Warmth::Ready { .. })))
                    && !g.gaming
                    && !g.reserved,
            )
        };
        // (SD3) A Send on a model that is gone wakes it. That is known only when the check finds
        // the model gone and a load follows: its first step (the wait for the graphics card or
        // the load itself) begins the wake, so a model that is still there never reads as waking.
        let mut began = false;
        let mut stepped = |step: super::Step| {
            if may_wake && !began {
                began = true;
                {
                    let mut g = self.inner();
                    self.wake_began(&mut g);
                    g.changed = true;
                }
                (self.wake)();
            }
            on_step(step);
        };
        let mut route = locked(&self.route);
        if let Some((who, memory)) = upgrade {
            // This conversation's own turn is counted; any other turn or start holds the model.
            let busy = || self.busy(1, 0);
            let close = || self.close_idle(who);
            let sw = Swap {
                busy: &busy,
                close_idle: &close,
            };
            match route.upgrade(&*self.machine, fact, stop, p, memory, &sw, &mut stepped) {
                Upgrade::No => {}
                Upgrade::Done(np) => {
                    // The load finished: Gaming mode or the reservation may have begun while it
                    // ran. This turn is counted, so the warm-up's own unload would skip it:
                    // unload it here, as the ordinary reload does.
                    let late = {
                        let g = self.inner();
                        match self.held(&g) {
                            Some(Warmth::Gaming) => Some(Failure::Gaming),
                            Some(_) => Some(Failure::GpuReserved {
                                during_reply: false,
                            }),
                            None => None,
                        }
                    };
                    if let Some(f) = late {
                        route.release_one(&*self.machine, &np.api_id);
                        drop(route);
                        // The warm-up is not ready on a model that is gone (the swap unloaded
                        // the old one, this just unloaded the new): it says what holds it.
                        self.settle(Err(NotPrepared::Refused(f.clone())));
                        self.reload_over();
                        return Reload::Refused(NotPrepared::Refused(f));
                    }
                    drop(route);
                    // What is loaded is the warm-up's state now.
                    self.settle(Ok(*np));
                    self.reload_over();
                    return Reload::Restart;
                }
                Upgrade::Refused(why) => {
                    drop(route);
                    self.reload_over();
                    (self.wake)();
                    return Reload::Refused(why);
                }
            }
        }
        let wanted = self
            .spec
            .role_of_model(&p.model)
            .map(|r| r.id.clone())
            .or_else(|| self.spec.resolve_role(None))
            .unwrap_or_default();
        let busy_other = || self.busy_other(&wanted);
        let close = || self.close_idle(who.unwrap_or(""));
        let across = Swap {
            busy: &busy_other,
            close_idle: &close,
        };
        let got = route.reload_across(&*self.machine, fact, stop, p, &mut stepped, Some(&across));
        if got == Reload::Reloaded {
            // The load finished: gaming or the reservation may have begun while it ran.
            let late = {
                let g = self.inner();
                match self.held(&g) {
                    Some(Warmth::Gaming) => Some(Failure::Gaming),
                    Some(_) => Some(Failure::GpuReserved {
                        during_reply: false,
                    }),
                    None => None,
                }
            };
            if let Some(f) = late {
                route.release_one(&*self.machine, &p.api_id);
                drop(route);
                // The wake ends here too: nothing is waking for a Send that was refused.
                self.reload_over();
                (self.wake)();
                return Reload::Refused(NotPrepared::Refused(f));
            }
        }
        drop(route);
        self.reload_over();
        if matches!(got, Reload::Present | Reload::Reloaded) {
            self.ready_again(p);
        } else {
            (self.wake)();
        }
        got
    }

    /// (SD3) A Send's reload ended, whatever came of it (the check ran, was refused, or panicked):
    /// its wake, with the long words and their deadline, is over.
    pub fn reload_over(&self) {
        let mut g = self.inner();
        if !matches!(g.warmth, Warmth::Starting) && (g.wake_since.is_some() || g.long) {
            Warm::wake_ended(&mut g);
            g.changed = true;
        }
    }

    /// The model of a running engine is loaded (again): the status says ready and the timer
    /// counts, as after a warm-up.
    fn ready_again(&self, p: &Prepared) {
        let mut g = self.inner();
        if matches!(g.warmth, Warmth::Cold | Warmth::Failed(_)) {
            g.warmth = Warmth::Ready {
                model: p.model.clone(),
            };
            g.prepared = Some(p.clone());
            g.changed = true;
            self.touch(&mut g);
            drop(g);
            (self.wake)();
        }
    }
}

/// What wakes the app's loop.
pub enum Fed {
    /// A line from the hub.
    Line(Vec<u8>),
    /// A worker's news: the loop sends asks and draws the status line.
    Wake,
    /// The hub's pipe closed.
    Closed,
}

/// The one deadline the loop sleeps until (the idle end). One-shot: it is cleared when it
/// rings, and set again after each turn of the loop.
#[derive(Clone, Default)]
pub struct Alarm(Arc<Mutex<Option<Instant>>>);

impl Alarm {
    pub fn set(&self, at: Option<Instant>) {
        *locked(&self.0) = at;
    }

    pub fn get(&self) -> Option<Instant> {
        *locked(&self.0)
    }
}

/// The app's reader: the hub's lines, a worker's wake (an empty line, which the loop skips
/// before it flushes), and the alarm (an empty line at its time). It blocks in between.
pub struct Feed {
    rx: Receiver<Fed>,
    buf: Vec<u8>,
    pos: usize,
    alarm: Alarm,
    done: bool,
}

/// A [`Feed`] over the hub's pipe: one thread reads it line by line (at most `max` bytes a
/// line, as the session does), blocking. Also gives the wake and the alarm.
pub fn feed<R: Read + Send + 'static>(pipe: R, max: usize) -> (Feed, Wake, Alarm) {
    let (tx, rx) = mpsc::channel::<Fed>();
    let lines = tx.clone();
    let _ = std::thread::Builder::new()
        .name("workbench-pipe".into())
        .spawn(move || {
            let mut r = BufReader::new(pipe);
            loop {
                let mut line = Vec::new();
                match (&mut r).take(max as u64 + 2).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => {
                        let _ = lines.send(Fed::Closed);
                        break;
                    }
                    Ok(_) => {
                        if lines.send(Fed::Line(line)).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    let (feed, wake, alarm) = Feed::new(rx, tx);
    (feed, wake, alarm)
}

impl Feed {
    /// A feed over a channel; `tx` makes the wake.
    pub fn new(rx: Receiver<Fed>, tx: Sender<Fed>) -> (Feed, Wake, Alarm) {
        let alarm = Alarm::default();
        let tx = Mutex::new(tx);
        let wake: Wake = Arc::new(move || {
            let _ = locked(&tx).send(Fed::Wake);
        });
        (
            Feed {
                rx,
                buf: Vec::new(),
                pos: 0,
                alarm: alarm.clone(),
                done: false,
            },
            wake,
            alarm,
        )
    }

    fn next(&mut self) -> Fed {
        match self.alarm.get() {
            Some(at) => {
                let wait = at.saturating_duration_since(Instant::now());
                match self.rx.recv_timeout(wait) {
                    Ok(f) => f,
                    Err(RecvTimeoutError::Timeout) => {
                        self.alarm.set(None);
                        Fed::Wake
                    }
                    Err(RecvTimeoutError::Disconnected) => Fed::Closed,
                }
            }
            None => self.rx.recv().unwrap_or(Fed::Closed),
        }
    }
}

impl Read for Feed {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = {
            let b = self.fill_buf()?;
            let n = b.len().min(out.len());
            out[..n].copy_from_slice(&b[..n]);
            n
        };
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Feed {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos >= self.buf.len() && !self.done {
            self.pos = 0;
            self.buf = match self.next() {
                Fed::Line(b) => b,
                Fed::Wake => b"\n".to_vec(),
                Fed::Closed => {
                    self.done = true;
                    Vec::new()
                }
            };
        }
        Ok(&self.buf[self.pos..])
    }

    fn consume(&mut self, n: usize) {
        self.pos = (self.pos + n).min(self.buf.len());
    }
}
