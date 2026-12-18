// SPDX-License-Identifier: MIT
//! The routing logic, with no I/O (§8.1 to §8.8).

use foxglove_plugin::wipe::WipeString;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use hideout_contract::capability::{
    check_grantable, has_switch, Capability, Holder, SecretsAccess,
};
use hideout_contract::panel::{self, Register, LIMITS};
use hideout_contract::permission::key_matches;
use hideout_contract::{Version, HUB_VERSION};
use hideout_registry::keyboard::GRANT_AREAS;
use hideout_registry::{NoAddition, Own, Registry};
use serde_json::{json, Map, Value};

use crate::channels::{Consumer, Handed, HandedOut};
use crate::checks::HUB_OWNED;
use crate::checks::LEGACY_FOXGLOVE_ID;
use crate::checks::{
    adopted_area_ok, covers, legacy_foxglove_ok, may_call, needed_capability, never_name, overlap,
    still_holds, watches_app, Caps, ADOPTED_AREAS, FIRST_PARTY_AREAS,
};

/// Calls one connection may have waiting for a provider to start (§4.6); more answer error 3.
pub const MAX_QUEUED_PER_CALLER: usize = 64;
/// Calls one caller (module or tool) may have forwarded to a live provider and unanswered at a
/// time (#1156 M2): beyond it the call is answered BUSY (error 3, contract §8.1 "busy"; the
/// #1133 bound for the activation queue, applied to live routes). A slow handler (a 5-10 s
/// window or device wait) then holds at most this many of one caller's calls, not 100.
pub const MAX_INFLIGHT_PER_CALLER: usize = 4;
/// Calls all callers together may have unanswered at one provider (#1156 review): below the
/// provider's own queue (hub_link's 16) so one caller's slow calls cannot fill it and starve the
/// rest, and so a queue that is full never needs the provider to answer BUSY itself.
pub const MAX_INFLIGHT_PER_PROVIDER: usize = 12;

/// A call with no answer fails after this long on the caller's side (§8.1, error 4).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// The most one message may be (§8.1).
pub const MAX_MESSAGE: usize = 256 * 1024;

/// `lease.closed` notices the router keeps for a provider that has no ready connection, sent
/// at its next `module.ready` (§8.5, v1.14): the `restart` of every lease that was live when its
/// last connection ended, and any close that came while it was starting. Past it the oldest go.
pub const MAX_RESTART_CLOSES: usize = 1024;

/// Live leases one caller (module or tool, by caller key) may hold at one provider (§8.5, v1.15,
/// #1120): the provider can't tell routed callers apart, so without it one caller could take
/// every lease the provider has room for. A result over it answers error 8 `lease.limit`.
pub const MAX_LEASES_PER_CALLER: usize = hideout_contract::lease::MAX_PER_CALLER;

/// The consumer name of the hub's own panel host in `channel.create` (§5.4).
pub const HOST_CONSUMER: &str = "hub.panel-host";

/// Methods whose name tells a user nothing, so an app's refusal says what it wanted to do.
const METHOD_WORDS: &[(&str, &str)] = &[("lighting.lease", "take over lighting")];

mod activation;
pub use activation::Triggers;

mod apps;
mod asked;
pub use asked::Asked;
mod events;
mod facts;
mod hub_queue;
mod leases;
mod module_log;
pub use hub_queue::{MAX_HUB_QUEUED, NOT_STARTED};
mod services;
pub use services::{all_methods as host_methods, NetLost, ServiceCall, ServiceError};

/// What a caller reads when the method exists but its module has not been allowed it (#1238).
const NOT_ALLOWED_YET: &str = "Not allowed in Hideout yet. The user can allow it there.";

/// At most this many (module, method) pairs are remembered for the once-per-run log line: a
/// declared wildcard (`method:x.*`) lets a caller mint names, so the set must not grow with them.
const MAX_ASKED_UNGRANTED: usize = 256;

mod code {
    pub const PARSE: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const DISCONNECTED: i64 = 2;
    pub const BACKEND: i64 = 6;
    pub const TIMEOUT: i64 = 4;
    pub const BUSY: i64 = 3;
    pub const DENIED: i64 = 5;
    pub const VERSION: i64 = 7;
    pub const RATE_LIMITED: i64 = 8;
}

pub type ConnId = u64;

/// How a connection reached the router.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The router pipe or its alias: a module with its launch token, or an outside tool.
    Pipe,
    /// A legacy stdio plugin the hub started and bridges (§8.2): its identity is known.
    Bridged(String),
}

/// What the router asks its driver to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// Write one message to a connection.
    Send(ConnId, Value),
    /// Close a connection (after any `Send` before it).
    Close(ConnId),
    /// Start this module: an activation event for it (§4.6): a call arrived and its activation
    /// has `call`, or (v1.10) one of its panels was shown (`open`) or a fact it waits for
    /// (`fact:`, `app:`, `device:`) became true. Sent only while it isn't connected.
    Activate(String),
    /// A module's connection ended (the supervisor decides what that means).
    ModuleGone(String),
    /// `module.idle` from a module (§7.6).
    Idle(String),
    /// `module.ready` from a module (§7.5): the supervisor marks it running.
    Ready(String),
    /// A module's `initialize` had a good token but failed the launch check (pid or exe hash,
    /// §7.5, §8.2 v1.3): refused with error 5; the supervisor shows `install-failed`.
    Refused(String),
    /// Right after [`Out::Refused`] for an adopted module whose `initialize` said another
    /// version than its registration (`trust.mismatch`): the supervisor words it ("<Name> is
    /// version X but was registered as Y"). `said` is `None` when it named none.
    VersionMismatch {
        module: String,
        said: Option<String>,
        registered: String,
    },
    /// A module's channel broke the wire rules (a frame over 256 KiB, §8.1): one crash toward
    /// the crash bar (§7.7). Also counted in [`Router::module_faults`].
    ModuleFault(String),
    /// `hub.notify` from a module, already permission-checked.
    Notify { module: String, params: Value },
    /// One line for the hub's log (the router has no logger of its own to call from a test):
    /// the hub writes it at info level. Only the gaming change log uses it so far.
    Log(String),
    /// `hub.show` (v1.19) from a verified same-user peer: the shell brings this page to the
    /// front. The id is a module the hub knows, or the hub's Apps page (`HUB_APPS_PAGE`, and no
    /// other hub page).
    Show { module: String },
    /// Accepted panels from `ui.register`, for the panel host (§5.1), with the instance that
    /// registered them.
    Panels {
        module: String,
        instance: String,
        panels: Value,
    },
    /// A fact the hub watches changed (`null`: removed), for the panel host: module states,
    /// `when` facts and bindings (§4.6, §5.2). See [`Router::watch_facts`].
    Fact { key: String, value: Value },
    /// A program outside Hideout is waiting for the user (S1, section 6.4): the Apps page
    /// shows a line about it. A wake-up only; the list is [`Router::tool_asks`].
    ToolAsk,
    /// The user allowed a program file something that is kept: the hub stores it
    /// (`tools.json`), bound to the file's path and hash. `granted` holds permission strings.
    ToolRemembered {
        image_path: String,
        image_sha256: String,
        granted: Vec<String>,
    },
    /// A program file's bytes changed: what was kept for the old bytes is void, and the hub
    /// drops its record for this path.
    ToolVoided(String),
    /// `ui.patch` from a module, for the panel host (§5.3).
    Patch { module: String, params: Value },
    /// `ui.badge` from a module (v1.3, §5.9), for the panel host: its tab's badge.
    Badge { module: String, params: Value },
    /// `ui.children` from a module (v1.33, §5.10), for the panel host: the list under a page.
    Children { module: String, params: Value },
    /// `ui.child.set` from a module (v1.33, §5.10), for the panel host: a child page's tree.
    ChildSet { module: String, params: Value },
    /// `ui.child.gone` from a module (v1.38, §5.10), for the panel host: a child's thing is gone.
    ChildGone { module: String, params: Value },
    /// An Allow gave this app permissions it didn't have: the panel host asks again for the
    /// previews that were not allowed.
    Widened(String),
    /// The answer to [`Router::open_host_channel`]: `Ok({pipe, nonce})` or the error, with
    /// `data.not_allowed` true when the app isn't allowed to offer the channel.
    HostChannel {
        module: String,
        channel: String,
        result: Result<Value, Value>,
    },
    /// `ui.asset.put` from a module (§5.3), for the panel host, which answers it with
    /// [`Router::host_answer`] and the same `call`; the answer goes back to the module.
    AssetPut {
        module: String,
        call: u64,
        params: Value,
    },
    /// Secrets saved for this app may have moved or changed, other than through the hub's
    /// form: the panel host asks again which are saved.
    SecretsStale(String),
    /// Whether this app is served its saved secrets: with the answer to
    /// [`Router::secrets_status`], and again when that changes. The settings form says so, or
    /// stops saying so (#1534).
    SecretsAccess {
        module: String,
        access: SecretsAccess,
    },
    /// A host-service call (§8.10, §8.11, v1.12), already checked, for the hub's services: they
    /// answer it with [`Router::service_answer`].
    Service(ServiceCall),
    /// A connection ended (v1.12): the hub's services end what it held (its network streams).
    /// Sent only while the hub serves a host service.
    ServiceGone(ConnId),
    /// A connection holds less than it did (v1.27): the hub's services end what it may no
    /// longer hold (its network streams, [`Router::net_lost`]). Sent only while the hub serves
    /// a host service.
    ServiceNarrowed(ConnId),
    /// The answer to [`Router::call_module`].
    HubResult {
        tag: u64,
        result: Result<Value, Value>,
    },
}

/// The supervisor's launch check at `initialize` (§7.5, §8.2 v1.3): given the module id and the
/// connecting process's id (when the transport knows it), whether this is the process the
/// supervisor started or took back. `Err` carries the reason for the log.
pub type LaunchCheck = Box<dyn FnMut(&str, Option<u32>) -> Result<(), String> + Send>;

/// Right after a passed [`LaunchCheck`]: the canonical path and SHA-256 of the program image the
/// supervisor just verified for this module and process (#1155-B). `None` = unknown, which never
/// matches a grant (fail closed).
pub type IdentityLookup = Box<dyn FnMut(&str, Option<u32>) -> Option<(String, String)> + Send>;

/// Approves an outside tool's asks once per tool (§6.4): given the tool's name and what it asks
/// for (never-list items already left out), returns what the user approved.
pub type Approver = Box<dyn FnMut(&str, &[Capability]) -> Vec<Capability> + Send>;

/// One module the router knows: from the registry (grants, catalog entry) and its manifest.
#[derive(Clone, Debug)]
pub struct ModuleEntry {
    pub id: String,
    /// The module's display name, for "Waiting for <name>".
    pub name: String,
    pub holder: Holder,
    /// The inventory's `granted` (§6.4).
    pub granted: Vec<String>,
    /// The method patterns its own catalog entry lets it provide (§6.3); `None` = no catalog
    /// applies (adopted, sideload, lab): the grant alone decides. A catalog app without its
    /// entry gets an empty list.
    pub catalog_provide: Option<Vec<String>>,
    /// Channels its catalog entry offers, with the risk class (§6.2).
    pub channel_risk: BTreeMap<String, String>,
    /// `activation.on` contains `call` (§4.6).
    pub activate_on_call: bool,
    /// Panel ids declared in `[[ui.panels]]`; `None` = not checked.
    pub panels: Option<Vec<String>>,
    pub settings_dir: String,
    pub data_dir: String,
    /// An `adopted` module's registered version (§7.4): `initialize`'s `version` must equal it,
    /// else the instance is refused with `trust.mismatch`. `None` for every other kind.
    pub registered_version: Option<String>,
}

impl ModuleEntry {
    /// The entry for an installed module, from the registry: its grants, holder and catalog
    /// entry. Name and directories default to the id and the module's folders.
    pub fn from_registry(reg: &Registry, id: &str) -> Option<ModuleEntry> {
        let m = reg.inventory.modules.get(id)?;
        // Only the entry that vouches for this installed copy counts (§6.2). `None` provide
        // means "the grant alone decides", so a catalog app without its entry gets an empty
        // list, never `None`.
        let (entry, catalog_provide) = match reg.own_entry(id) {
            Own::NoCatalog => (None, None),
            Own::Vouched(e) => (Some(e), Some(e.provide.clone())),
            Own::Missing { .. } => (None, Some(Vec::new())),
        };
        let dir = reg.module_dir(id, &m.version);
        // The classes of its channels, from the same lookup the permission dialog uses (§6.2).
        let channel_risk = entry
            .into_iter()
            .flat_map(|e| e.channels.keys())
            .map(|k| (k.clone(), reg.channel_shown(id, k).0.word().to_string()))
            .collect();
        Some(ModuleEntry {
            id: id.into(),
            name: id.into(),
            holder: m.holder(),
            granted: m.granted.clone(),
            catalog_provide,
            channel_risk,
            activate_on_call: false,
            panels: None,
            settings_dir: dir.join("settings").display().to_string(),
            data_dir: dir.join(hideout_registry::DATA_DIR).display().to_string(),
            registered_version: (m.source == hideout_registry::inventory::ADOPTED)
                .then(|| m.version.clone()),
        })
    }
}

/// Router-wide settings.
pub struct Settings {
    /// `initialize`'s `app` for tools.
    pub app: String,
    pub safe_mode: bool,
    pub call_timeout: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            app: "hideout".into(),
            safe_mode: false,
            call_timeout: CALL_TIMEOUT,
        }
    }
}

/// A random secret (launch tokens, channel nonces): 128 bits from two OS-seeded SipHash keys
/// over a counter and the clock.
pub fn fresh_secret() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let a = RandomState::new().hash_one((n, t));
    let b = RandomState::new().hash_one((t, n, a));
    format!("{a:016x}{b:016x}")
}

/// Told when the hub's list of apps no longer holds the app that asks for a saved secret.
const SECRETS_NOT_LISTED: &str = "This app is no longer in Hideout's list of apps, so no saved \
    secret was read or changed. Add the app again, then enter its secrets again.";

/// Told to a connected app that asks for a saved secret when the list of apps does not hold the
/// addition it held when that app connected, or didn't say which it held. It names quitting
/// Hideout, since the user may find no Turn off for such an app (#1561).
pub const SECRETS_OLDER_CONNECTION: &str = "Hideout can't tell that this is the app added now, so \
    no saved secret was read or changed. Choose Quit Hideout in the tray menu, then open Hideout \
    again.";

/// Told when the list of apps can't be read, so the hub can't tell which saved secrets are an
/// app's.
fn secrets_list_not_read(folder: &std::path::Path) -> String {
    format!(
        "Hideout couldn't read its list of apps, so no saved secret was read or changed. {}",
        start_new_list(folder)
    )
}

/// What to do when the list of apps can't be read. A newer hub's list may only need the newer
/// hub. A missing `inventory.json` is an empty list, so the last step always ends it, at the
/// cost it names. `folder` is the hub's.
pub fn start_new_list(folder: &std::path::Path) -> String {
    format!(
        "Try again, or install the latest Hideout. If it still happens, you can start a new \
         list, but you'll lose what the old one held: you'll have to add every app again, allow \
         what it asks for and enter its secrets again, and Hideout will forget which versions it \
         has already seen, so it could accept an older one again. To start a new list, choose \
         Quit Hideout in the tray menu. Then move inventory.json out of {}. Then open Hideout and \
         add your apps.",
        folder.display()
    )
}

/// The refusal the hub's secrets form is answered with: `reason` is what the user reads.
fn form_refusal(reason: String) -> Value {
    json!({"code": code::INVALID_PARAMS, "message": "invalid params",
        "data": {"reason": reason}})
}

/// The question [`Router::secrets_before`] hands out; the answer is the names it found.
pub type EarlierNames = Box<dyn FnOnce() -> Vec<String> + Send>;

#[derive(Clone, Debug, PartialEq)]
enum Who {
    /// Before `initialize`.
    New,
    Module {
        id: String,
        ready: bool,
        v1: bool,
    },
    Tool {
        name: String,
        holder: Holder,
        v1: bool,
    },
}

struct Conn {
    origin: Origin,
    who: Who,
    caps: Caps,
    /// The peer's process id, when the transport knows it (the router pipe, a bridged child).
    pid: Option<u32>,
    /// The peer's AppContainer SID, when it runs in one (§7.7): what a channel's pipe lets in
    /// (v1.10, #1092).
    app_container: Option<String>,
    /// The program behind the peer, read from the handle opened at connect (S1); `None` is the
    /// valid unknown state.
    identity: Option<crate::ToolId>,
    /// What an outside tool asked for at `initialize` (grantable items only): the most a later
    /// Allow can add to this connection.
    tool_asked: Vec<Capability>,
    /// The user pressed Forget for this program while the connection was open and it lost
    /// something: its refusals say so, until it is allowed again.
    forgotten: bool,
    /// For an app's connection, the addition the list of apps held when it connected
    /// (`initialize`); `None` when that couldn't be told. Its secret calls are served only
    /// while the list still holds that one.
    addition: Option<Option<String>>,
    /// A connection of an app whose version was revoked ([`Router::revoke`]), whether it was
    /// made before or after: no channel is handed out to it or from it. Never unset.
    revoked: bool,
    /// A connection of a held instance that a start of the app left behind
    /// ([`Router::revocation_ends_at_start`]): refused channels like the hold itself.
    held: bool,
}

/// Whether `c` is a connection of the app `module`. A bridged one is its app's before
/// `initialize`.
fn is_of(c: &Conn, module: &str) -> bool {
    matches!(&c.who, Who::Module { id, .. } if id == module)
        || matches!(&c.origin, Origin::Bridged(id) if id == module)
}

/// Who waits for an answer.
#[derive(Clone, Debug)]
enum Waiter {
    Caller(ConnId, Value),
    /// A `channel.open` caller: answered `{pipe, nonce}`.
    Channel {
        caller: ConnId,
        id: Value,
        nonce: String,
        /// What it asked to open: checked again when the provider answers.
        module: String,
        channel: String,
    },
    Host {
        module: String,
        channel: String,
        nonce: String,
    },
    Hub(u64),
    /// The caller disconnected, but the provider still holds the call: a tombstone that keeps
    /// counting against the in-flight caps until the provider answers or the deadline passes,
    /// so a reconnect buys no fresh room (#1156 review). Nobody is told anything.
    Gone,
}

struct Pending {
    waiter: Waiter,
    deadline: Instant,
    /// The caller key this call counts against in the in-flight caps (a routed or held call);
    /// `None` for calls the caps do not cover.
    slot: Option<String>,
    /// The method this call asked for (a lease it returns belongs to that method's area).
    method: String,
    /// The permissions the caller needed for it: those of the call itself, and of the lease its
    /// params name. A lease in the result reaches only a caller that still holds them (§8.5).
    needs: Vec<Capability>,
}

/// A call waiting for its provider to start (activation by `call`).
struct Queued {
    module: String,
    caller: ConnId,
    id: Value,
    method: String,
    params: Value,
    deadline: Instant,
}

struct Route {
    pattern: String,
    module: String,
}

/// Whether `r` is a legacy module's route, which gives way to another module `to` that may
/// provide the method (P9, #1143: the feature hand-off).
fn legacy_gives_way(r: &Route, to: &str) -> bool {
    to != LEGACY_FOXGLOVE_ID && r.module == LEGACY_FOXGLOVE_ID
}

/// A module's call the hub's panel host answers (`ui.asset.put`, §5.3).
struct HostCall {
    caller: ConnId,
    id: Value,
    deadline: Instant,
}

/// A lease a provider handed out (§8.5): who holds it.
struct Lease {
    holder: ConnId,
    /// The method whose result handed it out; the lease lives only while a route of its
    /// provider still covers it (#1155 L3b).
    method: String,
    /// The permissions the holder needed for the calls that handed it out, from their own
    /// params: it ends when the holder no longer holds one of them (§8.5).
    needs: Vec<Capability>,
}

/// The hub's own Apps page: `hub.show` takes it as well as a module id (it is the page that
/// turns apps on and holds their grants; the shell opens it like a module page).
const HUB_APPS_PAGE: &str = "hub.modules";

/// The least time between two `hub.show` calls that take effect (v1.19), hub-wide.
pub const HOLDERS_GAP: Duration = Duration::from_millis(100);

/// The most programs outside Hideout whose answer is held (S1); older answers are asked again.
pub const APPROVED_MAX: usize = 64;

/// The least time between two `lease.holders` calls of one module that change its lists (v1.21).
pub const SHOW_GAP: Duration = Duration::from_secs(2);

pub struct Router {
    settings: Settings,
    approve: Approver,
    /// What the user allowed an outside tool, by the program (image path and hash), never by
    /// the name it gives itself. Only for a known program that is no script runner (S1).
    approved: HashMap<crate::ToolId, Vec<Capability>>,
    /// The order programs were allowed, oldest first: the order `tools.json` drops them in.
    approved_order: Vec<crate::ToolId>,
    /// The channels handed out that the hub may still have to end (#1470, #1534).
    handed: HandedOut,
    /// Outside tools waiting for the user (S1): in memory, at most `QUEUE_MAX`.
    tool_queue: crate::tool_queue::ToolQueue,
    modules: BTreeMap<String, ModuleEntry>,
    tokens: HashMap<String, String>,
    conns: HashMap<ConnId, Conn>,
    next_conn: ConnId,
    /// Accepted method patterns, live once their module is ready.
    routes: Vec<Route>,
    /// Facts patterns each module registered (`facts:` provides).
    fact_owners: Vec<Route>,
    channels: BTreeMap<String, Vec<String>>,
    apis: BTreeMap<String, String>,
    facts: BTreeMap<String, Value>,
    subs: BTreeMap<u64, (ConnId, String)>,
    /// What `facts.demand` last told each owner: (module, owned pattern) -> had subscribers (§8.8, v1.20).
    demand_sent: HashMap<(String, String), bool>,
    /// The connection that registered the module's facts last: `facts.demand` goes there, not to
    /// whichever instance of an overlap swap the map yields first.
    demand_conn: HashMap<String, ConnId>,
    next_sub: u64,
    pending: HashMap<(ConnId, i64), Pending>,
    /// Counted calls per (provider, caller key) and per provider: the in-flight caps read these
    /// in O(1); only `add_pending` and `take_pending` touch them.
    slots: HashMap<(ConnId, String), usize>,
    provider_load: HashMap<ConnId, usize>,
    /// The latest clock the router was given, for the remaining deadline a forward carries.
    last_now: Instant,
    /// (v1.52) Each module's `module.log` lines in the current window.
    module_logs: HashMap<String, module_log::Budget>,
    /// (v1.52) All modules' `module.log` lines in the current window.
    module_logs_all: module_log::Budget,
    /// When `hub.show` last brought a page forward (v1.19): one every [`SHOW_GAP`], hub-wide.
    last_show: Option<Instant>,
    next_call: i64,
    queue: VecDeque<Queued>,
    faults: HashMap<String, u32>,
    /// Leases by (provider module, lease id) (§8.5).
    leases: HashMap<(String, String), Lease>,
    /// `lease.closed` notices (lease id, reason) waiting for a provider's next `module.ready`,
    /// per module (§8.5, v1.14): `restart` for the leases that were live when its last
    /// connection ended, and closes that came while no connection of it was ready. At most
    /// [`MAX_RESTART_CLOSES`] per module.
    restart_closes: HashMap<String, VecDeque<(String, String)>>,
    /// The providers whose `module.<id>.lease_holders` fact is set (§8.5, v1.17).
    holders_shown: std::collections::BTreeSet<String>,
    /// The caller names each provider reported for holds it keeps outside the hub
    /// (`lease.holders`, v1.21): module -> family -> cleaned names. Merged into the
    /// `lease_holders` fact; dropped with the module's connection. An empty list is a family
    /// the provider still owes a resume (`owed: true`, v1.23); it is kept as `[]`.
    local_holders: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// The connection that set each module's `local_holders` and when it last changed them: a
    /// closing connection takes its lists with it, and changes come at most one per
    /// [`HOLDERS_GAP`] (the tray rebuilds its menu on each).
    local_holders_by: BTreeMap<String, (ConnId, Instant)>,
    /// The supervisor's pid and exe-hash check (§7.5); `None` = tokens only (tests, lab).
    launch_check: Option<LaunchCheck>,
    /// The verified program image of each module connection (#1155-B), set at `initialize`.
    identity_lookup: Option<IdentityLookup>,
    identities: HashMap<ConnId, (String, String)>,
    /// The program image (path, SHA-256) the latest Allow of each module was bound to: a
    /// running connection takes a wider grant only when its verified image is that one.
    grant_image: HashMap<String, (String, String)>,
    /// The connections the last [`Router::sync_conn_caps`] widened.
    widened: Vec<ConnId>,
    /// The grant each connection was last held back from (its image is not the one the Allow
    /// is for): the log says so once per grant, not on every revalidation.
    held_back: HashMap<ConnId, Vec<String>>,
    /// The user's keyboard grant per module, pushed by the hub from `inventory.json` (#1155-B).
    keyboards: HashMap<String, hideout_registry::keyboard::KeyboardGrant>,
    /// The method patterns the legacy module asked for at `module.register`, kept while it is
    /// connected so that a grant that comes back (Turn on after Turn off) brings its routes back
    /// without Foxglove registering again (#1155-B). Since #1238 also kept for any registered
    /// adopted module, for the patterns only the user's missing `provide:` kept out: the user's
    /// Allow of an item an update added serves it without a restart. And, for any module, the
    /// routes a narrowed `provide:` dropped (#1534).
    wanted: HashMap<String, Vec<String>>,
    /// Each module's `[[actions]]` ids, when known: a button's `action` must name one
    /// (`ui.action`, spec v1.4).
    actions: HashMap<String, Vec<String>>,
    /// Each module's `[[launch]]` ids, as `actions`: a button's `launch` must name one
    /// (`ui.launch`, spec v1.29). The hub never starts anything from here.
    launches: HashMap<String, Vec<String>>,
    /// Each module's `[[local_service]]` (spec v1.39): the only services its
    /// `local.service.start` and `local.service.stop` may name.
    local_services: HashMap<String, Vec<hideout_contract::local_service::LocalService>>,
    /// Fact key prefixes the hub's panel host watches (`""` = every fact).
    hub_watch: Vec<String>,
    /// Each module's `[[settings]]` from its manifest, for the settings a v1 plugin keeps in
    /// the hub (§4.10: it asks with `settings.get` and hears `settings.changed`).
    settings_decl: HashMap<String, Vec<hideout_contract::module::ModuleSetting>>,
    /// Each module's `[[secrets]]` names: the only ones it may read or set.
    secrets_decl: HashMap<String, Vec<String>>,
    /// Each module's `provides = ["channel:<name>"]` names from its manifest (§4.5, §8.4): the
    /// declaration is the module's `channel.offer:<name>` for its own `<id>/<name>` (#1013).
    channels_decl: HashMap<String, Vec<String>>,
    /// Each module's `provides = ["method:<pattern>"]` from its manifest (§4.5): for an adopted
    /// module (no catalog entry) the only methods it may register (§6.3, #1118).
    methods_decl: HashMap<String, Vec<String>>,
    /// (module, method) pairs already logged as asked while the user's OK was missing (#1238):
    /// one log line per pair per run.
    asked_ungranted: HashSet<(String, String)>,
    /// What the panel host was last told, per app it asked about: whether the app is served its
    /// saved secrets (`None`: the router knew no grant to say it from).
    secrets_told: HashMap<String, Option<SecretsAccess>>,
    /// What the user's Allow granted a module this router has no entry for yet (an app adopted
    /// into the running hub whose inventory change the watch hasn't learnt, #1375). Held until
    /// [`Router::add_module`] gives the module its entry, so the Allow is never lost.
    /// Each with the tag of the module build it was given for (version and binding): it applies
    /// only to an entry the registry shows with the same tag, never to a re-added module.
    early_grants: HashMap<String, (String, Vec<String>)>,
    /// How many Allows the router has recorded, and the number of each module's last one.
    /// The inventory watch notes the count before it reads the file: a read older than a
    /// module's Allow never narrows that module (the Allow is newer than what the read saw).
    allow_seq: u64,
    grant_seq: HashMap<String, u64>,
    /// The same for the keyboard grant: the count of the last Allow of each module's.
    keyboard_seq: HashMap<String, u64>,
    /// The `facts:<pattern>` each module's manifest provides (§4.5): what it may register.
    facts_decl: HashMap<String, Vec<String>>,
    /// What each app's installed manifest asks for ([`Router::apply_manifest`],
    /// [`Router::set_asked`]).
    asked_manifest: HashMap<String, Vec<Capability>>,
    /// What each app's record holds as waiting or turned down: asked for too, also once the
    /// manifest no longer names it.
    asked_record: HashMap<String, Vec<Capability>>,
    /// What was turned off here and not allowed since: asked for too, whatever a record read
    /// says.
    turned_off: HashMap<String, Vec<Capability>>,
    /// How many reads of the asked lists the router has taken ([`Router::set_asked`]), and the
    /// number of the last one it took for each app: a read older than that only adds.
    asked_seq: u64,
    asked_at: HashMap<String, u64>,
    /// The apps whose version was revoked, with that version: no connection they make gets a
    /// channel, until that version is no longer withdrawn or another one starts.
    revoked_apps: HashMap<String, String>,
    /// Taken-back instances not yet judged ([`Router::hold_channels`]): module and version.
    held_apps: HashMap<String, Option<String>>,
    /// The app that wrote each fact an app wrote, so a write permission that goes off takes its
    /// values with it (§8.8).
    fact_writers: HashMap<String, String>,
    /// The user's Gaming mode toggle (`[gaming] on`): see [`crate::gaming`].
    gaming_toggle: bool,
    /// The game processes from the games list that run (the app watch), in start order.
    gaming_procs: Vec<crate::gaming::Proc>,
    /// The processes the user set aside ("I'm not gaming", or an off click while a game held
    /// gaming): ignored until each exits. Memory only.
    gaming_aside: std::collections::BTreeSet<(u32, u64)>,
    /// Whether the app watch has reported yet, and still can.
    gaming_check: crate::gaming::Check,
    /// What the gaming change log last said: (on, why) and since when; and whether the keyboard
    /// layer counted then. A line goes out only when (on, why) or the layer changes.
    gaming_logged: (bool, Option<crate::gaming::Why>, std::time::Instant),
    gaming_logged_layer: bool,
    /// The check the log last said.
    gaming_logged_check: crate::gaming::Check,
    /// Method areas the accepted root-signed catalogs assign, with the module id (§6.3, §13.6):
    /// an adopted module never provides one of another module's, installed or not (#1118).
    root_areas: Vec<(String, String)>,
    secret_store: Box<dyn crate::secrets::SecretStore>,
    /// This hub's own part of every secret's name ([`crate::secrets::root`]).
    secret_root: String,
    /// The hub's folder, as a refusal names it.
    secret_folder: std::path::PathBuf,
    /// Asked at each use, so a name is never made from an addition that is gone. None: no
    /// additions are recorded (tests).
    secret_additions: Option<crate::secrets::Additions>,
    /// Module calls waiting for the panel host's answer, by call number.
    host_calls: HashMap<u64, HostCall>,
    next_host_call: u64,
    /// Each module's `open` and fact activation events (§4.6, v1.10), from its manifest.
    triggers: BTreeMap<String, Triggers>,
    /// The host-service methods the hub serves (§8.3, v1.12); see [`Router::serve`].
    services: std::collections::BTreeSet<String>,
    /// The apps each connection watches with `apps.watch` (§8.12, v1.13): app label → `exe`
    /// as asked. Ends with the connection.
    app_watches: HashMap<ConnId, BTreeMap<String, String>>,
    /// The hub's calls waiting for their module to start (§4.6, v1.16): a tray press.
    hub_queue: Vec<hub_queue::HubQueued>,
    /// Hideout starts at sign-in (the Start with Windows switch is on): published to each running
    /// module as `module.<id>.starts_at_sign_in`, read-only, so an app can tell whether it needs
    /// its own startup entry. Off until the hub says otherwise.
    starts_at_sign_in: bool,
}

/// The file in a v1 plugin's settings folder where the hub keeps the values the user changed.
pub const SETTINGS_FILE: &str = "settings.json";

fn error(id: &Value, code: i64, message: &str, reason: Option<&str>) -> Value {
    let mut e = json!({"code": code, "message": message});
    if let Some(r) = reason {
        e["data"] = json!({ "reason": r });
    }
    json!({"jsonrpc": "2.0", "id": id, "error": e})
}

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn denied(id: &Value, reason: Option<&str>) -> Value {
    error(id, code::DENIED, "denied", reason)
}

/// `lease.closed {lease, reason}` to one provider connection (§8.5).
fn lease_closed_to(conn: ConnId, lease: &str, reason: &str, out: &mut Vec<Out>) {
    out.push(Out::Send(
        conn,
        json!({"jsonrpc": "2.0", "method": hideout_contract::lease::LEASE_CLOSED,
               "params": {"lease": lease, "reason": reason}}),
    ));
}

/// `channel.closed {channel, consumer_pid?, reason: "revoked"}` to one provider connection
/// (§8.4, v1.24).
fn channel_closed_to(conn: ConnId, channel: &str, pid: Option<u32>, out: &mut Vec<Out>) {
    let mut params = json!({"channel": channel, "reason": "revoked"});
    if let Some(pid) = pid {
        params["consumer_pid"] = json!(pid);
    }
    out.push(Out::Send(
        conn,
        json!({"jsonrpc": "2.0", "method": hideout_contract::messages::CHANNEL_CLOSED,
               "params": params}),
    ));
}

/// A refusal carrying a §15 id in `data.id` (and the reason for the UI).
fn refusal(id: &Value, code: i64, message: &str, data_id: &str, reason: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id,
           "error": {"code": code, "message": message,
                     "data": {"id": data_id, "reason": reason}}})
}

/// The string `lease` a call's params (or a result) name, if any (§8.5): a `lease` that isn't
/// a string is not a lease to the hub (v1.14) and passes through unchecked.
fn named_lease(params: &Value) -> Option<&str> {
    params.get("lease").and_then(Value::as_str)
}

/// Adds to `needs` each permission of `more` that it doesn't list yet.
fn add_needs(needs: &mut Vec<Capability>, more: &[Capability]) {
    for c in more {
        if !needs.contains(c) {
            needs.push(c.clone());
        }
    }
}

impl Router {
    pub fn new(settings: Settings, approve: Approver) -> Router {
        let mut r = Router {
            settings,
            approve,
            approved: HashMap::new(),
            approved_order: Vec::new(),
            handed: HandedOut::default(),
            tool_queue: Default::default(),
            modules: BTreeMap::new(),
            tokens: HashMap::new(),
            conns: HashMap::new(),
            next_conn: 1,
            routes: Vec::new(),
            fact_owners: Vec::new(),
            channels: BTreeMap::new(),
            apis: BTreeMap::new(),
            facts: BTreeMap::new(),
            subs: BTreeMap::new(),
            demand_sent: HashMap::new(),
            demand_conn: HashMap::new(),
            next_sub: 1,
            faults: HashMap::new(),
            leases: HashMap::new(),
            restart_closes: HashMap::new(),
            holders_shown: Default::default(),
            local_holders: BTreeMap::new(),
            local_holders_by: BTreeMap::new(),
            launch_check: None,
            identity_lookup: None,
            identities: HashMap::new(),
            grant_image: HashMap::new(),
            widened: Vec::new(),
            held_back: HashMap::new(),
            keyboards: HashMap::new(),
            wanted: HashMap::new(),
            pending: HashMap::new(),
            slots: HashMap::new(),
            provider_load: HashMap::new(),
            last_now: Instant::now(),
            module_logs: HashMap::new(),
            module_logs_all: module_log::Budget::default(),
            last_show: None,
            next_call: 1,
            queue: VecDeque::new(),
            actions: HashMap::new(),
            launches: HashMap::new(),
            local_services: HashMap::new(),
            hub_watch: Vec::new(),
            settings_decl: HashMap::new(),
            secrets_decl: HashMap::new(),
            channels_decl: HashMap::new(),
            methods_decl: HashMap::new(),
            asked_ungranted: HashSet::new(),
            secrets_told: HashMap::new(),
            early_grants: HashMap::new(),
            allow_seq: 0,
            grant_seq: HashMap::new(),
            keyboard_seq: HashMap::new(),
            facts_decl: HashMap::new(),
            asked_manifest: HashMap::new(),
            asked_record: HashMap::new(),
            turned_off: HashMap::new(),
            asked_seq: 0,
            asked_at: HashMap::new(),
            revoked_apps: HashMap::new(),
            held_apps: HashMap::new(),
            fact_writers: HashMap::new(),
            gaming_toggle: false,
            gaming_procs: Vec::new(),
            gaming_aside: Default::default(),
            gaming_check: crate::gaming::Check::default(),
            gaming_logged: (false, None, std::time::Instant::now()),
            gaming_logged_layer: false,
            gaming_logged_check: crate::gaming::Check::default(),
            root_areas: Vec::new(),
            // Memory until the hub says otherwise ([`Router::keep_secrets`]): a router
            // made anywhere else never reaches the user's own store.
            secret_store: Box::<crate::secrets::MemorySecrets>::default(),
            secret_root: crate::secrets::root(""),
            secret_folder: Default::default(),
            secret_additions: None,
            host_calls: HashMap::new(),
            next_host_call: 1,
            triggers: BTreeMap::new(),
            services: Default::default(),
            app_watches: HashMap::new(),
            hub_queue: Vec::new(),
            starts_at_sign_in: false,
        };
        let safe = r.settings.safe_mode;
        r.facts.insert("hub.safe_mode".into(), json!(safe));
        // Always published, `false` included: a reader that finds no value is on an older hub.
        r.facts.insert(crate::gaming::FACT.into(), json!(false));
        r.facts.insert(
            crate::gaming::GAMES_FACT.into(),
            crate::gaming::Reading::OFF.games_fact(),
        );
        r
    }

    /// Adds or replaces a module the router knows.
    pub fn add_module(&mut self, m: ModuleEntry) {
        self.modules.insert(m.id.clone(), m);
    }

    /// Takes what a known module's own catalog entry decides, `provide` and the channel
    /// classes, from `m` (a new [`ModuleEntry::from_registry`]); its name, grants and manifest
    /// data stay. The caller sends it before each launch and after each accepted source list
    /// (#1640). What the new entry no longer lists goes at once: routes, leases, handed-out
    /// channels, waiting calls and facts held through an ownership that ended. What it lists
    /// again comes back without a second registration.
    pub fn set_catalog(&mut self, m: &ModuleEntry) -> Vec<Out> {
        let mut out = Vec::new();
        let id = m.id.as_str();
        let Some(e) = self.modules.get_mut(id) else {
            return out;
        };
        if e.catalog_provide == m.catalog_provide && e.channel_risk == m.channel_risk {
            return out;
        }
        e.catalog_provide = m.catalog_provide.clone();
        let old = std::mem::replace(&mut e.channel_risk, m.channel_risk.clone());
        let before = self.route_set();
        let owners: Vec<(String, String)> = self
            .fact_owners
            .iter()
            .map(|r| (r.module.clone(), r.pattern.clone()))
            .collect();
        self.drop_disallowed_routes();
        for (module, pattern) in before.difference(&self.route_set()) {
            let wanted = self.wanted.entry(module.clone()).or_default();
            if !wanted.contains(pattern) {
                wanted.push(pattern.clone());
            }
        }
        // A program outside Hideout was let in under the old class: it asks again.
        self.end_channels(
            |_, h| {
                h.module == id
                    && matches!(h.consumer, Consumer::Tool(_))
                    && old.get(&h.channel) != m.channel_risk.get(&h.channel)
            },
            &mut out,
        );
        self.end_lost_channels(&mut out);
        self.clear_unowned_facts(&owners, &mut out);
        self.refuse_unlisted_queued(id, &mut out);
        self.restore_wanted();
        self.publish_changed_provides(&before, &mut out);
        self.end_unrouted_leases(|_, _| false, &mut out);
        self.sync_lease_holders(&mut out);
        self.gaming_sync(&mut out);
        out
    }

    /// Answers the calls waiting for `module` that its catalog entry no longer lists.
    fn refuse_unlisted_queued(&mut self, module: &str, out: &mut Vec<Out>) {
        let Some(listed) = self
            .modules
            .get(module)
            .and_then(|m| m.catalog_provide.clone())
        else {
            return;
        };
        let mut keep = VecDeque::new();
        while let Some(q) = self.queue.pop_front() {
            if q.module == module && !listed.iter().any(|c| covers(c, &q.method)) {
                out.push(Out::Send(
                    q.caller,
                    error(&q.id, code::DISCONNECTED, "disconnected", None),
                ));
            } else {
                keep.push_back(q);
            }
        }
        self.queue = keep;
    }

    /// The module's `[[actions]]` ids (from its manifest), so `ui.register` refuses a button
    /// whose `action` names none of them (`ui.action`, spec v1.4).
    pub fn set_actions(&mut self, module: &str, actions: Vec<String>) {
        self.actions.insert(module.into(), actions);
    }

    /// Every installed module from the registry, with what its manifest declares (its name,
    /// `[[ui.panels]]` and `[[actions]]`), so `ui.register` is checked against them live.
    pub fn load_registry(&mut self, reg: &Registry) {
        for id in reg.inventory.modules.keys() {
            if let Some(m) = ModuleEntry::from_registry(reg, id) {
                self.add_module(m);
                match reg.manifest(id) {
                    Some(manifest) => self.apply_manifest(&manifest),
                    None => log::warn!("router: {id}: manifest not read; panels unchecked"),
                }
            }
        }
        self.keyboards = reg
            .inventory
            .modules
            .iter()
            .filter_map(|(id, m)| m.keyboard.clone().map(|g| (id.clone(), g)))
            .collect();
        let areas = reg
            .trust
            .catalogs
            .iter()
            .filter(|a| a.anchor == hideout_registry::trust::ROOT_ANCHOR)
            .flat_map(|a| a.catalog.modules.iter())
            .flat_map(|e| e.provide.iter().map(|p| (e.id.clone(), p.clone())))
            .collect();
        self.set_root_areas(areas);
        self.set_asked(Asked::read(reg), self.asked_seq);
    }

    /// The method areas the accepted root-signed catalogs assign, `(module id, pattern)` (§6.3):
    /// an adopted module never provides one, and a route it already holds that one covers is
    /// dropped now (the catalog's module wins).
    pub fn set_root_areas(&mut self, areas: Vec<(String, String)>) {
        self.root_areas = areas;
        self.revalidate_routes();
        // A route the reload dropped may now go to a module that was refused it as `taken` (#1135).
        self.restore_wanted();
    }

    /// Fills a known module's entry from its manifest (§4.7, §4.10): the name people read, the
    /// declared panel ids (a `ui.register` panel not declared is `ui.undeclared`; a legacy
    /// `plugin.toml` declares none), `activation.on = call`, and the `[[actions]]` ids
    /// (`ui.action`) and `[[launch]]` ids (`ui.launch`). A module the router doesn't know is
    /// left alone.
    pub fn apply_manifest(&mut self, m: &hideout_contract::module::Module) {
        let Some(e) = self.modules.get_mut(&m.id) else {
            return;
        };
        e.name = m.name.clone();
        e.panels = Some(m.panels.iter().map(|p| p.id.clone()).collect());
        e.activate_on_call = m.activation_on.iter().any(|a| a == "call");
        self.set_triggers(&m.id, Triggers::from_on(&m.activation_on));
        let actions = m.actions.iter().map(|a| a.decl.id.clone()).collect();
        self.set_actions(&m.id, actions);
        let launches = m.launches.iter().map(|l| l.id.clone()).collect();
        self.launches.insert(m.id.clone(), launches);
        self.local_services
            .insert(m.id.clone(), m.local_services.clone());
        self.settings_decl.insert(m.id.clone(), m.settings.clone());
        let secrets = m.secrets.iter().map(|s| s.name.clone()).collect();
        self.secrets_decl.insert(m.id.clone(), secrets);
        let channels = m
            .provides
            .iter()
            .filter_map(|p| p.strip_prefix("channel:"))
            .map(String::from)
            .collect();
        self.channels_decl.insert(m.id.clone(), channels);
        let methods = m
            .provides
            .iter()
            .filter_map(|p| p.strip_prefix("method:"))
            .map(String::from)
            .collect();
        self.methods_decl.insert(m.id.clone(), methods);
        let facts = m
            .provides
            .iter()
            .filter_map(|p| p.strip_prefix("facts:"))
            .map(String::from)
            .collect();
        self.facts_decl.insert(m.id.clone(), facts);
        // The manifest may have been read before the list the router has: it only adds.
        self.add_asked_manifest(&m.id, &m.permissions);
    }

    /// Where module secrets live (memory until set), under the default folder's names.
    pub fn set_secret_store(&mut self, store: Box<dyn crate::secrets::SecretStore>) {
        self.secret_store = store;
    }

    /// The running hub's secrets: kept in `store`, under the names of the hub folder `folder`
    /// with this instance suffix, for the addition of each app that `additions` says is there
    /// now.
    pub fn keep_secrets(
        &mut self,
        store: Box<dyn crate::secrets::SecretStore>,
        folder: &std::path::Path,
        folder_suffix: &str,
        additions: crate::secrets::Additions,
    ) {
        self.secret_store = store;
        self.secret_folder = folder.to_path_buf();
        self.secret_root = crate::secrets::root(folder_suffix);
        self.secret_additions = Some(additions);
    }

    /// Which addition of `module` the list of apps holds now; an error (logged) when it can't
    /// be told which saved secrets are this app's.
    fn secret_addition(&self, module: &str) -> Result<Option<String>, String> {
        let Some(of) = &self.secret_additions else {
            return Ok(None);
        };
        of(module).map_err(|e| {
            log::warn!("router: {module}: its saved secrets are not read or written: {e}");
            match e {
                NoAddition::NotListed => SECRETS_NOT_LISTED.to_string(),
                NoAddition::ListNotRead(_) => secrets_list_not_read(&self.secret_folder),
            }
        })
    }

    /// The names `module`'s secrets are kept under now, as a function of the secret's name.
    fn secret_names(&self, module: &str) -> Result<impl Fn(&str) -> String, String> {
        let addition = self.secret_addition(module)?;
        let (root, module) = (self.secret_root.clone(), module.to_string());
        Ok(move |name: &str| crate::secrets::target(&root, &module, addition.as_deref(), name))
    }

    /// The name `module`'s secret `name` has for the app connected on `conn`. Refused when the
    /// list of apps does not hold the addition it held when that app connected: an app
    /// connected before another took its id neither reads nor writes what is the other's.
    fn connected_target(&self, conn: ConnId, module: &str, name: &str) -> Result<String, String> {
        let addition = self.secret_addition(module)?;
        if self.conns[&conn].addition.as_ref() != Some(&addition) {
            log::warn!(
                "router: {module}: not the addition it connected with; its saved secrets are not \
                 read or written"
            );
            return Err(SECRETS_OLDER_CONNECTION.to_string());
        }
        Ok(crate::secrets::target(
            &self.secret_root,
            module,
            addition.as_deref(),
            name,
        ))
    }

    /// The question of every name saved for `module`, also of earlier additions: what removing
    /// it deletes. Run the answer without the router's lock; Hideout does not look at any
    /// value.
    pub fn secret_listing(&self, module: &str) -> crate::secrets::Listing {
        self.secret_store.names(&self.secret_root, module)
    }

    /// Moves every value saved for `module` in this hub, but the addition `keep`'s, to a
    /// retired name no app is handed ([`crate::secrets::SecretStore::set_aside`]). The
    /// registry asks for it before the list of apps names a different app under the id; an
    /// error means some may still be under a name that app would be handed.
    pub fn set_aside_secrets(&mut self, module: &str, keep: &str) -> Result<(), String> {
        self.secret_store.set_aside(&self.secret_root, module, keep)
    }

    /// For the hub's form: which declared secrets not in `saved` have a value saved that this
    /// addition of the app does not use. None when there is nothing to ask. Run the answer
    /// without the router's lock; it names nothing when that can't be told.
    pub fn secrets_before(&self, module: &str, saved: &[String]) -> Option<EarlierNames> {
        let unsaved: Vec<String> = self
            .secrets_decl
            .get(module)?
            .iter()
            .filter(|n| !saved.contains(n))
            .cloned()
            .collect();
        if unsaved.is_empty() {
            return None;
        }
        let addition = self.secret_addition(module).ok()?;
        let listing = self.secret_listing(module);
        let (root, module) = (self.secret_root.clone(), module.to_string());
        Some(Box::new(move || {
            let Ok(listed) = listing() else {
                return Vec::new();
            };
            let current = addition.as_deref();
            unsaved
                .into_iter()
                .filter(|n| crate::secrets::saved_earlier(&listed, &root, &module, current, n))
                .collect()
        }))
    }

    /// Whether `module` is served its saved secrets: what its grants in memory say, and then
    /// whether every connection it has holds that. `None` when the router knows no such app.
    /// The panel host is told it, and the hub's Allow answers with it (#1561).
    pub fn secrets_access(&self, module: &str) -> Option<SecretsAccess> {
        let granted = &self.modules.get(module)?.granted;
        let reads = |caps: &Caps| may_call(caps, "secrets.get", &Value::Null);
        if !reads(&Caps::parse(granted)) {
            return Some(SecretsAccess::NotAllowed);
        }
        let without = self
            .conns
            .values()
            .any(|c| matches!(&c.who, Who::Module { id, .. } if id == module) && !reads(&c.caps));
        Some(if without {
            SecretsAccess::NotYet
        } else {
            SecretsAccess::Allowed
        })
    }

    /// Tells the panel host of every app it asked about whose answer changed.
    fn sync_secrets_access(&mut self, out: &mut Vec<Out>) {
        let changed: BTreeMap<String, SecretsAccess> = self
            .secrets_told
            .iter()
            .filter_map(|(m, told)| {
                let now = self.secrets_access(m)?;
                (*told != Some(now)).then(|| (m.clone(), now))
            })
            .collect();
        for (module, access) in changed {
            self.secrets_told.insert(module.clone(), Some(access));
            out.push(Out::SecretsAccess { module, access });
        }
    }

    fn secret_declared(&self, module: &str, name: &str) -> bool {
        self.secrets_decl
            .get(module)
            .is_some_and(|d| d.iter().any(|n| n == name))
    }

    /// The module's declared secrets that have a value saved. The value itself never leaves
    /// the router except to its own module.
    pub fn secrets_saved(&self, module: &str) -> Vec<String> {
        self.saved_now(module).unwrap_or_default()
    }

    fn saved_now(&self, module: &str) -> Result<Vec<String>, String> {
        let Some(declared) = self.secrets_decl.get(module).filter(|d| !d.is_empty()) else {
            return Ok(Vec::new());
        };
        let target = self.secret_names(module)?;
        Ok(declared
            .iter()
            .filter(|n| self.secret_store.get(&target(n)).is_some())
            .cloned()
            .collect())
    }

    /// The hub's form asks which secrets are saved: [`Out::HubResult`] `{saved: [names]}`, or
    /// the refusal saying why that can't be told. With the names comes
    /// [`Out::SecretsAccess`], whether the app is served them (left out for an app the router
    /// doesn't know); a later change of that comes the same way.
    pub fn secrets_status(&mut self, module: &str, tag: u64) -> Vec<Out> {
        let mut out = Vec::new();
        let result = match self.saved_now(module) {
            Ok(saved) => {
                let access = self.secrets_access(module);
                self.secrets_told.insert(module.into(), access);
                out.extend(access.map(|access| Out::SecretsAccess {
                    module: module.into(),
                    access,
                }));
                Ok(json!({ "saved": saved }))
            }
            Err(reason) => Err(form_refusal(reason)),
        };
        out.push(Out::HubResult { tag, result });
        out
    }

    /// The user typed a secret in the hub's form (`None` clears it). Only a declared name, at
    /// most 2048 bytes. The answer is [`Out::HubResult`]; the module reads it with
    /// `secrets.get` when it next needs it.
    pub fn set_secret(
        &mut self,
        module: &str,
        name: &str,
        value: Option<WipeString>,
        tag: u64,
    ) -> Vec<Out> {
        let result = self.store_secret(module, name, value.as_deref());
        vec![Out::HubResult {
            tag,
            result: result.map(|_| json!({})).map_err(form_refusal),
        }]
    }

    fn store_secret(
        &mut self,
        module: &str,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        if !self.secret_declared(module, name) {
            return Err("This app has no such secret.".into());
        }
        let target = self.secret_names(module).map(|target| target(name));
        self.write_secret(module, name, target, value)
    }

    /// Writes (`None`: clears) the secret `name` of `module` under `target`, or answers why
    /// there is none. A value over the limit is refused first.
    fn write_secret(
        &mut self,
        module: &str,
        name: &str,
        target: Result<String, String>,
        value: Option<&str>,
    ) -> Result<(), String> {
        if value.is_some_and(|v| v.len() > crate::secrets::MAX_SECRET) {
            return Err("That is too long (at most 2048 bytes).".into());
        }
        let target = target?;
        self.secret_store.set(&target, value).map_err(|e| {
            log::warn!("router: {module}: secret {name} not saved: {e}");
            "Hideout couldn't save it in Windows' credential store.".to_string()
        })
    }

    /// True when `module` is connected over the v1 wire (a Foxglove plugin, bridged): the hub
    /// keeps its settings and answers its `settings.get` (§4.10, §8.2).
    fn hub_keeps_settings(&self, module: &str) -> bool {
        self.module_conn(module)
            .is_some_and(|c| matches!(&self.conns[&c].who, Who::Module { v1: true, .. }))
    }

    /// A v1 plugin's settings: every declared setting with the user's value, else its default.
    pub fn kept_settings(&self, module: &str) -> Map<String, Value> {
        let saved: Map<String, Value> = self
            .modules
            .get(module)
            .filter(|m| !m.settings_dir.is_empty())
            .and_then(|m| {
                std::fs::read_to_string(std::path::Path::new(&m.settings_dir).join(SETTINGS_FILE))
                    .ok()
            })
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let mut values = Map::new();
        for d in self.settings_decl.get(module).into_iter().flatten() {
            let v = saved
                .get(&d.name)
                .and_then(|v| d.accept(v))
                .unwrap_or_else(|| d.default.clone());
            values.insert(d.name.clone(), v);
        }
        values
    }

    /// The hub's settings form asks for a module's values (§4.7): `settings.get` to the module,
    /// or the values the hub keeps for a v1 plugin. The answer is [`Out::HubResult`] `{values}`.
    pub fn get_settings(&mut self, module: &str, tag: u64, now: Instant) -> Vec<Out> {
        if self.hub_keeps_settings(module) {
            let values = self.kept_settings(module);
            return vec![Out::HubResult {
                tag,
                result: Ok(json!({ "values": values })),
            }];
        }
        self.call_module(module, "settings.get", json!({}), tag, now)
    }

    /// The user changed one setting in the hub's form (§4.7, §8.8): `settings.set {name, value}`
    /// to the module, which may refuse with `data.reason`. A v1 plugin's value is checked
    /// against its declaration, saved in its settings folder and sent as `settings.changed`
    /// with every value. The answer is [`Out::HubResult`].
    pub fn set_setting(
        &mut self,
        module: &str,
        name: &str,
        value: Value,
        tag: u64,
        now: Instant,
    ) -> Vec<Out> {
        if !self.hub_keeps_settings(module) {
            let params = json!({"name": name, "value": value});
            return self.call_module(module, "settings.set", params, tag, now);
        }
        let refused = |reason: &str| {
            vec![Out::HubResult {
                tag,
                result: Err(
                    json!({"code": code::INVALID_PARAMS, "message": "invalid params",
                    "data": {"reason": reason}}),
                ),
            }]
        };
        let decl = self
            .settings_decl
            .get(module)
            .and_then(|d| d.iter().find(|d| d.name == name));
        let Some(accepted) = decl.and_then(|d| d.accept(&value)) else {
            return refused("That value doesn't fit this setting.");
        };
        let mut values = self.kept_settings(module);
        values.insert(name.into(), accepted);
        let dir = self.modules.get(module).map(|m| m.settings_dir.clone());
        if let Some(dir) = dir.filter(|d| !d.is_empty()) {
            let path = std::path::Path::new(&dir).join(SETTINGS_FILE);
            let text = serde_json::to_string_pretty(&values).unwrap_or_default();
            if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, text))
            {
                log::warn!("router: {module}: settings not saved: {e}");
                return refused("Hideout couldn't save the setting.");
            }
        }
        let mut out = self.notify_module(module, "settings.changed", json!({ "values": values }));
        out.push(Out::HubResult {
            tag,
            result: Ok(json!({})),
        });
        out
    }

    /// A notification from the hub to a module (`ui.visibility`, §5.9). Like
    /// [`Router::call_module`] it needs no `module.ready` (a bridged plugin may skip it, §8.2);
    /// with no connection it is dropped (a notification has no answer).
    pub fn notify_module(&mut self, module: &str, method: &str, params: Value) -> Vec<Out> {
        match self.module_conn(module) {
            Some(c) => vec![Out::Send(
                c,
                json!({"jsonrpc": "2.0", "method": method, "params": params}),
            )],
            None => {
                log::debug!("router: {method} for {module} dropped: not connected");
                Vec::new()
            }
        }
    }

    /// A fresh launch token for `id`, to pass as `HIDEOUT_TOKEN` (§7.5). Replaces the last one.
    pub fn issue_token(&mut self, id: &str) -> String {
        let t = fresh_secret();
        self.tokens.insert(id.into(), t.clone());
        t
    }

    /// Sets the launch token for `id` (a hub restart taking back a running module, tests).
    pub fn set_token(&mut self, id: &str, token: &str) {
        self.tokens.insert(id.into(), token.into());
    }

    pub fn connect(&mut self, origin: Origin) -> ConnId {
        let id = self.next_conn;
        self.next_conn += 1;
        self.conns.insert(
            id,
            Conn {
                origin,
                who: Who::New,
                caps: Caps::default(),
                pid: None,
                app_container: None,
                identity: None,
                tool_asked: Vec::new(),
                forgotten: false,
                addition: None,
                revoked: false,
                held: false,
            },
        );
        id
    }

    /// Records the peer process id of `conn` (the router pipe's client, §7.5).
    pub fn set_peer_pid(&mut self, conn: ConnId, pid: u32) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.pid = Some(pid);
        }
    }

    /// Records which program `conn`'s peer is (the transport read it from the process handle it
    /// opened at connect). `None` says it could not be told.
    pub fn set_peer_identity(&mut self, conn: ConnId, id: Option<crate::ToolId>) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.identity = id;
        }
    }

    /// The program recorded for `conn`.
    pub fn peer_identity(&self, conn: ConnId) -> Option<crate::ToolId> {
        self.conns.get(&conn).and_then(|c| c.identity.clone())
    }

    /// The program behind `conn` as far as the hub may rely on it: `None` when it could not be
    /// told and when the peer runs in an AppContainer (a contained program is never
    /// remembered as a tool).
    fn tool_identity(&self, conn: ConnId) -> Option<crate::ToolId> {
        let c = self.conns.get(&conn)?;
        if c.app_container.is_some() {
            return None;
        }
        c.identity.clone()
    }

    /// What the user allowed program files before, read by the hub from its record at start.
    /// Items that do not parse or may not be a tool's are dropped; at most `APPROVED_MAX`
    /// programs are held.
    pub fn load_tools(&mut self, records: Vec<(String, String, Vec<String>)>) {
        for (image_path, image_sha256, granted) in records {
            let caps: Vec<Capability> = granted
                .iter()
                .filter_map(|s| Capability::parse(s).ok())
                .filter(|c| check_grantable(c, Holder::OutsideTool).is_ok())
                // Only what a user can allow a tool: a keys-class item in a stray record is
                // not honoured. (A channel's class is checked again when the tool asks.)
                .filter(|c| {
                    matches!(c, Capability::ChannelOpen { .. })
                        || hideout_contract::capability::tool_class(c, None)
                            == hideout_contract::capability::ToolClass::Ask
                })
                .collect();
            let id = crate::ToolId {
                image_path,
                image_sha256,
            };
            if id.remembered() && !caps.is_empty() {
                self.remember_approved(id, caps);
            }
        }
    }

    /// Keeps what `id` was allowed, within `APPROVED_MAX` programs. The program becomes the
    /// newest; when there are more, the one allowed longest ago is forgotten and asks again,
    /// the same order `tools.json` drops them in. Only a user's Allow (or the record loaded at
    /// start) reaches here, so nothing a program does by connecting can push one out.
    fn remember_approved(&mut self, id: crate::ToolId, caps: Vec<Capability>) {
        self.approved_order.retain(|k| k != &id);
        self.approved_order.push(id.clone());
        while self.approved_order.len() > APPROVED_MAX {
            let old = self.approved_order.remove(0);
            self.approved.remove(&old);
        }
        self.approved.insert(id, caps);
    }

    /// Every answer the hub holds now, oldest first: the program and what the user allowed it
    /// (not the free set). This is what a later connection of that file is given, so it is
    /// what the Apps page lists and what `tools.json` is written from. Read only.
    pub fn approved_tools(&self) -> Vec<(crate::ToolId, Vec<String>)> {
        use hideout_contract::capability::{tool_class, ToolClass};
        self.approved_order
            .iter()
            .filter_map(|id| {
                let kept: Vec<String> = self
                    .approved
                    .get(id)?
                    .iter()
                    .filter(|c| tool_class(c, None) != ToolClass::Free)
                    .map(|c| c.to_string())
                    .collect();
                Some((id.clone(), kept))
            })
            .collect()
    }

    /// Forgets what was kept for `id`.
    fn forget_approved(&mut self, id: &crate::ToolId) {
        self.approved.remove(id);
        self.approved_order.retain(|k| k != id);
    }

    /// The programs outside Hideout waiting for the user, newest first (S1). Display data:
    /// names and paths are untrusted text.
    pub fn tool_asks(&self) -> Vec<crate::ToolAsk> {
        self.tool_queue.list()
    }

    /// The user said Not now: the program's ask is dropped. It asks again when it connects.
    pub fn dismiss_tool(&mut self, id: &crate::ToolId) {
        self.tool_queue.remove(id);
    }

    /// The user allowed `allowed` to the program `id` in the hub's dialog (S1). Only what the
    /// program asked and the queue held can be allowed. A program that is no script runner
    /// keeps the answer for its file (`Out::ToolRemembered`); a script runner's answer is for
    /// the connections it has now. Every live connection of that program gets what it asked
    /// and was allowed, and a v2 connection is told with `module.grants {added}`.
    pub fn set_tool_grants(&mut self, id: &crate::ToolId, allowed: &[Capability]) -> Vec<Out> {
        let mut out = Vec::new();
        let Some(ask) = self.tool_queue.remove(id) else {
            return out;
        };
        let offered: Vec<Capability> = ask
            .items
            .iter()
            .filter_map(|i| Capability::parse(&i.raw).ok())
            .collect();
        let allowed: Vec<Capability> = allowed
            .iter()
            .filter(|c| offered.contains(c))
            .cloned()
            .collect();
        if allowed.is_empty() {
            return out;
        }
        if id.remembered() {
            let mut all = self.approved.get(id).cloned().unwrap_or_default();
            for c in &allowed {
                if !all.contains(c) {
                    all.push(c.clone());
                }
            }
            // What is kept is the user's answer, not the free set the hub grants anyway.
            let kept: Vec<String> = all
                .iter()
                .filter(|c| {
                    hideout_contract::capability::tool_class(c, None)
                        != hideout_contract::capability::ToolClass::Free
                })
                .map(|c| c.to_string())
                .collect();
            self.remember_approved(id.clone(), all);
            out.push(Out::ToolRemembered {
                image_path: id.image_path.clone(),
                image_sha256: id.image_sha256.clone(),
                granted: kept,
            });
        }
        // A script runner's answer is for the one connection that asked; any other program's is
        // for every connection of that file.
        let only = ask.runs_scripts.then_some(ask.conn);
        let mut live: Vec<ConnId> = self
            .conns
            .iter()
            .filter(|(k, c)| {
                c.identity.as_ref() == Some(id)
                    && c.app_container.is_none()
                    && matches!(c.who, Who::Tool { .. })
                    && only.is_none_or(|o| o == Some(**k))
            })
            .map(|(k, _)| *k)
            .collect();
        live.sort();
        for conn in live {
            let Some(c) = self.conns.get_mut(&conn) else {
                continue;
            };
            let mut added: Vec<String> = Vec::new();
            for cap in &allowed {
                if c.tool_asked.contains(cap) && !c.caps.0.contains(cap) {
                    c.caps.0.push(cap.clone());
                    added.push(cap.to_string());
                }
            }
            added.sort();
            if !added.is_empty() {
                c.forgotten = false;
            }
            let v2 = matches!(c.who, Who::Tool { v1: false, .. });
            if v2 && !added.is_empty() {
                out.push(Out::Send(
                    conn,
                    json!({"jsonrpc": "2.0", "method": hideout_contract::messages::MODULE_GRANTS,
                           "params": {"added": added}}),
                ));
            }
        }
        out
    }

    /// The user pressed Forget for the program file `image_path` on the hub's Apps page. Only
    /// the hub's own UI calls this: no message on any pipe reaches it. Every answer kept for
    /// that path goes, whatever the file's hash. Every open connection of that file keeps only
    /// what any program outside Hideout may have without asking; the subscriptions and app
    /// watches that needed more end (a v2 connection is told with
    /// `module.grants {added: [], ended}`), and so do the leases it holds under what it lost
    /// (`lease.closed`, reason `revoked`). Every channel the hub handed that file under an
    /// answer ends too: its provider is told `channel.closed`, whether or not the program
    /// still has a connection to the hub. Calls already under way finish, but what they
    /// return is checked against what the connection holds then: no lease and no channel
    /// reaches it under what it lost. An ask waiting for the user stays. The program is asked
    /// about again the next time it connects.
    pub fn forget_tool(&mut self, image_path: &str) -> Vec<Out> {
        use hideout_contract::capability::{tool_class, ToolClass};
        let mut out = Vec::new();
        let same = |id: &crate::ToolId| id.image_path.eq_ignore_ascii_case(image_path);
        self.approved.retain(|k, _| !same(k));
        self.approved_order.retain(|k| !same(k));
        // The channels it was handed under an answer: only their providers can end them.
        self.end_channels(
            |r, h| {
                let cap = Capability::ChannelOpen {
                    module: h.module.clone(),
                    channel: h.channel.clone(),
                };
                matches!(&h.consumer, Consumer::Tool(p) if p.eq_ignore_ascii_case(image_path))
                    && tool_class(&cap, r.channel_risk(&cap)) != ToolClass::Free
            },
            &mut out,
        );
        let mut live: Vec<ConnId> = self
            .conns
            .iter()
            .filter(|(_, c)| {
                matches!(c.who, Who::Tool { .. }) && c.identity.as_ref().is_some_and(same)
            })
            .map(|(k, _)| *k)
            .collect();
        live.sort_unstable();
        let mut changed = Vec::new();
        for conn in live {
            let free: Vec<Capability> = self.conns[&conn]
                .caps
                .0
                .iter()
                .filter(|c| tool_class(c, self.channel_risk(c)) == ToolClass::Free)
                .cloned()
                .collect();
            let c = self.conns.get_mut(&conn).unwrap();
            if free.len() != c.caps.0.len() {
                c.caps = Caps(free);
                c.forgotten = true;
                changed.push(conn);
            }
        }
        if changed.is_empty() {
            return out;
        }
        self.end_lost_leases(&changed, &mut out);
        self.end_lost_subs(&changed, &mut out);
        out
    }

    /// What a kept answer lists, for the hub's Apps page: the items of `granted` a program
    /// outside Hideout can be allowed, with their plain words. An item that does not parse or
    /// that such a program may never have is left out. Display only.
    pub fn tool_items(&self, granted: &[String]) -> Vec<crate::AskItem> {
        use hideout_contract::capability::{tool_ask_is_red, tool_class, tool_phrase, ToolClass};
        granted
            .iter()
            .filter_map(|s| Capability::parse(s).ok())
            .filter(|c| check_grantable(c, Holder::OutsideTool).is_ok())
            .filter_map(|c| {
                let risk = match &c {
                    Capability::ChannelOpen { .. } => self.channel_risk(&c),
                    _ => None,
                };
                (tool_class(&c, risk) == ToolClass::Ask).then(|| crate::AskItem {
                    raw: c.to_string(),
                    does: tool_phrase(&c),
                    red: tool_ask_is_red(&c, risk),
                })
            })
            .collect()
    }

    /// Records that `conn`'s peer runs in the AppContainer `sid` (read from its token by the
    /// transport, §7.7): its channels' pipes let that SID in, and a pipe it offers must be in
    /// that container's namespace (§8.4, v1.10, #1092).
    pub fn set_peer_container(&mut self, conn: ConnId, sid: &str) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.app_container = Some(sid.to_string());
        }
    }

    /// Installs the supervisor's launch check, run at every module `initialize` that carries a
    /// good token (§7.5, §8.2 v1.3).
    pub fn set_launch_check(&mut self, check: LaunchCheck) {
        self.launch_check = Some(check);
    }

    /// Installs the lookup of the verified program image (#1155-B), run after a passed launch
    /// check.
    pub fn set_identity_lookup(&mut self, lookup: IdentityLookup) {
        self.identity_lookup = Some(lookup);
    }

    /// Replaces the keyboard grants with what the hub read from `inventory.json` now (#1155-B)
    /// and drops, at once, every route and lease the legacy module no longer holds. Returns the
    /// notices for the leases that ended.
    pub fn set_keyboard_grants(
        &mut self,
        grants: HashMap<String, hideout_registry::keyboard::KeyboardGrant>,
    ) -> Vec<Out> {
        self.keyboards = grants;
        self.revalidate_grant()
    }

    /// The user's Allow of the keyboard grant of `id`: [`Router::set_keyboard_grants`], counted
    /// so that a narrowing from an older read of `inventory.json` leaves that grant alone.
    pub fn allow_keyboard_grant(
        &mut self,
        id: &str,
        grants: HashMap<String, hideout_registry::keyboard::KeyboardGrant>,
    ) -> Vec<Out> {
        self.allow_seq += 1;
        self.keyboard_seq.insert(id.to_string(), self.allow_seq);
        self.set_keyboard_grants(grants)
    }

    /// Whether the keyboard grant of `id` was allowed after [`Router::allow_seq`] read `seq`.
    fn keyboard_allowed_since(&self, id: &str, seq: u64) -> bool {
        self.keyboard_seq.get(id).is_some_and(|s| *s > seq)
    }

    /// What a change of `inventory.json` made by anyone may do to a grant (#1155-B review M3): it
    /// may only narrow it. A grant that is `on` here stays `on` only while the file still says
    /// the same path and hash; anything else turns it off or void. A grant that is not `on`
    /// here never becomes `on` from the file: only [`Router::allow_keyboard_grant`] (the user's
    /// Allow) and [`Router::set_keyboard_grants`] (the hub's start) widen.
    pub fn narrow_keyboard_grants(
        &mut self,
        grants: &HashMap<String, hideout_registry::keyboard::KeyboardGrant>,
    ) -> Vec<Out> {
        self.narrow_keyboard_grants_read_at(grants, u64::MAX)
    }

    /// [`Router::narrow_keyboard_grants`] with a read of the file made when
    /// [`Router::allow_seq`] was `seq`: a grant allowed since is newer than the read and stays.
    pub fn narrow_keyboard_grants_read_at(
        &mut self,
        grants: &HashMap<String, hideout_registry::keyboard::KeyboardGrant>,
        seq: u64,
    ) -> Vec<Out> {
        use hideout_registry::keyboard::GrantState;
        let newer: Vec<String> = self
            .keyboards
            .keys()
            .filter(|id| self.keyboard_allowed_since(id, seq))
            .cloned()
            .collect();
        for (id, cur) in self.keyboards.iter_mut() {
            if cur.state != GrantState::On || newer.contains(id) {
                continue;
            }
            match grants.get(id) {
                Some(n) if n.state == GrantState::On && cur.allows(&n.path, &n.sha256) => {}
                Some(n) if n.state != GrantState::On => *cur = n.clone(),
                _ => {
                    cur.state = GrantState::Void;
                    cur.sha256.clear();
                }
            }
        }
        self.revalidate_grant()
    }

    /// Follows a keyboard-record move the registry recorded (#1267), so the areas stay on after a
    /// kept build. Narrow-only otherwise: a record is replaced only when all hold: memory holds
    /// it `on` for exactly one of the move's ancestors (the file memory was allowed for), the
    /// move's record is `on` for the same canonical path (never a moved path), a different valid
    /// hash, and not a network path. Anything else changes nothing. Only the hub calls this (no
    /// module request reaches it), with moves from [`hideout_registry::Registry::attested_keyboard_moves`];
    /// call it before [`Router::narrow_keyboard_grants`].
    pub fn adopt_keyboard_moves(
        &mut self,
        moves: &[hideout_registry::keyboard::KeyboardMove],
    ) -> Vec<Out> {
        use hideout_registry::keyboard::{is_unc, same_path, GrantState};
        for mv in moves {
            let Some(cur) = self.keyboards.get_mut(&mv.id) else {
                continue;
            };
            let to = &mv.to;
            let hash = |s: &str| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit());
            if cur.state != GrantState::On
                || to.state != GrantState::On
                || !hash(&to.sha256)
                || to.sha256.eq_ignore_ascii_case(&cur.sha256)
                || (!same_path(&to.path, &cur.path)
                    && !mv.dev_folder.as_deref().is_some_and(|f| {
                        hideout_registry::dev_folder::path_within(f, &to.path)
                            && hideout_registry::dev_folder::path_within(f, &cur.path)
                    }))
                || is_unc(&to.path)
                || is_unc(&cur.path)
                || !std::path::Path::new(&to.path).is_absolute()
                || !hideout_registry::permission::on_local_fixed_drive(&to.path)
                || !mv.ancestors.iter().any(|(p, h)| cur.allows(p, h))
            {
                continue;
            }
            *cur = to.clone();
        }
        self.revalidate_grant()
    }

    /// The user's Allow (and the hub's start): sets what module `id` holds. The only way a
    /// module's grants widen while the hub runs (#1178).
    pub fn set_module_grants(&mut self, id: &str, granted: Vec<String>) -> Vec<Out> {
        self.set_module_grants_for(id, granted, "")
    }

    /// [`Router::set_module_grants`] for an Allow on the module build `tag` (its version and
    /// binding in the registry). With no entry yet (adopted into the running hub, #1375) the
    /// Allow is kept for [`Router::apply_early_grants`]; a second one for the same build joins it.
    pub fn set_module_grants_for(&mut self, id: &str, granted: Vec<String>, tag: &str) -> Vec<Out> {
        self.allow_seq += 1;
        self.grant_seq.insert(id.to_string(), self.allow_seq);
        self.note_allowed(id, &granted);
        let mut added = Vec::new();
        match self.modules.get_mut(id) {
            Some(e) => {
                added = granted
                    .iter()
                    .filter(|g| !e.granted.contains(g))
                    .cloned()
                    .collect();
                e.granted = granted;
            }
            None => {
                let mut all = granted;
                if let Some((t, old)) = self.early_grants.get(id) {
                    if t == tag {
                        all.extend(old.iter().cloned());
                    }
                }
                all.sort();
                all.dedup();
                self.early_grants
                    .insert(id.to_string(), (tag.to_string(), all));
            }
        }
        let mut out = self.revalidate_module_grants();
        self.grants_widened(id, added, &mut out);
        out
    }

    /// The program image the user's Allow for `id` was just bound to (the registry's record):
    /// call it before [`Router::set_module_grants_for`]. With a verified-image lookup installed,
    /// only a connection running that very image takes the wider grant while it runs; any
    /// other keeps what it has until it connects again (and passes the launch check).
    pub fn bind_module_grants(&mut self, id: &str, path: &str, sha256: &str) {
        self.grant_image
            .insert(id.to_string(), (path.to_string(), sha256.to_string()));
    }

    /// A module connection's capabilities are read from its grants at `initialize`; they follow
    /// the grants in memory from then on. Narrower always and at once: the calls it makes next
    /// are checked against the narrower grant, and a lease, fact subscription or app watch it
    /// may no longer hold ends (the module is told which subscriptions, `module.grants
    /// {ended}`).
    /// Wider only for a connection whose verified image is the one the Allow was bound to
    /// ([`Router::bind_module_grants`]); without a lookup (tests, lab) every connection. A
    /// bridged connection (§8.2) has no image from `initialize`: it is looked up here, by the
    /// pid the hub started it with, unless its version is withdrawn. The answer serves this
    /// comparison only and isn't kept, so a keyboard grant still never holds for it.
    /// Channels already handed out are ended by [`Router::end_lost_channels`], which follows
    /// this. A call already under way or waiting is checked when it moves on (`take_lease`,
    /// `mark_ready`). What the host services hold for a connection that lost something is
    /// theirs to end ([`Out::ServiceNarrowed`]).
    fn sync_conn_caps(&mut self, out: &mut Vec<Out>) {
        self.widened.clear();
        let verify = self.identity_lookup.is_some();
        let mut changed = Vec::new();
        for (k, c) in self.conns.iter_mut() {
            let Who::Module { id, .. } = &c.who else {
                continue;
            };
            let Some(e) = self.modules.get(id) else {
                continue;
            };
            let full = Caps::parse(&e.granted);
            let have = c.caps.strings();
            if full.strings() == have {
                self.held_back.remove(k);
                continue;
            }
            let widens = full.strings().iter().any(|s| !have.contains(s));
            // Asked at each comparison: the hub records a bridged process after attaching it.
            let bridged = match (&c.origin, self.identity_lookup.as_mut()) {
                (Origin::Bridged(_), Some(look)) if widens && !c.revoked => look(id, c.pid),
                _ => None,
            };
            let image = self.identities.get(k).or(bridged.as_ref());
            let same_image = || match (image, self.grant_image.get(id)) {
                (Some((path, sha)), Some((bound, bound_sha))) => {
                    !sha.is_empty()
                        && sha.eq_ignore_ascii_case(bound_sha)
                        && hideout_registry::keyboard::same_path(path, bound)
                }
                _ => false,
            };
            let caps = if !widens || !verify || same_image() {
                if widens {
                    self.widened.push(*k);
                }
                self.held_back.remove(k);
                full
            } else {
                if self.held_back.get(k) != Some(&full.strings()) {
                    self.held_back.insert(*k, full.strings());
                    log::info!(
                        "permissions: {id}: a running instance is not the program the Allow is for; it gets the new grant at its next start"
                    );
                }
                Caps(
                    full.0
                        .into_iter()
                        .filter(|c| have.contains(&c.to_string()))
                        .collect(),
                )
            };
            let now = caps.strings();
            if now != have {
                if !self.services.is_empty() && have.iter().any(|s| !now.contains(s)) {
                    out.push(Out::ServiceNarrowed(*k));
                }
                c.caps = caps;
                changed.push(*k);
            }
        }
        self.end_lost_leases(&changed, out);
        self.end_lost_subs(&changed, out);
    }

    /// Ends the handed-out channels that may no longer be held, after what apps are allowed
    /// narrowed (§8.4): an app's whose `channel.open` is no longer allowed, whether or not it
    /// still has a connection to the hub, and any whose provider may no longer offer it. A
    /// program outside Hideout loses what it may open at Forget ([`Router::forget_tool`]).
    fn end_lost_channels(&mut self, out: &mut Vec<Out>) {
        self.end_channels(
            |r, h| {
                let may_open = match &h.consumer {
                    Consumer::App(id) => r
                        .modules
                        .get(id)
                        .is_some_and(|m| Caps::parse(&m.granted).opens(&h.module, &h.channel)),
                    Consumer::Tool(_) | Consumer::Panels => true,
                };
                !may_open || !r.still_offers(h.provider, &h.module, &h.channel)
            },
            out,
        );
    }

    /// Takes the handed-out channels `gone` picks off the list and tells each one's provider
    /// (`channel.closed`, §8.4).
    fn end_channels(&mut self, gone: impl Fn(&Self, &Handed) -> bool, out: &mut Vec<Out>) {
        let mut handed = std::mem::take(&mut self.handed);
        for h in handed.take(|h| gone(self, h)) {
            channel_closed_to(h.provider, &h.channel, h.pid, out);
        }
        self.handed = handed;
    }

    /// Ends the fact subscriptions and app watches the connections in `changed` no longer hold
    /// a permission for, after their grant narrowed. A connection that is not v1 is told which
    /// subscriptions ended (`module.grants {added: [], ended}`).
    fn end_lost_subs(&mut self, changed: &[ConnId], out: &mut Vec<Out>) {
        if changed.is_empty() {
            return;
        }
        let conns = &self.conns;
        let mut ended: BTreeMap<ConnId, Vec<u64>> = BTreeMap::new();
        self.subs.retain(|n, (owner, pattern)| {
            if !changed.contains(owner) {
                return true;
            }
            let grant = conns[owner].caps.kept();
            let keep = grant.can_subscribe(pattern) || watches_app(&grant, pattern);
            if !keep {
                ended.entry(*owner).or_default().push(*n);
            }
            keep
        });
        for c in changed {
            let grant = conns[c].caps.kept();
            if let Some(w) = self.app_watches.get_mut(c) {
                w.retain(|label, _| watches_app(&grant, &format!("{}{label}", apps::RUNNING)));
            }
        }
        if ended.is_empty() {
            return;
        }
        for (c, mut subs) in ended {
            subs.sort_unstable();
            if !matches!(
                self.conns[&c].who,
                Who::Module { v1: true, .. } | Who::Tool { v1: true, .. }
            ) {
                out.push(Out::Send(
                    c,
                    json!({"jsonrpc": "2.0", "method": hideout_contract::messages::MODULE_GRANTS,
                           "params": {"added": [], "ended": subs}}),
                ));
            }
        }
        self.demand_sync(out);
    }

    /// `module.grants {added}` (§8.8, v1.22) to the connections of module `id` the Allow just
    /// widened ([`Router::sync_conn_caps`]): a call that was denied can be sent again. Nothing
    /// is sent when nothing was added, to another module, or to a v1 connection (its wire has
    /// no such message).
    fn grants_widened(&mut self, id: &str, mut added: Vec<String>, out: &mut Vec<Out>) {
        let mut conns = std::mem::take(&mut self.widened);
        added.sort();
        added.dedup();
        if added.is_empty() {
            return;
        }
        out.push(Out::Widened(id.to_string()));
        conns.retain(|c| {
            self.conns
                .get(c)
                .is_some_and(|c| matches!(&c.who, Who::Module { id: m, v1: false, .. } if m == id))
        });
        conns.sort();
        for c in conns {
            out.push(Out::Send(
                c,
                json!({"jsonrpc": "2.0", "method": hideout_contract::messages::MODULE_GRANTS,
                       "params": {"added": added}}),
            ));
        }
    }

    /// The router just learnt module `id` (build `tag`): an Allow kept for it joins what its
    /// entry holds, if it was given for this very build. Otherwise it is dropped.
    pub fn apply_early_grants(&mut self, id: &str, tag: &str) -> Vec<Out> {
        let Some((t, early)) = self.early_grants.remove(id) else {
            return Vec::new();
        };
        if t != tag {
            log::info!("permissions: {id}: an Allow kept for another build of it was dropped");
            return Vec::new();
        }
        let mut added = Vec::new();
        if let Some(e) = self.modules.get_mut(id) {
            added = early
                .iter()
                .filter(|g| !e.granted.contains(g))
                .cloned()
                .collect();
            e.granted.extend(early);
            e.granted.sort();
            e.granted.dedup();
        }
        let mut out = self.revalidate_module_grants();
        self.grants_widened(id, added, &mut out);
        out
    }

    /// The count of Allows so far: note it before reading `inventory.json`, then narrow with
    /// [`Router::narrow_module_grants_read_at`].
    pub fn allow_seq(&self) -> u64 {
        self.allow_seq
    }

    /// Turn off (§6.4): drops `items` (all for `None`) from what `id` holds in memory at once,
    /// before any file is written. Routes through them go, leases through them end `revoked`.
    /// "All" leaves an item with no switch as it is, as the saved record does (#1534).
    pub fn drop_module_grants(&mut self, id: &str, items: Option<&[String]>) -> Vec<Out> {
        let goes = |g: &String| items.map_or_else(|| has_switch(g), |w| w.contains(g));
        let off: Vec<String> = match items {
            Some(w) => w.to_vec(),
            None => self.module_grants(id).into_iter().filter(goes).collect(),
        };
        self.note_turned_off(id, &off);
        if let Some(e) = self.modules.get_mut(id) {
            e.granted.retain(|g| !goes(g));
        }
        if let Some((_, g)) = self.early_grants.get_mut(id) {
            g.retain(|x| !goes(x));
            if items.is_none() && g.is_empty() {
                self.early_grants.remove(id);
            }
        }
        self.revalidate_module_grants()
    }

    /// What a change of `inventory.json` made by anyone may do to a module's grants: only
    /// narrow them. `effective = in_memory ∩ file`; an item in the file that memory does not
    /// hold is ignored (logged) until the user's Allow or the next hub start. A module missing
    /// from `files` lost everything.
    pub fn narrow_module_grants(&mut self, files: &HashMap<String, Vec<String>>) -> Vec<Out> {
        self.narrow_module_grants_read_at(files, u64::MAX)
    }

    /// [`Router::narrow_module_grants`] for `files` read when [`Router::allow_seq`] was `seq`:
    /// a module whose Allow came after that read keeps what it holds (the read is older than
    /// the Allow; the Allow's own file write brings the next pass). Grants kept for a module
    /// not learnt yet are narrowed the same way, and go when the file no longer has the module.
    pub fn narrow_module_grants_read_at(
        &mut self,
        files: &HashMap<String, Vec<String>>,
        seq: u64,
    ) -> Vec<Out> {
        let newer = |m: &HashMap<String, u64>, id: &str| m.get(id).is_some_and(|n| *n > seq);
        self.early_grants.retain(|id, (_, held)| {
            if newer(&self.grant_seq, id) {
                return true;
            }
            match files.get(id) {
                Some(file) => {
                    held.retain(|g| file.contains(g));
                    !held.is_empty()
                }
                None => false,
            }
        });
        for (id, e) in self.modules.iter_mut() {
            if newer(&self.grant_seq, id) {
                continue;
            }
            let file = files.get(id).map(Vec::as_slice).unwrap_or(&[]);
            let extra: Vec<&String> = file.iter().filter(|f| !e.granted.contains(f)).collect();
            if !extra.is_empty() && e.registered_version.is_some() {
                // Also the normal Allow: the file is written before the router is told, and
                // the watch may read it in between. Either way the router widens only by the
                // user's Allow (or the next start), never by the file.
                log::info!(
                    "permissions: {id}: inventory.json lists {extra:?} that the hub has not recorded as allowed; not used until the user's Allow is recorded"
                );
            }
            e.granted.retain(|g| file.contains(g));
        }
        self.revalidate_module_grants()
    }

    /// What module `id` holds in memory.
    pub fn module_grants(&self, id: &str) -> Vec<String> {
        self.modules
            .get(id)
            .map(|e| e.granted.clone())
            .unwrap_or_default()
    }

    /// Whether an Allow of at least one item is kept for module `id`, not learnt yet.
    pub fn keeps_grants(&self, id: &str) -> bool {
        self.early_grants
            .get(id)
            .is_some_and(|(_, held)| !held.is_empty())
    }

    /// Routes, fact ownership, leases and channels follow the grants now in memory.
    fn revalidate_module_grants(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        let before = self.route_set();
        self.drop_disallowed_routes();
        // Before routes come back: it settles which instances an Allow widens.
        self.sync_conn_caps(&mut out);
        self.end_lost_channels(&mut out);
        self.clear_lost_facts(&mut out);
        self.restore_wanted();
        self.publish_changed_provides(&before, &mut out);
        self.end_unrouted_leases(
            |r, provider| {
                r.modules
                    .get(provider)
                    .is_some_and(|m| m.registered_version.is_some())
            },
            &mut out,
        );
        self.sync_lease_holders(&mut out);
        self.sync_secrets_access(&mut out);
        self.gaming_sync(&mut out);
        out
    }

    /// Drops the routes the grants no longer carry. A pattern its module's `provide:` no longer
    /// covers is kept in `wanted`, so the user's Allow brings the route back without the module
    /// registering again.
    fn drop_disallowed_routes(&mut self) {
        let ungranted: Vec<(String, String)> = self
            .routes
            .iter()
            .filter(|r| {
                self.modules
                    .get(&r.module)
                    .is_some_and(|m| !Caps::parse(&m.granted).provides(&r.pattern))
            })
            .map(|r| (r.module.clone(), r.pattern.clone()))
            .collect();
        self.revalidate_routes();
        for (module, pattern) in ungranted {
            // The keyboard grant carries its areas without a `provide:`.
            if self
                .routes
                .iter()
                .any(|r| r.module == module && r.pattern == pattern)
            {
                continue;
            }
            let wanted = self.wanted.entry(module).or_default();
            if !wanted.contains(&pattern) {
                wanted.push(pattern);
            }
        }
    }

    fn route_set(&self) -> BTreeSet<(String, String)> {
        self.routes
            .iter()
            .map(|r| (r.module.clone(), r.pattern.clone()))
            .collect()
    }

    /// `module.<id>.provides` of each module whose routes differ from `before`.
    fn publish_changed_provides(
        &mut self,
        before: &BTreeSet<(String, String)>,
        out: &mut Vec<Out>,
    ) {
        let now = self.route_set();
        let changed: BTreeSet<&String> = before.symmetric_difference(&now).map(|r| &r.0).collect();
        for module in changed {
            self.publish_provides(module, out);
        }
    }

    /// Whether no route of `provider` covers `method`.
    fn unrouted(&self, provider: &str, method: &str) -> bool {
        !self
            .routes
            .iter()
            .any(|r| r.module == provider && covers(&r.pattern, method))
    }

    /// Whether `provider` has no route for `method` and may not provide it any more. One that
    /// only registered again without the method still may.
    fn provider_lost(&self, provider: &str, method: &str) -> bool {
        self.unrouted(provider, method)
            && self
                .modules
                .get(provider)
                .is_some_and(|m| !self.may_provide(provider, &Caps::parse(&m.granted), method))
    }

    /// Whether the keyboard grant of `id` is on here now, whatever the file says.
    pub fn holds_keyboard(&self, id: &str) -> bool {
        self.keyboards
            .get(id)
            .is_some_and(|g| g.state == hideout_registry::keyboard::GrantState::On)
    }

    /// Turns the grant of `id` off in memory at once, before any file is written (a revoke must
    /// not wait for the disk). Returns the notices for the leases that ended.
    pub fn drop_keyboard_grant(&mut self, id: &str) -> Vec<Out> {
        if let Some(g) = self.keyboards.get_mut(id) {
            g.state = hideout_registry::keyboard::GrantState::Off;
            g.path.clear();
            g.sha256.clear();
        }
        self.revalidate_grant()
    }

    /// [`Router::drop_keyboard_grant`] on the strength of a read of the file made when
    /// [`Router::allow_seq`] was `seq`: a grant allowed since stays.
    pub fn drop_keyboard_grant_read_at(&mut self, id: &str, seq: u64) -> Vec<Out> {
        if self.keyboard_allowed_since(id, seq) {
            return Vec::new();
        }
        self.drop_keyboard_grant(id)
    }

    /// Drops the routes the grant no longer carries and ends the leases of a legacy module that
    /// lost its routes (a lease was handed out for an area that is now closed).
    fn revalidate_grant(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        let before = self.route_set();
        self.drop_disallowed_routes();
        self.restore_wanted();
        self.publish_changed_provides(&before, &mut out);
        // A lease ends when no route of the legacy module covers the method it came from any
        // more: losing one area closes that area's leases, not only losing every route (L3b).
        self.end_unrouted_leases(|_, provider| provider == LEGACY_FOXGLOVE_ID, &mut out);
        self.sync_lease_holders(&mut out);
        self.gaming_sync(&mut out);
        out
    }

    /// Gives each module back the patterns kept in `wanted` that its grants carry now, when
    /// it is connected, ready and nobody else holds them.
    fn restore_wanted(&mut self) {
        let mut ids: Vec<String> = self.wanted.keys().cloned().collect();
        ids.sort();
        for m in ids {
            self.restore_wanted_of(&m);
        }
    }

    fn restore_wanted_of(&mut self, m: &str) {
        let Some(conn) = self.ready_conn(m) else {
            return;
        };
        let Some(asked) = self.wanted.get(m).cloned() else {
            return;
        };
        let Some(entry) = self.modules.get(m) else {
            return;
        };
        // An instance held back from an Allow gets what it added at its next start.
        let caps = if self.held_back.contains_key(&conn) {
            self.conns[&conn].caps.clone()
        } else {
            Caps::parse(&entry.granted)
        };
        // Only a module that isn't adopted takes a route over here, as when it registers.
        let takes_over = entry.registered_version.is_none();
        for p in asked {
            let gives_way = |r: &Route| takes_over && legacy_gives_way(r, m);
            let held = self
                .routes
                .iter()
                .any(|r| overlap(&r.pattern, &p) && !gives_way(r));
            if !held && self.may_provide(m, &caps, &p) {
                self.routes
                    .retain(|r| !(gives_way(r) && overlap(&r.pattern, &p)));
                self.routes.push(Route {
                    pattern: p,
                    module: m.into(),
                });
            }
        }
    }

    /// Whether a registered adopted module would provide `pattern` if the user also allowed
    /// `provide:<pattern>`: every other test of [`Self::may_provide`] passes (#1238).
    fn rejected_by_provide_alone(&self, module: &str, pattern: &str) -> bool {
        let Some(entry) = self.modules.get(module) else {
            return false;
        };
        let mut granted = entry.granted.clone();
        // A held grant, a wildcard such as `provide:x.*` included, means the grant is not what
        // keeps the method out.
        if entry.registered_version.is_none() || Caps::parse(&granted).provides(pattern) {
            return false;
        }
        granted.push(format!("provide:{pattern}"));
        self.may_provide(module, &Caps::parse(&granted), pattern)
    }

    /// Whether `pattern` would be provided by the legacy module if only the keyboard grant held:
    /// every other test of [`Self::may_provide`] passes and the grant does not hold now.
    fn rejected_by_grant_alone(&self, module: &str, pattern: &str) -> bool {
        let Some(entry) = self.modules.get(module) else {
            return false;
        };
        entry.registered_version.is_some()
            && module == LEGACY_FOXGLOVE_ID
            && GRANT_AREAS.iter().any(|a| covers(a, pattern))
            && !HUB_OWNED.iter().any(|a| overlap(a, pattern))
            && self
                .methods_decl
                .get(module)
                .is_some_and(|d| d.iter().any(|d| covers(d, pattern)))
            && entry.catalog_provide.is_none()
            && !never_name(pattern)
            && !self.grant_holds(module)
            && !self.assigned_elsewhere_by(module, pattern, true)
    }

    /// Safe mode on or off (§7.10): the `initialize` result's `safe_mode` and the fact
    /// `hub.safe_mode`. **Start normally** turns it off without a hub restart.
    pub fn set_safe_mode(&mut self, on: bool) -> Vec<Out> {
        self.settings.safe_mode = on;
        self.publish("hub.safe_mode", json!(on))
    }

    /// Where gaming stands now: whether compute is held ([`crate::gaming::holds_compute`]) and the
    /// reason to show ([`crate::gaming::derive`]).
    pub fn gaming(&self) -> crate::gaming::View {
        let r = self.gaming_reading();
        crate::gaming::View {
            on: r.on,
            why: r.why,
        }
    }

    /// The whole reading: [`Self::gaming`] plus whether the hub can see games and the games' names.
    pub fn gaming_reading(&self) -> crate::gaming::Reading {
        let (running, set_aside) =
            crate::gaming::split_games(&self.gaming_procs, &self.gaming_aside);
        crate::gaming::Reading::new(self.gaming_inputs(&running, &set_aside), running, set_aside)
    }

    /// A module that wrote `keyboard.game_mode` and has no connection left takes its word back:
    /// the value is unknown, not off, so a reconnect never brings an old layer back (the
    /// hint). No reason is needed: gaming follows the fact at once.
    fn clear_game_layer_of(&mut self, id: &str, out: &mut Vec<Out>) {
        use crate::gaming::KEYBOARD_FACT;
        if self.fact_writers.get(KEYBOARD_FACT).map(String::as_str) == Some(id) {
            self.fact_writers.remove(KEYBOARD_FACT);
            self.set_fact(KEYBOARD_FACT, Value::Null, out);
        }
    }

    /// The user's own Gaming mode toggle (`[gaming] on`), as last set.
    pub fn gaming_toggle(&self) -> bool {
        self.gaming_toggle
    }

    fn gaming_inputs(&self, running: &[String], set_aside: &[String]) -> crate::gaming::Inputs {
        use crate::gaming::KEYBOARD_FACT;
        crate::gaming::Inputs {
            toggle: self.gaming_toggle,
            keyboard_game_mode: self.facts.get(KEYBOARD_FACT) == Some(&json!(true)),
            // `fact_owners` holds only the routes of connected modules: a module's routes go
            // with its last connection, though its cached facts stay.
            keyboard_owner_live: self
                .fact_owners
                .iter()
                .any(|r| key_matches(&r.pattern, KEYBOARD_FACT)),
            game_running: !running.is_empty(),
            set_aside: running.is_empty() && !set_aside.is_empty(),
            check: self.gaming_check,
        }
    }

    /// Sets every game that runs now aside until its process exits. The names that were holding
    /// are returned, for the log.
    fn gaming_set_aside_all(&mut self) -> Vec<String> {
        let (holding, _) = crate::gaming::split_games(&self.gaming_procs, &self.gaming_aside);
        self.gaming_aside
            .extend(self.gaming_procs.iter().map(crate::gaming::Proc::id));
        holding
    }

    /// The user's click on **Gaming mode** (or the saved setting at start). On: gaming is on
    /// until the user turns it off; what was set aside stays set aside. Off: the toggle goes, and
    /// every game that runs now is set aside until its process exits, so one click always turns
    /// the hold off (the keyboard layer holds nothing, so there is nothing to override there).
    /// The caller saves `[gaming] on`.
    pub fn set_gaming_toggle(&mut self, on: bool) -> Vec<Out> {
        self.gaming_toggle = on;
        if !on {
            self.gaming_set_aside_all();
        }
        let mut out = Vec::new();
        self.gaming_sync(&mut out);
        out
    }

    /// The user's **I'm not gaming**: every game that runs now is set aside until its own process
    /// exits. Nothing is saved, and the toggle is not touched: while it is on, it still holds. A
    /// game that starts later, or the same game started again, holds again.
    pub fn set_gaming_not_gaming(&mut self) -> Vec<Out> {
        let set = self.gaming_set_aside_all();
        let mut out = Vec::new();
        if !set.is_empty() {
            out.push(Out::Log(format!(
                "Gaming mode: \"I'm not gaming\" from the tray (set aside: {})",
                set.join(", ")
            )));
        }
        self.gaming_sync(&mut out);
        out
    }

    /// The app watch is about to report: until its first scan the check is unknown
    /// ([`crate::gaming::Check::Checking`]). Called once, where the watch is started; a hub that
    /// never watches games never calls it and reads `ok`.
    pub fn set_gaming_watch_expected(&mut self) -> Vec<Out> {
        self.set_gaming_check(crate::gaming::Check::Checking)
    }

    /// The app watch's answer (v1.42): the game processes that run now, in start order, with
    /// their names. The first one ends the check. A process that is gone is no longer set aside;
    /// a new one (the same game started again, a new id or creation time) holds again.
    pub fn set_gaming_games(&mut self, procs: Vec<crate::gaming::Proc>) -> Vec<Out> {
        self.gaming_check = crate::gaming::Check::Ok;
        self.gaming_procs = procs;
        self.gaming_aside
            .retain(|id| self.gaming_procs.iter().any(|p| p.id() == *id));
        let mut out = Vec::new();
        self.gaming_sync(&mut out);
        out
    }

    /// The app watch ended or could not start: games can't be seen, so none is known to run,
    /// and nothing set aside is kept. The check reads `unavailable`, not off.
    pub fn set_gaming_watch_ended(&mut self) -> Vec<Out> {
        self.gaming_procs.clear();
        self.gaming_aside.clear();
        self.set_gaming_check(crate::gaming::Check::Unavailable)
    }

    fn set_gaming_check(&mut self, check: crate::gaming::Check) -> Vec<Out> {
        self.gaming_check = check;
        let mut out = Vec::new();
        self.gaming_sync(&mut out);
        out
    }

    /// A game runs, or none does, with no names: the older one-bool answer, a game being the one
    /// process. Tests and callers that know no more use it.
    pub fn set_gaming_game(&mut self, running: bool) -> Vec<Out> {
        self.set_gaming_game_named(running, None)
    }

    /// [`Self::set_gaming_game`] with the game's exe file name, for the change log. Any path
    /// part is cut off here too; the name is never shown anywhere else.
    pub fn set_gaming_game_named(&mut self, running: bool, name: Option<String>) -> Vec<Out> {
        let exe: String = name
            .as_deref()
            .and_then(|n| n.rsplit(['\\', '/']).next())
            .unwrap_or("")
            .chars()
            .take(64)
            .collect();
        // One process with a fixed identity: it ends when the bool goes false.
        self.set_gaming_games(if running {
            vec![crate::gaming::Proc {
                pid: 1,
                created: 1,
                name: if exe.is_empty() {
                    "a game".into()
                } else {
                    exe.clone()
                },
                exe,
            }]
        } else {
            Vec::new()
        })
    }

    /// Publishes `hub.gaming`, `hub.gaming.why` and `hub.gaming.games` when what
    /// [`Self::gaming`] says changed.
    fn gaming_sync(&mut self, out: &mut Vec<Out>) {
        let v = self.gaming_reading();
        self.gaming_log(&v, out);
        self.set_fact(crate::gaming::FACT, json!(v.on), out);
        let why = v.why.map_or(Value::Null, |w| json!(w.token()));
        self.set_fact(crate::gaming::WHY_FACT, why, out);
        self.set_fact(crate::gaming::GAMES_FACT, v.games_fact(), out);
    }

    /// The gaming change log: one line when (on, why) changed, one when the keyboard layer
    /// appears as a hint only, one when the check changes. Nothing for a recompute that changed
    /// none, and nothing per fact read. Why the flag flipped is otherwise lost (#1987).
    fn gaming_log(&mut self, v: &crate::gaming::Reading, out: &mut Vec<Out>) {
        let i = self.gaming_inputs(&v.running, &v.set_aside);
        let (was_on, was_why, since) = self.gaming_logged;
        if (v.on, v.why) != (was_on, was_why) && (v.on || was_on) {
            let line = if v.on {
                let game = self
                    .gaming_procs
                    .iter()
                    .find(|p| !self.gaming_aside.contains(&p.id()))
                    .map(|p| p.exe.as_str())
                    .filter(|n| !n.is_empty());
                format!(
                    "gaming: on (why={}; game={}; inputs: toggle={} game={} keyboard_layer={} owner_live={})",
                    v.why.map_or("none", |w| w.token()),
                    game.unwrap_or("none"),
                    i.toggle,
                    i.game_running,
                    i.keyboard_game_mode,
                    i.keyboard_owner_live
                )
            } else {
                format!(
                    "gaming: off (was {} for {}s)",
                    was_why.map_or("none", |w| w.token()),
                    since.elapsed().as_secs()
                )
            };
            out.push(Out::Log(line));
        }
        if (v.on, v.why) != (was_on, was_why) {
            self.gaming_logged = (v.on, v.why, std::time::Instant::now());
        }
        let layer = i.keyboard_counts();
        if layer && !self.gaming_logged_layer && !v.on {
            out.push(Out::Log(
                "gaming: keyboard layer GAME seen (hint only, nothing held)".into(),
            ));
        }
        self.gaming_logged_layer = layer;
        if v.check != self.gaming_logged_check {
            out.push(Out::Log(format!(
                "gaming: the game check is now {} (was {})",
                v.check.token(),
                self.gaming_logged_check.token()
            )));
            self.gaming_logged_check = v.check;
        }
    }

    /// Whether Hideout starts at sign-in changed (or is first known): the fact
    /// `module.<id>.starts_at_sign_in` of every running module follows. A module that becomes
    /// ready later gets the current value then.
    pub fn set_starts_at_sign_in(&mut self, on: bool) -> Vec<Out> {
        self.starts_at_sign_in = on;
        let running: Vec<String> = self
            .facts
            .iter()
            .filter(|(_, v)| v.as_str() == Some("running"))
            .filter_map(|(k, _)| {
                k.strip_prefix("module")?
                    .strip_prefix('.')?
                    .strip_suffix(".state")
            })
            .map(str::to_string)
            .collect();
        let mut out = Vec::new();
        for id in running {
            self.set_fact(
                &format!("module.{id}.starts_at_sign_in"),
                json!(on),
                &mut out,
            );
        }
        out
    }

    /// The display names of the apps running now, and of those among them that were told
    /// Hideout starts at sign-in. A told app remembers it (`[signin]`), so the second list is
    /// what the next sign-in will do.
    pub fn apps_at_sign_in(&self) -> (Vec<String>, Vec<String>) {
        let mut now = Vec::new();
        let mut told = Vec::new();
        for (k, v) in &self.facts {
            let Some(id) = k
                .strip_prefix("module.")
                .and_then(|r| r.strip_suffix(".state"))
            else {
                continue;
            };
            if v.as_str() != Some("running") {
                continue;
            }
            let name = hideout_contract::module::display_name(
                self.modules.get(id).map_or(id, |m| m.name.as_str()),
                "An app",
            );
            if self.facts.get(&format!("module.{id}.starts_at_sign_in")) == Some(&json!(true)) {
                told.push(name.clone());
            }
            now.push(name);
        }
        now.sort();
        told.sort();
        (now, told)
    }

    /// How many wire faults (§8.1 frame-too-large) module `id` has caused; the supervisor counts
    /// each as one crash (§7.7).
    pub fn module_faults(&self, id: &str) -> u32 {
        self.faults.get(id).copied().unwrap_or(0)
    }

    /// Whether `id` is a request of `conn` still waiting for its answer (§8.1).
    fn in_flight(&self, conn: ConnId, id: &Value) -> bool {
        self.pending.values().any(|p| {
            matches!(&p.waiter, Waiter::Caller(c, i) | Waiter::Channel { caller: c, id: i, .. }
                if *c == conn && i == id)
        }) || self.queue.iter().any(|q| q.caller == conn && q.id == *id)
            || self
                .host_calls
                .values()
                .any(|h| h.caller == conn && h.id == *id)
    }

    /// Records a call the provider now holds, counting it when it has a slot.
    fn add_pending(&mut self, key: (ConnId, i64), p: Pending) {
        if let Some(who) = &p.slot {
            *self.slots.entry((key.0, who.clone())).or_default() += 1;
            *self.provider_load.entry(key.0).or_default() += 1;
        }
        self.pending.insert(key, p);
    }

    /// Takes a pending call out, releasing its slot. Every removal goes through here.
    fn take_pending(&mut self, key: &(ConnId, i64)) -> Option<Pending> {
        let p = self.pending.remove(key)?;
        if let Some(who) = &p.slot {
            let k = (key.0, who.clone());
            if let Some(n) = self.slots.get_mut(&k) {
                *n -= 1;
                if *n == 0 {
                    self.slots.remove(&k);
                }
            }
            if let Some(n) = self.provider_load.get_mut(&key.0) {
                *n -= 1;
                if *n == 0 {
                    self.provider_load.remove(&key.0);
                }
            }
        }
        Some(p)
    }

    /// Whether `method` from caller `who` may be forwarded to `provider` now (#1156): under the
    /// per-caller and the provider-wide in-flight caps. A `.release` is exempt: giving a lease
    /// back must never be refused, and it is cheap (§8.5).
    fn admits(&self, provider: ConnId, who: &str, method: &str) -> bool {
        method.ends_with(".release")
            || (self
                .slots
                .get(&(provider, who.to_string()))
                .copied()
                .unwrap_or(0)
                < MAX_INFLIGHT_PER_CALLER
                && self.provider_load.get(&provider).copied().unwrap_or(0)
                    < MAX_INFLIGHT_PER_PROVIDER)
    }

    /// The earliest deadline of a pending call, for the driver's timer.
    pub fn next_deadline(&self) -> Option<Instant> {
        let p = self.pending.values().map(|p| p.deadline);
        let q = self.queue.iter().map(|q| q.deadline);
        let h = self.host_calls.values().map(|h| h.deadline);
        p.chain(q).chain(h).chain(self.hub_queue_deadline()).min()
    }

    /// Fails every call past its deadline with error 4 (§8.1).
    pub fn tick(&mut self, now: Instant) -> Vec<Out> {
        self.last_now = now;
        let mut out = Vec::new();
        let late: Vec<(ConnId, i64)> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(k, _)| *k)
            .collect();
        for k in late {
            if let Some(p) = self.take_pending(&k) {
                self.fail(p.waiter, code::TIMEOUT, "timeout", None, &mut out);
            }
        }
        while let Some(i) = self.queue.iter().position(|q| q.deadline <= now) {
            let q = self.queue.remove(i).unwrap();
            out.push(Out::Send(
                q.caller,
                error(&q.id, code::TIMEOUT, "timeout", None),
            ));
        }
        self.expire_hub_queue(Some(now), None, &mut out);
        // The panel host draws only on the hub's frames; a hub that never takes its answer
        // (closed for good) fails the call like any provider.
        let mut late: Vec<u64> = self
            .host_calls
            .iter()
            .filter(|(_, h)| h.deadline <= now)
            .map(|(k, _)| *k)
            .collect();
        late.sort_unstable();
        for k in late {
            let h = self.host_calls.remove(&k).unwrap();
            out.push(Out::Send(
                h.caller,
                error(&h.id, code::TIMEOUT, "timeout", None),
            ));
        }
        out
    }

    /// The panel host's answer to an [`Out::AssetPut`] (§5.3): `{}`, or the refusal as error
    /// −32602 with the §15 id in `data.id` and the message in `data.reason`. It goes to the
    /// module that called. An answer nobody waits for (late, or the module is gone) is dropped.
    pub fn host_answer(
        &mut self,
        call: u64,
        result: Result<Value, hideout_contract::error::Error>,
    ) -> Vec<Out> {
        let Some(h) = self.host_calls.remove(&call) else {
            log::debug!("router: a panel host answer nobody waits for (call {call})");
            return Vec::new();
        };
        let reply = match result {
            Ok(v) => ok(&h.id, v),
            Err(e) => json!({"jsonrpc": "2.0", "id": h.id, "error": {
                "code": code::INVALID_PARAMS,
                "message": "invalid params",
                "data": {"id": e.id(), "reason": e.message},
            }}),
        };
        vec![Out::Send(h.caller, reply)]
    }

    fn fail(
        &mut self,
        waiter: Waiter,
        code: i64,
        message: &str,
        reason: Option<&str>,
        out: &mut Vec<Out>,
    ) {
        let e = |id: &Value| error(id, code, message, reason);
        match waiter {
            Waiter::Caller(c, id) | Waiter::Channel { caller: c, id, .. } => {
                out.push(Out::Send(c, e(&id)))
            }
            Waiter::Host {
                module, channel, ..
            } => out.push(Out::HostChannel {
                module,
                channel,
                result: Err(e(&Value::Null)["error"].clone()),
            }),
            Waiter::Hub(tag) => out.push(Out::HubResult {
                tag,
                result: Err(e(&Value::Null)["error"].clone()),
            }),
            Waiter::Gone => {}
        }
    }

    /// A connection ended: everything it held ends with it (§8.5).
    pub fn disconnect(&mut self, conn: ConnId) -> Vec<Out> {
        let mut out = Vec::new();
        let Some(c) = self.conns.remove(&conn) else {
            return out;
        };
        // Its network streams end with it (§8.10, v1.12).
        if !self.services.is_empty() {
            out.push(Out::ServiceGone(conn));
        }
        let had_subs = self.subs.len();
        self.subs.retain(|_, (owner, _)| *owner != conn);
        let mut lost_subs = self.subs.len() != had_subs;
        self.identities.remove(&conn);
        self.held_back.remove(&conn);
        // Its app watches end with it (§8.12, v1.13).
        self.app_watches.remove(&conn);
        // Leases it held end: tell each provider (§8.5).
        let held: Vec<(String, String)> = self
            .leases
            .iter()
            .filter(|(_, l)| l.holder == conn)
            .map(|(k, _)| k.clone())
            .collect();
        for k in held {
            self.leases.remove(&k);
            self.lease_closed(&k.0, &k.1, "disconnect", &mut out);
        }
        self.queue.retain(|q| q.caller != conn);
        self.host_calls.retain(|_, h| h.caller != conn);
        // The pipes it made are gone with it: nothing is left to end, and a later notice must
        // not name a process id Windows may have given to another program.
        self.handed.provider_gone(conn);
        // Calls this connection was answering fail with error 2; its own calls are dropped.
        let keys: Vec<(ConnId, i64)> = self.pending.keys().copied().collect();
        for k in keys {
            if k.0 == conn {
                let p = self.take_pending(&k).unwrap();
                self.fail(p.waiter, code::DISCONNECTED, "disconnected", None, &mut out);
            } else if matches!(&self.pending[&k].waiter,
                Waiter::Caller(c, _) | Waiter::Channel { caller: c, .. } if *c == conn)
            {
                // The provider still runs it: a counted call stays as a tombstone until the
                // provider answers or the deadline passes (#1156 review).
                if self.pending[&k].slot.is_some() {
                    self.pending.get_mut(&k).unwrap().waiter = Waiter::Gone;
                } else {
                    self.take_pending(&k);
                }
            }
        }
        if let Who::Module { id, .. } = c.who {
            // The lists this connection reported go with it, even when a swap's new instance
            // already holds the module (it names its own).
            if self.local_holders_by.get(&id).map(|b| b.0) == Some(conn) {
                self.local_holders_by.remove(&id);
                self.local_holders.remove(&id);
            }
            // Another connection may already hold the module (a swap's new instance).
            if self.demand_conn.get(&id) == Some(&conn) {
                // The instance that was told leaves: the other one, if any, is told afresh.
                self.demand_conn.remove(&id);
                self.demand_sent.retain(|k, _| k.0 != id);
            }
            lost_subs = true;
            if self.module_conn(&id).is_none() {
                self.demand_conn.remove(&id);
                self.routes.retain(|r| r.module != id);
                self.fact_owners.retain(|r| r.module != id);
                self.clear_game_layer_of(&id, &mut out);
                self.demand_sent.retain(|k, _| k.0 != id);
                self.wanted.remove(&id);
                self.local_holders.remove(&id);
                self.local_holders_by.remove(&id);
                // What this module held may go to one that was refused it as `taken` (#1135).
                let before = self.route_set();
                self.restore_wanted();
                self.publish_changed_provides(&before, &mut out);
                self.channels.remove(&id);
                self.provider_gone(&id);
                self.publish_provides(&id, &mut out);
                out.push(Out::ModuleGone(id));
            }
        }
        // A closed connection counts as leaving (§8.8, v1.20).
        if lost_subs {
            self.demand_sync(&mut out);
        }
        self.sync_lease_holders(&mut out);
        self.sync_secrets_access(&mut out);
        // The app that owned `keyboard.*` may have been the one that left.
        self.gaming_sync(&mut out);
        out
    }

    /// `facts.demand` (§8.8, v1.20): tell each fact owner when the live subscriptions that
    /// overlap one of its registered patterns (its own excluded) go from none to some or back.
    /// A count only, never who. `demand_sent` holds what each owner was last told.
    fn demand_sync(&mut self, out: &mut Vec<Out>) {
        let owners: Vec<(String, String)> = self
            .fact_owners
            .iter()
            .map(|r| (r.module.clone(), r.pattern.clone()))
            .collect();
        for (module, pattern) in owners {
            let conn = match self.demand_conn.get(&module) {
                Some(c) if self.conns.contains_key(c) => *c,
                _ => {
                    let Some(c) = self.module_conn(&module) else {
                        continue;
                    };
                    self.demand_conn.insert(module.clone(), c);
                    c
                }
            };
            // The module's own subscriptions, on any of its connections, are not demand.
            let count = self
                .subs
                .values()
                .filter(|(c, p)| {
                    overlap(p, &pattern)
                        && !matches!(self.conns.get(c).map(|x| &x.who),
                            Some(Who::Module { id, .. }) if *id == module)
                })
                .count();
            let key = (module, pattern.clone());
            let was = self.demand_sent.get(&key).copied().unwrap_or(false);
            if (count > 0) != was {
                self.demand_sent.insert(key, count > 0);
                out.push(Out::Send(
                    conn,
                    json!({"jsonrpc": "2.0", "method": "facts.demand",
                           "params": {"pattern": pattern, "subscribers": count}}),
                ));
            }
        }
    }

    /// The hub ended `module`'s run because an accepted catalog revoked its `version` (§12.4;
    /// the registry's `revoked()` names them). Every lease the module holds ends now, and each
    /// provider gets `lease.closed {reason: "revoked"}` once (§8.5); the later disconnect sends
    /// nothing more. The provider of each channel it was handed is told to end it
    /// (`channel.closed`, §8.4), and no channel is handed out to or from any connection of the
    /// module, one being made included: those it has now, and those it makes until
    /// [`Router::lift_revocation`] or [`Router::revocation_ends_at_start`] says otherwise. Those
    /// connections hold no network stream either: the host services end what they hold
    /// ([`Out::ServiceNarrowed`]) and a `net.open` is refused (§8.10, v1.27). The
    /// hub fact `module.<id>.revoked` becomes `{version, reason}` with the catalog's reason
    /// (§7.8, v1.6) until another version of the module connects. Stopping the process stays
    /// with the supervisor.
    pub fn revoke(&mut self, module: &str, version: &str, reason: &str) -> Vec<Out> {
        let mut out = Vec::new();
        self.revoked_apps.insert(module.into(), version.into());
        let conns: Vec<ConnId> = self
            .conns
            .iter()
            .filter(|(_, c)| is_of(c, module))
            .map(|(k, _)| *k)
            .collect();
        for k in &conns {
            if let Some(c) = self.conns.get_mut(k) {
                c.revoked = true;
                // A withdrawn version holds no network stream (§8.10, v1.27).
                if !self.services.is_empty() {
                    out.push(Out::ServiceNarrowed(*k));
                }
            }
        }
        let mut held: Vec<(String, String)> = self
            .leases
            .iter()
            .filter(|(_, l)| conns.contains(&l.holder))
            .map(|(k, _)| k.clone())
            .collect();
        held.sort();
        for k in held {
            self.leases.remove(&k);
            self.lease_closed(&k.0, &k.1, "revoked", &mut out);
        }
        self.end_channels(
            |_, h| matches!(&h.consumer, Consumer::App(id) if id == module),
            &mut out,
        );
        self.set_fact(
            &format!("module.{module}.revoked"),
            json!({"version": version, "reason": reason}),
            &mut out,
        );
        self.sync_lease_holders(&mut out);
        out
    }

    /// An accepted catalog no longer revokes the withdrawn version of `module`: the
    /// connections it makes from now on get channels as usual. Those already refused stay so.
    pub fn lift_revocation(&mut self, module: &str) {
        self.revoked_apps.remove(module);
    }

    /// The hub is about to start `version` of `module`: a revocation of another version, or a
    /// hold ([`Router::hold_channels`]), doesn't reach the connections the new process makes.
    /// A revocation of this very version stays. An older process that has not ended stays as
    /// it was: its connections keep their refusal, and its launch token opens no new one.
    pub fn revocation_ends_at_start(&mut self, module: &str, version: &str) {
        let another = self.revoked_apps.get(module).is_some_and(|v| v != version);
        if another {
            self.revoked_apps.remove(module);
        }
        let held = self.held_apps.remove(module).is_some();
        if held {
            for c in self.conns.values_mut().filter(|c| is_of(c, module)) {
                c.held = true;
            }
        }
        if another || held {
            self.tokens.remove(module);
        }
    }

    /// The apps a revocation is kept for, each with the withdrawn version.
    pub fn revoked_versions(&self) -> Vec<(String, String)> {
        let apps = self.revoked_apps.iter();
        apps.map(|(m, v)| (m.clone(), v.clone())).collect()
    }

    /// An instance of `module` was taken back, and whether the `version` it runs is withdrawn
    /// can't be told yet (§7.9): no channel to or from it until the hub has judged it.
    pub fn hold_channels(&mut self, module: &str, version: Option<String>) {
        self.held_apps.insert(module.into(), version);
    }

    /// The apps held by [`Router::hold_channels`], each with its version when that is known.
    pub fn held_versions(&self) -> Vec<(String, Option<String>)> {
        let apps = self.held_apps.iter();
        apps.map(|(m, v)| (m.clone(), v.clone())).collect()
    }

    /// The hub has judged the held instance of `module`: the hold ends.
    pub fn release_hold(&mut self, module: &str) {
        self.held_apps.remove(module);
        for c in self.conns.values_mut().filter(|c| is_of(c, module)) {
            c.held = false;
        }
    }

    /// Whether `conn` is one of an instance held by [`Router::hold_channels`].
    fn channels_held(&self, conn: ConnId) -> bool {
        self.conns
            .get(&conn)
            .is_some_and(|c| c.held || self.held_apps.keys().any(|module| is_of(c, module)))
    }

    /// `id` left the inventory (#1054): the router drops what it knew of it, as if the hub had
    /// started without it. Its entry, launch token, fault count, declared actions, settings,
    /// secrets and channels go, and every `module.<id>.*` fact is removed (watchers are told).
    /// The registry refuses to remove a running module; a module still connected anyway is
    /// left alone (logged), and the next start forgets it. Saved secrets stay in the store
    /// here (this also runs when the inventory only looks changed); the user's Remove deletes
    /// them with [`Router::forget_secrets`].
    pub fn forget_module(&mut self, id: &str) -> Vec<Out> {
        let mut out = Vec::new();
        if self.module_conn(id).is_some() {
            log::warn!("router: {id} left the inventory but is still connected; kept");
            return out;
        }
        self.end_channels(
            |_, h| matches!(&h.consumer, Consumer::App(a) if a == id),
            &mut out,
        );
        self.modules.remove(id);
        self.early_grants.remove(id);
        self.grant_seq.remove(id);
        self.keyboard_seq.remove(id);
        self.tokens.remove(id);
        self.faults.remove(id);
        self.actions.remove(id);
        self.launches.remove(id);
        self.local_services.remove(id);
        self.settings_decl.remove(id);
        self.secrets_decl.remove(id);
        self.secrets_told.remove(id);
        self.channels_decl.remove(id);
        self.methods_decl.remove(id);
        self.facts_decl.remove(id);
        self.asked_manifest.remove(id);
        self.asked_record.remove(id);
        self.turned_off.remove(id);
        self.asked_at.remove(id);
        self.revoked_apps.remove(id);
        self.held_apps.remove(id);
        self.clear_game_layer_of(id, &mut out);
        self.fact_writers.retain(|_, m| m != id);
        self.triggers.remove(id);
        self.routes.retain(|r| r.module != id);
        self.fact_owners.retain(|r| r.module != id);
        self.demand_sent.retain(|k, _| k.0 != id);
        self.demand_conn.remove(id);
        self.channels.remove(id);
        self.leases.retain(|k, _| k.0 != id);
        self.restart_closes.remove(id);
        self.expire_hub_queue(None, Some(id), &mut out);
        let prefix = format!("module.{id}.");
        let keys: Vec<String> = self
            .facts
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for k in keys {
            self.set_fact(&k, Value::Null, &mut out);
        }
        self.gaming_sync(&mut out);
        out
    }

    /// The user removed `id` from Hideout: every secret saved for it is deleted, so a later
    /// app with the same id starts with none. Its declared names go too, so nothing is stored
    /// under the id again before the inventory watch forgets it. A failure is logged; the
    /// removal stands.
    pub fn forget_secrets(&mut self, id: &str) -> Vec<Out> {
        if let Err(e) = self.try_forget_secrets(id) {
            log::warn!("router: {id}: its saved secrets were not all deleted: {e}");
        }
        Vec::new()
    }

    /// [`Router::forget_secrets`] for a caller that must know whether they were deleted: an
    /// error means some may remain.
    pub fn try_forget_secrets(&mut self, id: &str) -> Result<(), String> {
        self.secrets_decl.remove(id);
        self.secret_store.remove_all(&self.secret_root, id)
    }

    /// Whether the router knows module `id` (from the registry or [`Router::add_module`]).
    pub fn knows_module(&self, id: &str) -> bool {
        self.modules.contains_key(id)
    }

    /// The provider `module`'s last connection ended (§8.5, v1.14): its live leases end with
    /// it. Their holders are not told (a later call naming one answers `lease.unknown`); the
    /// ids are kept for the module's next connection, which gets `lease.closed {reason:
    /// "restart"}` for each at its `module.ready`.
    fn provider_gone(&mut self, module: &str) {
        let mut ended: Vec<String> = self
            .leases
            .keys()
            .filter(|k| k.0 == module)
            .map(|k| k.1.clone())
            .collect();
        if ended.is_empty() {
            return;
        }
        ended.sort();
        self.leases.retain(|k, _| k.0 != module);
        let restart = hideout_contract::lease::reason::RESTART;
        let closes = ended
            .into_iter()
            .map(|l| (l, restart.to_string()))
            .collect();
        self.keep_close(module, closes);
    }

    fn module_conn(&self, id: &str) -> Option<ConnId> {
        self.conns.iter().find_map(|(k, c)| match &c.who {
            Who::Module { id: m, .. } if m == id => Some(*k),
            _ => None,
        })
    }

    fn ready_conn(&self, id: &str) -> Option<ConnId> {
        self.conns.iter().find_map(|(k, c)| match &c.who {
            Who::Module { id: m, ready, .. } if m == id && *ready => Some(*k),
            _ => None,
        })
    }

    /// One line from a connection.
    pub fn receive(&mut self, conn: ConnId, line: &str, now: Instant) -> Vec<Out> {
        let mut out = self.receive_line(conn, line, now);
        self.sync_lease_holders(&mut out);
        // A registration or a grant may have given or taken the keyboard route.
        self.gaming_sync(&mut out);
        out
    }

    /// The name people know a lease's holder by (§8.5, v1.17): a module's display name, hidden
    /// characters dropped and cut at [`hideout_contract::lease::HOLDER_NAME_MAX`] characters.
    /// A program outside Hideout is the name it gives itself in `initialize`, which is only its
    /// own word: cleaned, cut at [`Self::TOOL_HOLDER_NAME_MAX`] characters and put inside
    /// “ ” quotes, so it never reads as a Hideout app of the same name; "A program" when
    /// nothing is left.
    fn holder_name(&self, conn: ConnId) -> String {
        let raw = match self.conns.get(&conn).map(|c| &c.who) {
            Some(Who::Module { id, .. }) => self
                .modules
                .get(id)
                .map_or_else(|| id.clone(), |m| m.name.clone()),
            Some(Who::Tool { name, .. }) => {
                return Self::quoted_name(name, Self::TOOL_HOLDER_NAME_MAX)
                    .unwrap_or_else(|| "A program".to_string());
            }
            _ => String::new(),
        };
        Self::clean_holder_name(&raw)
    }

    /// The most characters of a tool's own name a lease holder entry keeps: with its two quote
    /// marks it stays within [`hideout_contract::lease::HOLDER_NAME_MAX`] characters, and
    /// within the 32 bytes a reader may cut at when the name is plain letters.
    pub const TOOL_HOLDER_NAME_MAX: usize = 24;

    /// A holder name as the fact lists it: hidden characters dropped, "An app" when nothing is
    /// left, cut at [`hideout_contract::lease::HOLDER_NAME_MAX`] characters.
    fn clean_holder_name(raw: &str) -> String {
        Self::clean_name_to(raw, hideout_contract::lease::HOLDER_NAME_MAX)
    }

    /// [`Router::clean_holder_name`] cut at `max` characters.
    pub fn clean_name_to(raw: &str, max: usize) -> String {
        Self::clean_name_opt(raw, max).unwrap_or_else(|| "An app".to_string())
    }

    /// [`Router::clean_name_to`] for a program outside Hideout, which is never "An app": `None`
    /// when nothing is left after the hidden characters and spaces are dropped.
    pub fn clean_name_opt(raw: &str, max: usize) -> Option<String> {
        hideout_contract::module::clean_line(raw, max)
    }

    /// A program's own name inside “ ” quotes: quote marks in the name itself are dropped
    /// first, so the entry holds one opening and one closing mark and nothing after the
    /// closing mark is the program's word. `None` when nothing is left.
    pub fn quoted_name(raw: &str, max: usize) -> Option<String> {
        hideout_contract::module::quoted_line(raw, max)
    }

    /// The most characters of a status key, a pattern or a permission's own text that a log
    /// line keeps.
    pub const LOG_TEXT_MAX: usize = hideout_contract::permission::FACT_NAME_MAX;

    /// Text an outside program or an app sent (a status key, a pattern, a permission) for a log
    /// line: cleaned, one line, at most [`Self::LOG_TEXT_MAX`] characters, inside “ ” quotes;
    /// "(nothing)" when nothing is left.
    pub fn log_text(raw: &str) -> String {
        Self::quoted_name(raw, Self::LOG_TEXT_MAX).unwrap_or_else(|| "(nothing)".into())
    }

    /// The most characters of a tool's own name a log line keeps: the length the refusal words
    /// and the Review dialog show, so the log names it as the user saw it.
    pub const LOG_NAME_MAX: usize = 40;

    /// A tool's self-given name for a log line: cleaned, one line, at most
    /// [`Self::LOG_NAME_MAX`] characters, inside “ ” quotes; "(no name)" when nothing is left.
    pub fn log_name(raw: &str) -> String {
        Self::quoted_name(raw, Self::LOG_NAME_MAX).unwrap_or_else(|| "(no name)".into())
    }

    fn receive_line(&mut self, conn: ConnId, line: &str, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        self.last_now = now;
        if !self.conns.contains_key(&conn) {
            return out;
        }
        if line.len() > MAX_MESSAGE {
            out.push(Out::Send(
                conn,
                json!({"jsonrpc": "2.0", "id": null, "error": {
                    "code": code::INVALID_REQUEST,
                    "message": "Invalid Request",
                    "data": {
                        "id": "rpc.frame-too-large",
                        "reason": "a message line is at most 256 KiB",
                    },
                }}),
            ));
            out.push(Out::Close(conn));
            if let Who::Module { id, .. } = &self.conns[&conn].who {
                *self.faults.entry(id.clone()).or_default() += 1;
                out.push(Out::ModuleFault(id.clone()));
            }
            return out;
        }
        let msg = match panel::parse_message(line) {
            Ok(Value::Object(m)) => m,
            Ok(_) | Err(_) => {
                out.push(Out::Send(
                    conn,
                    error(&Value::Null, code::PARSE, "parse error", None),
                ));
                return out;
            }
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).map(String::from);
        let params = msg.get("params").cloned().unwrap_or(json!({}));
        match (method, id) {
            (Some(m), Some(id)) => self.request(conn, id, &m, params, now, &mut out),
            (Some(m), None) => self.notification(conn, &m, params, &mut out),
            (None, Some(id)) => self.response(conn, id, &msg, &mut out),
            (None, None) => out.push(Out::Send(
                conn,
                error(&Value::Null, code::INVALID_REQUEST, "invalid request", None),
            )),
        }
        out
    }

    /// The refusal of a request whose id is already in flight on `conn`.
    fn duplicate_id(conn: ConnId, id: &Value) -> Out {
        // Not routed; id null, so the first call's answer isn't mistaken (§8.1, v1.2).
        Out::Send(
            conn,
            json!({"jsonrpc": "2.0", "id": null, "error": {
                "code": code::INVALID_REQUEST,
                "message": "Invalid Request",
                "data": {
                    "id": "rpc.duplicate-request-id",
                    "reason": format!("request id {id} is already in flight on this connection"),
                },
            }}),
        )
    }

    /// `secrets.get` and `secrets.set` of the module `m` on `conn`: the reply to send.
    fn secrets_call(
        &mut self,
        conn: ConnId,
        m: &str,
        caps: &Caps,
        id: &Value,
        method: &str,
        params: &Value,
    ) -> Value {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !may_call(caps, method, params) {
            if self.asked_ungranted.len() < MAX_ASKED_UNGRANTED
                && self.asked_ungranted.insert((m.into(), method.into()))
            {
                log::info!("permissions: {m}: {method} refused, not allowed in Hideout");
            }
            denied(id, Some(NOT_ALLOWED_YET))
        } else if !self.secret_declared(m, name) {
            denied(id, Some("not one of this module's secrets"))
        } else if method == "secrets.get" {
            match self.connected_target(conn, m, name) {
                Ok(t) => ok(id, json!({ "value": self.secret_store.get(&t) })),
                Err(r) => error(id, code::INVALID_PARAMS, "invalid params", Some(&r)),
            }
        } else {
            let value = params
                .get("value")
                .and_then(Value::as_str)
                .map(WipeString::from);
            let target = self.connected_target(conn, m, name);
            match self.write_secret(m, name, target, value.as_deref()) {
                Ok(()) => ok(id, json!({})),
                Err(r) => error(id, code::INVALID_PARAMS, "invalid params", Some(&r)),
            }
        }
    }

    /// `lease.end` (v1.17): a provider ends the live leases it handed out of one family, on the
    /// user's word in its own page (a Resume): each closes `revoked`, as the hub's own Resume.
    fn lease_end_call(
        &mut self,
        conn: ConnId,
        module: &Option<String>,
        id: &Value,
        params: &Value,
        out: &mut Vec<Out>,
    ) {
        let answer = |v| Out::Send(conn, v);
        let family = params.get("family").and_then(Value::as_str);
        match (module, family) {
            (Some(m), Some(f)) if !f.is_empty() => {
                let before = self.leases.len();
                out.extend(self.end_leases(m, f));
                let ended = before - self.leases.len();
                out.push(answer(ok(id, json!({ "ended": ended }))));
            }
            (Some(_), _) => out.push(answer(error(
                id,
                code::INVALID_PARAMS,
                "invalid params",
                Some("family is a method family"),
            ))),
            (None, _) => out.push(answer(denied(id, Some("only providers end leases")))),
        }
    }

    /// `lease.holders` (v1.21): a provider names the callers it holds leases for outside the hub.
    fn lease_holders_call(
        &mut self,
        conn: ConnId,
        module: &Option<String>,
        id: &Value,
        params: &Value,
        now: Instant,
        out: &mut Vec<Out>,
    ) {
        let answer = |v| Out::Send(conn, v);
        let family = params.get("family").and_then(Value::as_str);
        let names: Option<Vec<String>> = params
            .get("names")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().map(|n| n.as_str().map(String::from)).collect());
        // (v1.23) Optional; a JSON bool or nothing.
        let owed: Option<bool> = match params.get("owed") {
            None => Some(false),
            Some(v) => v.as_bool(),
        };
        let bad = |id: &Value| {
            error(
                id,
                code::INVALID_PARAMS,
                "invalid params",
                Some("family is a method family the module has a route in; names are strings; owed is true or false"),
            )
        };
        match (module, family, names, owed) {
            (Some(m), Some(f), Some(n), Some(o)) if self.ready_conn(m).is_some() => {
                let reply = match self.set_local_holders(conn, m, f, &n, o, now) {
                    Ok(()) => ok(id, json!({})),
                    Err(code::RATE_LIMITED) => error(
                        id,
                        code::RATE_LIMITED,
                        "rate limited",
                        Some("lease.holders changes come at most every 100 ms"),
                    ),
                    Err(_) => bad(id),
                };
                out.push(answer(reply));
            }
            (Some(_), Some(_), Some(_), Some(_)) => {
                out.push(answer(denied(id, Some("the module isn't ready"))))
            }
            (Some(_), _, _, _) => out.push(answer(bad(id))),
            (None, _, _, _) => out.push(answer(denied(id, Some("only providers name holders")))),
        }
    }

    /// `ui.asset.put` of the module `m`: answered by the hub's panel host (§5.3), the call goes
    /// there and its answer comes back through `host_answer`.
    fn asset_put(
        &mut self,
        conn: ConnId,
        m: &str,
        id: Value,
        params: Value,
        now: Instant,
        out: &mut Vec<Out>,
    ) {
        if serde_json::from_value::<hideout_contract::messages::UiAssetPut>(params.clone()).is_err()
        {
            out.push(Out::Send(
                conn,
                error(&id, code::INVALID_PARAMS, "invalid params", None),
            ));
            return;
        }
        let call = self.next_host_call;
        self.next_host_call += 1;
        self.host_calls.insert(
            call,
            HostCall {
                caller: conn,
                id,
                deadline: now + self.settings.call_timeout,
            },
        );
        out.push(Out::AssetPut {
            module: m.to_string(),
            call,
            params,
        });
    }

    /// An `initialize` request on `conn` (§8.2): refused once the connection is initialized.
    fn request_initialize(
        &mut self,
        conn: ConnId,
        who: &Who,
        id: &Value,
        params: &Value,
        out: &mut Vec<Out>,
    ) {
        if *who != Who::New {
            out.push(Out::Send(
                conn,
                error(
                    id,
                    code::INVALID_REQUEST,
                    "invalid request",
                    Some("already initialized"),
                ),
            ));
        } else {
            self.initialize(conn, id, params, out);
        }
    }

    /// A `facts.*` request: the reply, then a demand sync when the watch changed.
    #[allow(clippy::too_many_arguments)]
    fn facts_request(
        &mut self,
        conn: ConnId,
        caps: &Caps,
        module: Option<&str>,
        id: &Value,
        method: &str,
        params: &Value,
        out: &mut Vec<Out>,
    ) {
        let reply = self.facts_call(conn, caps, module, id, method, params, out);
        out.push(Out::Send(conn, reply));
        if method == "facts.subscribe" || method == "facts.unsubscribe" {
            self.demand_sync(out);
        }
    }

    /// `module.register` on `conn`: the reply, then the owner told once more (§8.8, v1.20).
    fn register_call(
        &mut self,
        conn: ConnId,
        module: &Option<String>,
        caps: &Caps,
        id: &Value,
        params: &Value,
        out: &mut Vec<Out>,
    ) {
        let reply = match module {
            Some(m) => self.register(m, caps, id, params, out),
            None => denied(id, Some("only modules register")),
        };
        out.push(Out::Send(conn, reply));
        if let Some(m) = module {
            // A (re)registration tells the owner once more (§8.8, v1.20).
            self.demand_sent.retain(|k, _| k.0 != *m);
            self.demand_conn.insert(m.clone(), conn);
            self.demand_sync(out);
        }
    }

    fn request(
        &mut self,
        conn: ConnId,
        id: Value,
        method: &str,
        params: Value,
        now: Instant,
        out: &mut Vec<Out>,
    ) {
        let who = self.conns[&conn].who.clone();
        if method != "initialize" && self.in_flight(conn, &id) {
            out.push(Self::duplicate_id(conn, &id));
            return;
        }
        if method == "initialize" {
            self.request_initialize(conn, &who, &id, &params, out);
            return;
        }
        if who == Who::New {
            out.push(Out::Send(conn, denied(&id, Some("initialize first"))));
            return;
        }
        let caps = self.conns[&conn].caps.clone();
        let module = match &who {
            Who::Module { id, .. } => Some(id.clone()),
            _ => None,
        };
        let answer = |v| Out::Send(conn, v);
        match method {
            "ping" => out.push(answer(ok(&id, json!({})))),
            // A v1 plugin's own settings, kept by the hub (§4.10).
            "settings.get"
                if module
                    .as_deref()
                    .is_some_and(|m| self.hub_keeps_settings(m)) =>
            {
                let values = self.kept_settings(module.as_deref().unwrap_or_default());
                out.push(answer(ok(&id, json!({ "values": values }))));
            }
            // A module's own `[[secrets]]` (Foxglove API 1.2), kept by the hub. Read or written
            // only while the connection holds the `secrets` permission (#1534), which is looked
            // at before the name.
            "secrets.get" | "secrets.set" if module.is_some() => {
                let m = module.as_deref().unwrap_or_default();
                let reply = self.secrets_call(conn, m, &caps, &id, method, &params);
                out.push(answer(reply));
            }
            "facts.get" | "facts.list" | "facts.subscribe" | "facts.unsubscribe" | "facts.set" => {
                self.facts_request(conn, &caps, module.as_deref(), &id, method, &params, out)
            }
            "module.register" => self.register_call(conn, &module, &caps, &id, &params, out),
            // (v1.17) A provider ends the live leases it handed out of one family, on the user's
            // word in its own page (a Resume): each closes `revoked`, as the hub's own Resume.
            hideout_contract::lease::LEASE_END => {
                self.lease_end_call(conn, &module, &id, &params, out);
            }
            // (v1.21) A provider names the callers it holds leases for outside the hub.
            hideout_contract::lease::LEASE_HOLDERS => {
                self.lease_holders_call(conn, &module, &id, &params, now, out);
            }
            "ui.register" => {
                let reply = match &module {
                    Some(m) => self.ui_register(m, &id, &params, out),
                    None => denied(&id, Some("only modules register panels")),
                };
                out.push(answer(reply));
            }
            // Answered by the hub's panel host (§5.3): the call goes there, its answer comes
            // back through `host_answer`.
            "ui.asset.put" => match &module {
                Some(m) => self.asset_put(conn, m, id, params, now, out),
                None => out.push(answer(denied(&id, Some("only modules put assets")))),
            },
            "hub.notify" => match &module {
                Some(m) if caps.has(&Capability::HubNotify) => {
                    out.push(Out::Notify {
                        module: m.clone(),
                        params,
                    });
                    out.push(answer(ok(&id, json!({}))));
                }
                _ => out.push(answer(denied(&id, None))),
            },
            // (v1.19) A verified same-user peer asks for a module's page. No permission, no
            // secret; the peer's identity is the check (see `may_show`).
            hideout_contract::messages::HUB_SHOW => {
                let reply = self.hub_show(conn, &id, &params, now, out);
                out.push(answer(reply));
            }
            "channel.open" => self.channel_open(conn, &who, &caps, id, &params, now, out),
            // The app watch's call (§8.12, v1.13), on top of the app facts.
            hideout_contract::services::APPS_WATCH => {
                let reply = self.apps_watch(conn, &who, &caps, &id, params);
                out.push(answer(reply));
            }
            // The hub's host services (§8.10, §8.11, v1.12).
            m if self.services.contains(m) => {
                self.service_call(conn, &who, &caps, id, m, params, now, out)
            }
            m if HUB_OWNED.iter().any(|p| covers(p, m)) => out.push(answer(error(
                &id,
                code::METHOD_NOT_FOUND,
                "method not found",
                None,
            ))),
            m => {
                if let Some(need) = self.refused_need(&who, &caps, m, &params) {
                    let reason = self.needs_permission(conn, &who, m, need.as_ref());
                    out.push(answer(denied(&id, Some(&reason))));
                    return;
                }
                self.route(conn, id, m, params, now, out);
            }
        }
    }

    /// `hub.show {id}` (v1.19, section 8.8). Only a peer on the router pipe whose process the
    /// transport verified (`admit`: same user, Medium integrity or the hub's own container) and
    /// that runs in no AppContainer may ask: a bridged plugin, a connection with no known
    /// process and a contained process are refused (error 5). The id must be a module the hub
    /// has, or the hub's Apps page (`HUB_APPS_PAGE`, and only that; -32602 otherwise), so the
    /// call can't probe for anything else. It changes which page shows,
    /// nothing more.
    fn hub_show(
        &mut self,
        conn: ConnId,
        id: &Value,
        params: &Value,
        now: Instant,
        out: &mut Vec<Out>,
    ) -> Value {
        let c = &self.conns[&conn];
        if c.origin != Origin::Pipe || c.pid.is_none() || c.app_container.is_some() {
            return denied(id, Some("only a verified process of this user may ask"));
        }
        let Some(module) =
            hideout_contract::messages::check_params(hideout_contract::messages::HUB_SHOW, params)
                .ok()
                .and_then(|()| params.get("id").and_then(Value::as_str))
                .map(str::to_string)
        else {
            return error(
                id,
                code::INVALID_PARAMS,
                "invalid params",
                Some("id is a module id"),
            );
        };
        // `hub` is a reserved first label, so no module id starts with `hub.`; this also holds
        // for a record read from an older inventory.
        let known = if module.split('.').next() == Some("hub") {
            module == HUB_APPS_PAGE
        } else {
            self.modules.contains_key(&module)
        };
        if !known {
            return error(
                id,
                code::INVALID_PARAMS,
                "invalid params",
                Some("not a module"),
            );
        }
        // A peer must not keep the focus away from the user: one show per SHOW_GAP for the whole
        // hub, whoever asks. The refused call changes nothing.
        if self
            .last_show
            .is_some_and(|t| now.saturating_duration_since(t) < SHOW_GAP)
        {
            return error(
                id,
                code::RATE_LIMITED,
                "rate-limited",
                Some("hub.show is limited; try again in a moment"),
            );
        }
        self.last_show = Some(now);
        out.push(Out::Show { module });
        ok(id, json!({}))
    }

    /// Whether a routed call is refused for a permission the caller doesn't hold, and then
    /// which one ([`needed_capability`] names none for a call no single permission covers).
    fn refused_need(
        &self,
        who: &Who,
        caps: &Caps,
        method: &str,
        params: &Value,
    ) -> Option<Option<Capability>> {
        if !may_call(caps, method, params) {
            return Some(needed_capability(method, params));
        }
        let Who::Module { id, .. } = who else {
            return None;
        };
        self.lease_off(id, caps, method).map(Some)
    }

    /// The refusal text for a call the caller has no permission for: says what the caller
    /// wanted to do ([`METHOD_WORDS`], else the method and the app it goes to) and where to
    /// allow it.
    fn needs_permission(
        &self,
        conn: ConnId,
        who: &Who,
        method: &str,
        need: Option<&Capability>,
    ) -> String {
        let caller = match who {
            Who::Tool { name, .. } => return self.tool_refusal(conn, name, method, need),
            Who::Module { id, .. } => self
                .modules
                .get(id)
                .map_or_else(|| id.clone(), |m| m.name.clone()),
            Who::New => String::new(),
        };
        if let Some((_, does)) = METHOD_WORDS.iter().find(|(m, _)| *m == method) {
            return format!(
                "{caller} needs permission to {does}. Allow it in Hideout's permissions for {caller}."
            );
        }
        let target = self
            .routes
            .iter()
            .filter(|r| covers(&r.pattern, method))
            .max_by_key(|r| r.pattern.len())
            .map(|r| r.module.clone())
            .or_else(|| {
                self.modules
                    .values()
                    .find(|m| {
                        m.catalog_provide
                            .as_ref()
                            .is_some_and(|c| c.iter().any(|c| covers(c, method)))
                    })
                    .map(|m| m.id.clone())
            });
        let target = target
            .and_then(|t| self.modules.get(&t).map(|m| m.name.clone()))
            .unwrap_or_else(|| "this app".into());
        format!(
            "{caller} needs permission to call {method} on {target}. Allow it in Hideout's permissions for {caller}."
        )
    }

    /// What a caller is told when it may not open `module`'s `channel`. A program outside
    /// Hideout gets the tool refusal words (R3, R4, R5), which name neither the app nor the
    /// channel.
    fn channel_refusal(&self, conn: ConnId, module: &str, channel: &str) -> String {
        if let Some(Who::Tool { name, .. }) = self.conns.get(&conn).map(|c| &c.who) {
            let cap = Capability::ChannelOpen {
                module: module.into(),
                channel: channel.into(),
            };
            let does = hideout_contract::capability::tool_phrase(&cap);
            return self.tool_refusal_words(conn, name, false, &does);
        }
        let name = self.modules.get(module).map_or(module, |m| m.name.as_str());
        format!("Needs permission to open {name}'s {channel}")
    }

    /// What a program outside Hideout is told when a call needs a permission it doesn't have
    /// (S1). Never-class says only an app may (R2). Otherwise, when the hub can tell which
    /// program this is, it says the hub hasn't let it yet and where to review it (R3); when it
    /// can't (no process, no readable file, a contained program), it says the program may only
    /// read and that there is nothing to allow (R4: one set of words for every cause, with no
    /// step, since none works for all). A connection that was open when the user pressed
    /// Forget for its program, and lost something, is told that (R5) until it is allowed again.
    /// The name is the tool's own word, cleaned and quoted; it never decides anything.
    fn tool_refusal(
        &self,
        conn: ConnId,
        name: &str,
        method: &str,
        need: Option<&Capability>,
    ) -> String {
        use hideout_contract::capability::{tool_class, ToolClass};
        let never = need.is_some_and(|c| tool_class(c, None) == ToolClass::Never);
        let does = match need {
            Some(c) => hideout_contract::capability::tool_phrase(c),
            None => format!("call {method}"),
        };
        self.tool_refusal_words(conn, name, never, &does)
    }

    /// [`Self::tool_refusal`] for what the program wanted to do, in words.
    fn tool_refusal_words(&self, conn: ConnId, name: &str, never: bool, does: &str) -> String {
        if never {
            format!(
                "Hideout never lets a program outside Hideout {does}. Only an app you allowed in Hideout can."
            )
        } else if self.tool_identity(conn).is_none() {
            "Hideout can't confirm this program, so it may only read, even if you allowed it before. There is nothing to allow.".to_string()
        } else if self.conns.get(&conn).is_some_and(|c| c.forgotten) {
            let who = Self::quoted_name(name, 40).unwrap_or_else(|| "this program".to_string());
            format!(
                "Hideout no longer lets {who} {does}. This program was forgotten on Hideout's Apps page. Close this program and start it again, then allow it in Hideout."
            )
        } else {
            let who = Self::quoted_name(name, 40).unwrap_or_else(|| "this program".to_string());
            format!(
                "Hideout hasn't let {who} {does} yet. Open Hideout, go to Apps and press Review\u{2026} on its line. If there is no line, close this program and start it again, then try again."
            )
        }
    }

    fn initialize(&mut self, conn: ConnId, id: &Value, params: &Value, out: &mut Vec<Out>) {
        let origin = self.conns[&conn].origin.clone();
        let refuse = |out: &mut Vec<Out>, code: i64, message: &str, reason: &str| {
            out.push(Out::Send(conn, error(id, code, message, Some(reason))));
            out.push(Out::Close(conn));
        };
        // The hub version, when given, must be served (§8.7).
        if let Some(h) = params.get("hub").and_then(Value::as_str) {
            let served = Version::parse(h).is_some_and(|v| v.served_by(HUB_VERSION));
            if !served {
                let reason = format!("hub {h} is not served; this hub serves {HUB_VERSION}");
                // A bad token still answers denied first: the version is no secret, the token is.
                if origin == Origin::Pipe && params.get("token").is_some() && !self.token_ok(params)
                {
                    return refuse(out, code::DENIED, "denied", "bad launch token");
                }
                return refuse(out, code::VERSION, "version", &reason);
            }
        }
        let v1 = params.get("api").is_some_and(Value::is_string);
        let api = match self.serve_api(params.get("api")) {
            Ok(api) => api,
            Err(reason) => return refuse(out, code::VERSION, "version", &reason),
        };
        let bridged = match &origin {
            Origin::Bridged(m) => Some(m.clone()),
            Origin::Pipe => None,
        };
        let module_id = match (&bridged, params.get("token")) {
            (Some(m), _) => Some(m.clone()),
            (None, Some(_)) => {
                if !self.token_ok(params) {
                    return refuse(out, code::DENIED, "denied", "bad launch token");
                }
                let mid = params["id"].as_str().unwrap_or_default().to_string();
                let pid = self.conns[&conn].pid;
                if let Some(check) = self.launch_check.as_mut() {
                    if let Err(why) = check(&mid, pid) {
                        log::warn!("router: {mid} failed the launch check: {why}");
                        out.push(Out::Refused(mid));
                        return refuse(out, code::DENIED, "denied", "launch check failed");
                    }
                }
                // The image the check just verified: what a keyboard grant is compared with.
                if let Some(look) = self.identity_lookup.as_mut() {
                    match look(&mid, pid) {
                        Some(i) => {
                            self.identities.insert(conn, i);
                        }
                        None => {
                            self.identities.remove(&conn);
                        }
                    }
                }
                Some(mid)
            }
            (None, None) => None,
        };
        match module_id {
            Some(mid) => {
                self.initialize_module(conn, id, params, &mid, bridged.is_some(), v1, &api, out)
            }
            None => self.initialize_tool(conn, id, params, v1, &api, out),
        }
    }

    /// `initialize` of the module `mid` (§8.2): its grants, its answer, its version fact.
    #[allow(clippy::too_many_arguments)]
    fn initialize_module(
        &mut self,
        conn: ConnId,
        id: &Value,
        params: &Value,
        mid: &str,
        bridged: bool,
        v1: bool,
        api: &Value,
        out: &mut Vec<Out>,
    ) {
        let refuse = |out: &mut Vec<Out>, code: i64, message: &str, reason: &str| {
            out.push(Out::Send(conn, error(id, code, message, Some(reason))));
            out.push(Out::Close(conn));
        };
        let mid = mid.to_string();
        let Some(entry) = self.modules.get(&mid).cloned() else {
            return refuse(out, code::DENIED, "denied", "unknown module");
        };
        // An adopted module's version is its registration's (§7.4): checked here, where the
        // module says which version it is. The supervisor shows `install-failed`.
        if let Some(want) = &entry.registered_version {
            let said = params.get("version").and_then(Value::as_str);
            if said != Some(want.as_str()) {
                log::warn!(
                    "router: {mid}: trust.mismatch: registered {want}, it says {}",
                    said.unwrap_or("nothing")
                );
                out.push(Out::Refused(mid.clone()));
                out.push(Out::VersionMismatch {
                    module: mid,
                    said: said.map(String::from),
                    registered: want.clone(),
                });
                return refuse(out, code::DENIED, "denied", "trust.mismatch");
            }
        }
        let caps = Caps::parse(&entry.granted);
        let version = params.get("version").cloned().unwrap_or(Value::Null);
        // Which addition's saved secrets this connection may be served.
        let addition = match &self.secret_additions {
            None => Some(None),
            Some(of) => of(&mid).ok(),
        };
        let revoked = self.revoked_apps.contains_key(&mid);
        let c = self.conns.get_mut(&conn).unwrap();
        c.caps = caps.clone();
        c.addition = addition;
        c.revoked |= revoked;
        c.who = Who::Module {
            id: mid.clone(),
            ready: false,
            v1,
        };
        if mid == LEGACY_FOXGLOVE_ID {
            // A new connection of the legacy module with another image ends the routes the
            // grant gave the older one (#1155-B review M1).
            let o = self.revalidate_grant();
            out.extend(o);
        }
        let result = if v1 {
            json!({"api": api, "app": self.settings.app, "granted": caps.v1_strings()})
        } else {
            json!({
                "hub": HUB_VERSION.to_string(),
                "api": api,
                "granted": caps.strings(),
                "settings_dir": entry.settings_dir,
                "data_dir": entry.data_dir,
                "safe_mode": self.settings.safe_mode,
            })
        };
        if !version.is_null() {
            // Another version connecting ends a revocation notice (v1.6).
            let key = format!("module.{mid}.revoked");
            if self
                .facts
                .get(&key)
                .is_some_and(|r| r["version"] != version)
            {
                self.set_fact(&key, Value::Null, out);
            }
            self.set_fact(&format!("module.{mid}.version"), version, out);
        }
        out.push(Out::Send(conn, ok(id, result)));
        if bridged {
            // A bridged plugin MAY skip `module.ready` (§8.2): the Foxglove plugins speak the
            // v1 wire and never send it. The bridge says it for them once `initialize` is
            // answered, so the supervisor's 30 s ready timer (§7.5) doesn't end every
            // bridged plugin as crashed (#1001).
            self.mark_ready(conn, &mid, out);
        }
    }

    /// `initialize` of an outside tool (§8.2).
    fn initialize_tool(
        &mut self,
        conn: ConnId,
        id: &Value,
        params: &Value,
        v1: bool,
        api: &Value,
        out: &mut Vec<Out>,
    ) {
        let refuse = |out: &mut Vec<Out>, code: i64, message: &str, reason: &str| {
            out.push(Out::Send(conn, error(id, code, message, Some(reason))));
            out.push(Out::Close(conn));
        };
        // An outside tool (§8.2): granted by the approver (§6.4), or asks the user in the tool dialog (S1).
        let name = params["client"]["name"].as_str().unwrap_or("").to_string();
        if name.is_empty() {
            return refuse(
                out,
                code::INVALID_PARAMS,
                "invalid params",
                "client.name is missing",
            );
        }
        let holder = if name.starts_with("mcp:") {
            Holder::Mcp
        } else {
            Holder::OutsideTool
        };
        let asked: Vec<Capability> = params
            .get("permissions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|s| Capability::parse(s).ok())
            .filter(|c| check_grantable(c, holder).is_ok())
            // What is never a tool's (keys-class and unknown-class channels among it) is
            // dropped here, whatever approves.
            .filter(|c| !self.never_a_tools(c))
            .collect();
        // Remembered by the program, not the name: an unknown program, a contained program or
        // a script runner is asked each time it connects and nothing is kept.
        let identity = self.tool_identity(conn);
        let key = identity.clone().filter(crate::ToolId::remembered);
        if let Some(id) = &identity {
            self.void_stale_tool(id, out);
        }
        let known = key
            .as_ref()
            .and_then(|k| self.approved.get(k))
            .cloned()
            .unwrap_or_default();
        let new: Vec<Capability> = asked
            .iter()
            .filter(|c| !known.contains(c))
            .cloned()
            .collect();
        let mut granted = known;
        if !new.is_empty() {
            let yes = (self.approve)(&name, &new);
            granted.extend(yes.into_iter().filter(|c| new.contains(c)));
        }
        // Only an answer is kept: a program that got just the free set leaves no record, so it
        // can never push out one the user gave. A program already kept is updated in place.
        if let Some(k) = key {
            let user_level = granted.iter().any(|c| {
                hideout_contract::capability::tool_class(c, None)
                    != hideout_contract::capability::ToolClass::Free
            });
            if user_level {
                if let Some(slot) = self.approved.get_mut(&k) {
                    *slot = granted.clone();
                } else {
                    self.remember_approved(k, granted.clone());
                }
            }
        }
        // What only the user can allow waits in the queue, by program file. Not for a program
        // the hub can't identify: it may only read.
        if let Some(id) = &identity {
            let items: Vec<crate::AskItem> = asked
                .iter()
                .filter(|c| !granted.contains(c))
                .filter_map(|c| {
                    let risk = self.channel_risk(c);
                    (hideout_contract::capability::tool_class(c, risk)
                        == hideout_contract::capability::ToolClass::Ask)
                        .then(|| crate::AskItem {
                            raw: c.to_string(),
                            does: hideout_contract::capability::tool_phrase(c),
                            red: hideout_contract::capability::tool_ask_is_red(c, risk),
                        })
                })
                .collect();
            if !items.is_empty() {
                self.tool_queue.push(crate::ToolAsk {
                    id: id.clone(),
                    name: name.clone(),
                    items,
                    runs_scripts: !id.remembered(),
                    conn: Some(conn),
                });
                out.push(Out::ToolAsk);
            }
        }
        let tool_asked = asked.clone();
        let caps = Caps(granted.into_iter().filter(|c| asked.contains(c)).collect());
        let result = if v1 {
            json!({"api": api, "app": self.settings.app, "granted": caps.v1_strings()})
        } else {
            json!({"hub": HUB_VERSION.to_string(), "app": self.settings.app, "api": api, "granted": caps.strings()})
        };
        let c = self.conns.get_mut(&conn).unwrap();
        c.caps = caps;
        c.tool_asked = tool_asked;
        c.who = Who::Tool { name, holder, v1 };
        out.push(Out::Send(conn, ok(id, result)));
    }

    /// The same file with other bytes is another program: what was kept for the old bytes is
    /// void, and so is a waiting ask.
    fn void_stale_tool(&mut self, id: &crate::ToolId, out: &mut Vec<Out>) {
        let stale: Vec<crate::ToolId> = self
            .approved
            .keys()
            .filter(|k| {
                k.image_path.eq_ignore_ascii_case(&id.image_path)
                    && k.image_sha256 != id.image_sha256
            })
            .cloned()
            .collect();
        if !stale.is_empty() {
            for k in stale {
                self.forget_approved(&k);
            }
            out.push(Out::ToolVoided(id.image_path.clone()));
        }
        // The same file with other bytes: an ask waiting for the old bytes is void too.
        self.tool_queue.remove_stale(id);
    }

    /// Whether no outside program may hold `c`, by the contract's classes: the router's own
    /// rule, not the approver's.
    fn never_a_tools(&self, c: &Capability) -> bool {
        hideout_contract::capability::tool_class(c, self.channel_risk(c))
            == hideout_contract::capability::ToolClass::Never
    }

    /// The catalog's class of the channel a `channel.open` permission names.
    fn channel_risk(&self, c: &Capability) -> Option<&str> {
        match c {
            Capability::ChannelOpen { module, channel } => self
                .modules
                .get(module)
                .and_then(|m| m.channel_risk.get(channel))
                .map(String::as_str),
            _ => None,
        }
    }

    fn token_ok(&self, params: &Value) -> bool {
        let id = params.get("id").and_then(Value::as_str).unwrap_or_default();
        let token = params
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        !token.is_empty() && self.tokens.get(id).is_some_and(|t| t == token)
    }

    /// The API versions served for what a client asks (§8.7): a family a provider declared must
    /// serve the asked minor; a family nobody declared yet is answered as asked.
    fn serve_api(&self, asked: Option<&Value>) -> Result<Value, String> {
        let check = |family: &str, want: &str| -> Result<String, String> {
            match self.apis.get(family) {
                None => Ok(want.to_string()),
                Some(have) => {
                    let ok = match (Version::parse(want), Version::parse(have)) {
                        (Some(w), Some(h)) => w.served_by(h),
                        _ => false,
                    };
                    if ok {
                        Ok(have.clone())
                    } else {
                        Err(format!("{family} API {want} is not served; {have} is"))
                    }
                }
            }
        };
        match asked {
            Some(Value::String(v)) => check("foxglove", v).map(Value::String),
            Some(Value::Object(m)) => {
                let mut served = Map::new();
                for (family, v) in m {
                    let v = v.as_str().unwrap_or_default();
                    served.insert(family.clone(), Value::String(check(family, v)?));
                }
                Ok(Value::Object(served))
            }
            _ => Ok(json!({})),
        }
    }

    /// Whether a root-signed catalog assigns `pattern` (or part of it) to a module other than
    /// `module` (§6.3, §13.6): installed or not. No id is exempt: a root-listed id an adopted
    /// module happens to carry gives it nothing (§6.5, signing is provenance, not permission).
    fn assigned_elsewhere(&self, module: &str, pattern: &str) -> bool {
        self.assigned_elsewhere_by(module, pattern, false)
    }

    /// [`Router::assigned_elsewhere`]; with `first_party_only`, only a root-signed catalog area
    /// or a first-party holder's entry counts. A third-party entry that lists a reserved area
    /// can't provide it (`may_provide`), so it must not block the legacy module either.
    fn assigned_elsewhere_by(&self, module: &str, pattern: &str, first_party_only: bool) -> bool {
        self.root_areas.iter().any(|(_, a)| overlap(a, pattern))
            || self.modules.values().any(|m| {
                m.id != module
                    && (!first_party_only
                        || matches!(m.holder, Holder::FirstParty | Holder::ModulesModule))
                    && m.catalog_provide
                        .as_ref()
                        .is_some_and(|c| c.iter().any(|c| overlap(c, pattern)))
            })
    }

    /// Whether another adopted module also qualifies for `pattern` (it declares it and holds the
    /// `provide:` grant): then neither gets it. No id or start order decides who is the GPU
    /// broker (§6.3, #1118); the user must leave one candidate.
    fn rival_adopted(&self, module: &str, pattern: &str) -> bool {
        self.modules.values().any(|m| {
            m.id != module
                && m.registered_version.is_some()
                && self
                    .methods_decl
                    .get(&m.id)
                    .is_some_and(|d| d.iter().any(|d| overlap(d, pattern)))
                && Caps::parse(&m.granted)
                    .0
                    .iter()
                    .any(|c| matches!(c, Capability::Provide(g) if overlap(g, pattern)))
        })
    }

    /// Who a connection is for the queue cap: its module id or tool name, else the connection.
    /// An identity key, never for a log line: see [`Self::caller_for_log`].
    fn caller_key(&self, conn: ConnId) -> String {
        match self.conns.get(&conn).map(|c| &c.who) {
            Some(Who::Module { id, .. }) => format!("module:{id}"),
            Some(Who::Tool { name, .. }) => format!("tool:{name}"),
            _ => format!("conn:{conn}"),
        }
    }

    /// [`Self::caller_key`] for a log line: a tool's own name goes through [`Self::log_name`],
    /// so a long or many-line name can't fill or fake the log.
    fn caller_for_log(&self, conn: ConnId) -> String {
        match self.conns.get(&conn).map(|c| &c.who) {
            Some(Who::Tool { name, .. }) => format!("tool {}", Self::log_name(name)),
            _ => self.caller_key(conn),
        }
    }

    /// The registered module whose manifest declares `method` while the user's `provide:` for it
    /// is missing (never allowed, declined or turned off). Never for a name that no grant can
    /// carry, a hub-owned name, the legacy keyboard areas or an area another module is assigned.
    fn declared_but_ungranted(&self, method: &str) -> Option<String> {
        if never_name(method) || HUB_OWNED.iter().any(|a| overlap(a, method)) {
            return None;
        }
        self.modules
            .values()
            .filter(|m| {
                m.catalog_provide.is_none()
                    && !(m.id == LEGACY_FOXGLOVE_ID
                        && GRANT_AREAS.iter().any(|a| covers(a, method)))
                    && (self.rejected_by_provide_alone(&m.id, method)
                        || self.declared_without_provide(m, method))
            })
            .map(|m| m.id.clone())
            .min()
    }

    /// [`Self::rejected_by_provide_alone`] for a module that isn't adopted: its manifest
    /// declares `method`, and the missing `provide:` is all that keeps it out.
    fn declared_without_provide(&self, entry: &ModuleEntry, method: &str) -> bool {
        if entry.registered_version.is_some()
            || Caps::parse(&entry.granted).provides(method)
            || !self
                .methods_decl
                .get(&entry.id)
                .is_some_and(|d| d.iter().any(|d| covers(d, method)))
        {
            return false;
        }
        let mut granted = entry.granted.clone();
        granted.push(format!("provide:{method}"));
        self.may_provide(&entry.id, &Caps::parse(&granted), method)
    }

    /// Answers a call to a method `module` would provide if the user allowed it (#1238), and
    /// logs the pair once.
    fn refuse_ungranted(
        &mut self,
        conn: ConnId,
        id: &Value,
        module: String,
        method: &str,
        out: &mut Vec<Out>,
    ) {
        if self.asked_ungranted.len() < MAX_ASKED_UNGRANTED
            && self.asked_ungranted.insert((module.clone(), method.into()))
        {
            log::info!(
                "permissions: {module}: {method} asked by {}, not allowed in Hideout",
                self.caller_for_log(conn)
            );
        }
        out.push(Out::Send(conn, denied(id, Some(NOT_ALLOWED_YET))));
    }

    /// Whether the module's catalog entry not listing `pattern` is what keeps it out: the
    /// grant `provide:` holds, so a later list that has it brings the route back (#1640).
    fn rejected_by_catalog_alone(&self, module: &str, caps: &Caps, pattern: &str) -> bool {
        self.modules.get(module).is_some_and(|e| {
            e.catalog_provide
                .as_ref()
                .is_some_and(|c| !c.iter().any(|c| covers(c, pattern)))
                && caps.provides(pattern)
                && !HUB_OWNED.iter().any(|a| overlap(a, pattern))
                && (matches!(e.holder, Holder::FirstParty | Holder::ModulesModule)
                    || !FIRST_PARTY_AREAS.iter().any(|a| overlap(a, pattern)))
        })
    }

    /// The one authority check for providing a method pattern (§6.3), used by `module.register`,
    /// by the routing fallback and when the registry reloads: the grant `provide:`, never a
    /// hub-owned name; a module with a catalog entry only what it lists, and a third-party one
    /// never a first-party area; an adopted module (no catalog entry) only what its registered
    /// manifest declares, no first-party area but [`ADOPTED_AREAS`], and never an area a catalog
    /// assigns to another module.
    fn may_provide(&self, module: &str, caps: &Caps, pattern: &str) -> bool {
        let Some(entry) = self.modules.get(module) else {
            return false;
        };
        if HUB_OWNED.iter().any(|a| overlap(a, pattern)) {
            return false;
        }
        // The user's keyboard grant (#1155-B, §6.3): the legacy adopted module provides the
        // areas in GRANT_AREAS while the grant matches its verified program image. It replaces
        // the `provide:` grant for those areas and for nothing else; a catalog entry, a
        // first-party holder or a root area that is assigned the area still wins.
        if entry.registered_version.is_some()
            && module == LEGACY_FOXGLOVE_ID
            && GRANT_AREAS.iter().any(|a| covers(a, pattern))
        {
            let declared = self
                .methods_decl
                .get(module)
                .is_some_and(|d| d.iter().any(|d| covers(d, pattern)));
            return declared
                && entry.catalog_provide.is_none()
                && !never_name(pattern)
                && self.grant_holds(module)
                && !self.assigned_elsewhere_by(module, pattern, true);
        }
        if !caps.provides(pattern) {
            return false;
        }
        if entry.registered_version.is_some() {
            let declared = self
                .methods_decl
                .get(module)
                .is_some_and(|d| d.iter().any(|d| covers(d, pattern)));
            // TEMPORARY (#1155): the legacy adopted module `foxglove` keeps the v1 methods it
            // serves through the router (#1143 P6, `LEGACY_FOXGLOVE_METHODS`) although they lie
            // in reserved areas.
            // Bound to what the registry knows: an adopted module (registered manifest, no
            // catalog entry) that declares exactly that name in its manifest and holds the
            // user's `provide:` for it (checked above). Never the id string alone; a root
            // catalog or a first-party module that is assigned the area still wins, and no
            // rival can qualify (the reserved areas are closed to every other adopted module).
            // The grant must name the method exactly: a wildcard `provide:overlay.*` does not
            // carry the exception (it would be a grant for the whole area).
            let exact = caps
                .0
                .iter()
                .any(|c| matches!(c, Capability::Provide(g) if g == pattern));
            if declared
                && exact
                && entry.catalog_provide.is_none()
                && legacy_foxglove_ok(module, pattern)
            {
                return !self.assigned_elsewhere_by(module, pattern, true);
            }
            return declared
                && adopted_area_ok(pattern)
                && !self.assigned_elsewhere(module, pattern)
                && !self.rival_adopted(module, pattern);
        }
        let first_party = matches!(entry.holder, Holder::FirstParty | Holder::ModulesModule);
        entry
            .catalog_provide
            .as_ref()
            .is_none_or(|c| c.iter().any(|c| covers(c, pattern)))
            && (first_party || !FIRST_PARTY_AREAS.iter().any(|a| overlap(a, pattern)))
    }

    /// Whether the keyboard grant of `module` holds now: a record that is `on`, and every
    /// connection the module has was verified as exactly the recorded path and hash. A
    /// connection with no verified identity (no check ran, bridged) never matches.
    fn grant_holds(&self, module: &str) -> bool {
        let Some(g) = self.keyboards.get(module) else {
            return false;
        };
        if g.state != hideout_registry::keyboard::GrantState::On {
            return false;
        }
        let mut any = false;
        for (k, c) in &self.conns {
            if matches!(&c.who, Who::Module { id, .. } if id == module) {
                any = true;
                let ok = self
                    .identities
                    .get(k)
                    .is_some_and(|(path, sha)| g.allows(path, sha));
                if !ok {
                    return false;
                }
            }
        }
        // No connection yet: nothing is routed, and `module.register` checks again.
        let _ = any;
        true
    }

    /// Drops every route [`Self::may_provide`] now refuses: its module's `provide:` was
    /// narrowed, or (an adopted module) a catalog install or an accepted catalog assigned the
    /// area to another module, and the catalog's module wins. Fact ownership is checked too.
    fn revalidate_routes(&mut self) {
        let routes = std::mem::take(&mut self.routes);
        self.routes = routes
            .into_iter()
            .filter(|r| {
                self.modules.get(&r.module).is_none_or(|m| {
                    self.may_provide(&r.module, &Caps::parse(&m.granted), &r.pattern)
                })
            })
            .collect();
        let owners = std::mem::take(&mut self.fact_owners);
        self.fact_owners = owners
            .into_iter()
            .filter(|r| self.may_own_fact(&r.module, &r.pattern))
            .collect();
    }

    /// Whether a module may hold the facts pattern `pattern` (§4.5, §6.1, §8.3, #1150): never
    /// `*` or a hub-owned area (`module.*`, `hub.*`, `apps.*`, `mic.*`, bare names included),
    /// `device.*` only first-party. Any module that isn't first-party needs its manifest read and
    /// its `provides facts:` to cover the pattern. One with no catalog entry (adopted, sideloaded,
    /// private) also gets no first-party area but `gpu.*`, and that only while it is the
    /// user-granted GPU broker (`may_provide`); nothing a catalog assigns to another module; and
    /// nothing another such candidate would also qualify for (both refused, no order decides);
    /// and nothing another app was granted `facts.write` into (`written_elsewhere`). A
    /// module with a catalog entry may not take a first-party area or another entry's area.
    fn may_own_fact(&self, module: &str, pattern: &str) -> bool {
        self.may_own_fact_in(module, pattern, true)
    }

    fn may_own_fact_in(&self, module: &str, pattern: &str, rivals: bool) -> bool {
        let Some(entry) = self.modules.get(module) else {
            return false;
        };
        let first_party = matches!(entry.holder, Holder::FirstParty | Holder::ModulesModule);
        // A bare name is its area (`apps` is `apps.*`).
        let area = if pattern.contains('.') || pattern.ends_with('*') {
            pattern.to_string()
        } else {
            format!("{pattern}.*")
        };
        if pattern == "*"
            || ["module.*", "hub.*", "apps.*", "mic.*"]
                .iter()
                .any(|a| overlap(a, &area))
            || (!first_party && overlap("device.*", &area))
        {
            return false;
        }
        if first_party {
            return self
                .facts_decl
                .get(module)
                .is_none_or(|d| d.iter().any(|d| covers(d, pattern)));
        }
        if !self
            .facts_decl
            .get(module)
            .is_some_and(|d| d.iter().any(|d| covers(d, pattern)))
        {
            return false;
        }
        let other_catalog = |m: &&ModuleEntry| {
            m.id != module
                && m.catalog_provide
                    .as_ref()
                    .is_some_and(|c| c.iter().any(|c| overlap(c, &area)))
        };
        if entry.catalog_provide.is_some() {
            return !FIRST_PARTY_AREAS.iter().any(|a| overlap(a, &area))
                && !self.modules.values().any(|m| other_catalog(&m));
        }
        let caps = Caps::parse(&entry.granted);
        adopted_area_ok(&area)
            && ADOPTED_AREAS
                .iter()
                .filter(|a| overlap(a, &area))
                .all(|a| self.may_provide(module, &caps, a))
            && !self.assigned_elsewhere(module, &area)
            && !(rivals
                && (self.rival_fact(module, &area) || self.written_elsewhere(module, &area)))
    }

    /// Whether a `facts.write` the user allows another app takes facts from `module`:
    /// [`Self::may_own_fact`] asks [`Self::written_elsewhere`] only of an app that isn't
    /// first-party and has no catalog entry.
    fn gives_way_to_a_write(&self, module: &str) -> bool {
        self.modules.get(module).is_some_and(|m| {
            m.catalog_provide.is_none()
                && !matches!(m.holder, Holder::FirstParty | Holder::ModulesModule)
        })
    }

    /// Whether another app holds a `facts.write` grant that overlaps the facts `area`: what
    /// the user allowed is never shut out by a bare declaration (#1466).
    fn written_elsewhere(&self, module: &str, area: &str) -> bool {
        self.modules.values().any(|m| {
            m.id != module
                && m.granted.iter().any(|g| {
                    g.strip_prefix("facts.write:")
                        .is_some_and(|p| overlap(p, area))
                })
        })
    }

    /// Whether another candidate (no catalog entry, not first-party) that would itself qualify
    /// also declares an overlap with the facts `area`: a bare declaration counts for nothing.
    fn rival_fact(&self, module: &str, area: &str) -> bool {
        self.modules.values().any(|m| {
            m.id != module
                && m.catalog_provide.is_none()
                && !matches!(m.holder, Holder::FirstParty | Holder::ModulesModule)
                && self.facts_decl.get(&m.id).is_some_and(|d| {
                    d.iter().any(|d| {
                        overlap(d, area)
                            && !self.write_off(&m.id, &self.held(&m.id), d)
                            && self.may_own_fact_in(&m.id, d, false)
                    })
                })
        })
    }

    fn register(
        &mut self,
        module: &str,
        caps: &Caps,
        id: &Value,
        params: &Value,
        out: &mut Vec<Out>,
    ) -> Value {
        if !self.modules.contains_key(module) {
            return denied(id, None);
        }
        let list = |k: &str| -> Vec<String> {
            params
                .get(k)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        };
        let mut rejected = Vec::new();
        let mut reject = |item: &str, error: &str| {
            rejected.push(json!({"item": item, "error": error}));
        };
        let others = |r: &Route| r.module != module;
        let mut methods = Vec::new();
        let mut wanted = Vec::new();
        for p in list("methods") {
            let allowed = self.may_provide(module, caps, &p);
            // The legacy module's routes give way to a module that may provide the method
            // (P9, #1143: the feature hand-off); every other route holds it against a rival.
            let taken = self
                .routes
                .iter()
                .any(|r| others(r) && overlap(&r.pattern, &p) && !legacy_gives_way(r, module));
            // Only what the grant alone kept out, or what was accepted, comes back when the
            // grant does; a pattern refused for any other reason stays refused (#1155 L5).
            // A pattern refused only because another module held it is kept too, so that it is
            // applied when that route is dropped (#1135); `restore_wanted_of` rechecks the grants
            // and that nobody holds it then (the legacy module's refusals stay refused, #1155 L5). Only this connection's own registration lands here.
            if (taken && allowed && module != LEGACY_FOXGLOVE_ID)
                || (!taken
                    && ((module == LEGACY_FOXGLOVE_ID
                        && (allowed || self.rejected_by_grant_alone(module, &p)))
                        || self.rejected_by_provide_alone(module, &p)
                        || self.rejected_by_catalog_alone(module, caps, &p)))
            {
                wanted.push(p.clone());
            }
            if !allowed || taken {
                reject(&p, "permission.provider");
            } else {
                methods.push(p);
            }
        }
        // A registration replaces the module's old one, so it replaces what it wanted too: a
        // register that wants nothing clears the rest (the legacy module keeps its empty entry).
        if module == LEGACY_FOXGLOVE_ID || !wanted.is_empty() {
            self.wanted.insert(module.into(), wanted);
        } else {
            self.wanted.remove(module);
        }
        let mut facts = Vec::new();
        for p in list("facts") {
            let bad = !self.may_own_fact(module, &p)
                // A registration whose write permission is off holds nothing against another.
                || self.fact_owners.iter().any(|r| {
                    others(r)
                        && overlap(&r.pattern, &p)
                        && !self.write_off(&r.module, &self.held(&r.module), &r.pattern)
                });
            if bad {
                reject(&p, "permission.provider");
            } else {
                facts.push(p);
            }
        }
        let mut channels = Vec::new();
        for ch in list("channels") {
            let allowed = self.may_offer(module, caps, &ch);
            if !allowed {
                reject(&ch, "permission.provider");
            }
            // Kept also while its permission is off: every use asks again
            // ([`Router::still_offers`]), so an Allow needs no second registration.
            // Kept also while only the catalog entry leaves it out (#1640).
            let unlisted = !self.catalog_allows(module, &ch)
                && (caps.offers(&ch) || self.declares_channel(module, &ch));
            if allowed || unlisted || self.could_offer(module, &ch) {
                channels.push(ch);
            }
        }
        // A new registration replaces the module's old one. What the legacy module held of
        // what this one now provides is the legacy module's no more (P9).
        let yielded = module != LEGACY_FOXGLOVE_ID
            && self.routes.iter().any(|r| {
                r.module == LEGACY_FOXGLOVE_ID && methods.iter().any(|m| overlap(&r.pattern, m))
            });
        if module != LEGACY_FOXGLOVE_ID {
            self.routes.retain(|r| {
                !(r.module == LEGACY_FOXGLOVE_ID && methods.iter().any(|m| overlap(&r.pattern, m)))
            });
        }
        self.routes.retain(|r| r.module != module);
        self.fact_owners.retain(|r| r.module != module);
        for pattern in methods {
            self.routes.push(Route {
                pattern,
                module: module.into(),
            });
        }
        for pattern in facts {
            self.fact_owners.push(Route {
                pattern,
                module: module.into(),
            });
        }
        self.channels.insert(module.into(), channels);
        if let Some(Value::Object(apis)) = params.get("apis") {
            for (family, v) in apis {
                if let Some(v) = v.as_str() {
                    self.apis.insert(family.clone(), v.into());
                }
            }
        }
        // A rival adopted candidate for an area drops this module's route too (fail closed).
        self.revalidate_routes();
        self.publish_provides(module, out);
        if yielded {
            self.publish_provides(LEGACY_FOXGLOVE_ID, out);
        }
        ok(id, json!({ "rejected": rejected }))
    }

    /// The hub fact `module.<id>.provides` (v1.14, P9): the method patterns the router routes to
    /// the module now, an array, or none when it has no route. A module with
    /// `facts.read:module.*` learns from it that another module took a method over (the legacy
    /// module turns the feature behind it off), and from its removal that it left.
    fn publish_provides(&mut self, module: &str, out: &mut Vec<Out>) {
        let held: Vec<Value> = self
            .routes
            .iter()
            .filter(|r| r.module == module)
            .map(|r| json!(r.pattern))
            .collect();
        let value = if held.is_empty() {
            Value::Null
        } else {
            Value::Array(held)
        };
        self.set_fact(&format!("module.{module}.provides"), value, out);
    }

    fn ui_register(
        &mut self,
        module: &str,
        id: &Value,
        params: &Value,
        out: &mut Vec<Out>,
    ) -> Value {
        let Ok(reg) = serde_json::from_value::<Register>(params.clone()) else {
            return error(id, code::INVALID_PARAMS, "invalid params", None);
        };
        let declared = self.modules.get(module).and_then(|m| m.panels.clone());
        let actions = self.actions.get(module).map(Vec::as_slice);
        let launches = self.launches.get(module).map(Vec::as_slice);
        let (accepted, rejected) =
            panel::register_known(&reg, declared.as_deref(), actions, launches, &LIMITS);
        out.push(Out::Panels {
            module: module.into(),
            instance: reg.instance.clone(),
            panels: serde_json::to_value(&accepted).unwrap_or_default(),
        });
        ok(id, json!({ "rejected": rejected }))
    }

    /// `module.ready` (§7.5 step 5), from the module or, for a bridged plugin, from the bridge:
    /// the connection takes traffic, the supervisor marks it running, and the calls that waited
    /// go in order. A second one on a ready connection changes nothing.
    fn mark_ready(&mut self, conn: ConnId, module: &str, out: &mut Vec<Out>) {
        let Some(c) = self.conns.get_mut(&conn) else {
            return;
        };
        match &mut c.who {
            Who::Module { ready: true, .. } => return,
            Who::Module { ready, .. } => *ready = true,
            _ => return,
        }
        if module == LEGACY_FOXGLOVE_ID {
            let o = self.revalidate_grant();
            out.extend(o);
        }
        // Leases that ended with the module's last connection, or while it was starting: this
        // connection hears of them before any waiting call reaches it (§8.5, v1.14).
        for (lease, reason) in self.restart_closes.remove(module).unwrap_or_default() {
            lease_closed_to(conn, &lease, &reason, out);
        }
        self.set_fact(&format!("module.{module}.state"), json!("running"), out);
        let flag = json!(self.starts_at_sign_in);
        self.set_fact(&format!("module.{module}.starts_at_sign_in"), flag, out);
        out.push(Out::Ready(module.to_string()));
        let mut keep = VecDeque::new();
        while let Some(q) = self.queue.pop_front() {
            if q.module == module {
                // The caller's grant may have narrowed while the call waited: it is checked
                // again, and the provider never sees a call the caller may no longer make
                // (§8.5).
                if let Some(c) = self.conns.get(&q.caller) {
                    if let Some(need) = self.refused_need(&c.who, &c.caps, &q.method, &q.params) {
                        let who = c.who.clone();
                        let reason =
                            self.needs_permission(q.caller, &who, &q.method, need.as_ref());
                        out.push(Out::Send(q.caller, denied(&q.id, Some(&reason))));
                        continue;
                    }
                }
                // Only a live, accepted route to this module gets the call (§6.3): a module
                // whose registration was refused never sees what it could not provide.
                let routed = self
                    .routes
                    .iter()
                    .filter(|r| covers(&r.pattern, &q.method))
                    .max_by_key(|r| r.pattern.len())
                    .is_some_and(|r| r.module == module);
                if !routed {
                    out.push(Out::Send(
                        q.caller,
                        error(&q.id, code::DISCONNECTED, "disconnected", None),
                    ));
                    continue;
                }
                // Only a lease's holder names it (§8.5, v1.14); nobody held one at a module
                // that wasn't running, so this refuses what the route already did.
                if let Some(e) = self.lease_refusal(q.caller, module, &q.id, &q.params) {
                    out.push(Out::Send(q.caller, e));
                    continue;
                }
                // The same caps as a live route (#1156 review): a burst held while the module
                // started does not go out all at once; what is over the caps gets BUSY.
                let who = self.caller_key(q.caller);
                if !self.admits(conn, &who, &q.method) {
                    out.push(Out::Send(q.caller, error(&q.id, code::BUSY, "busy", None)));
                    continue;
                }
                self.forward_counted(conn, q.caller, q.id, &q.method, q.params, q.deadline, out);
            } else {
                keep.push_back(q);
            }
        }
        self.queue = keep;
        // The hub's own calls that waited for it (a tray press, v1.16).
        self.flush_hub_queue(conn, module, out);
    }

    fn notification(&mut self, conn: ConnId, method: &str, params: Value, out: &mut Vec<Out>) {
        let who = self.conns[&conn].who.clone();
        let Who::Module { id: module, .. } = who else {
            return;
        };
        match method {
            "module.ready" => self.mark_ready(conn, &module, out),
            "module.idle" => out.push(Out::Idle(module)),
            "ui.patch" => out.push(Out::Patch { module, params }),
            "ui.badge" => out.push(Out::Badge { module, params }),
            "ui.children" => out.push(Out::Children { module, params }),
            "ui.child.set" => out.push(Out::ChildSet { module, params }),
            "ui.child.gone" => out.push(Out::ChildGone { module, params }),
            // (v1.52) A line for the hub's own log, named by the module's id; before the hub-owned
            // rule, which covers `module.*`.
            hideout_contract::messages::MODULE_LOG => self.module_log(&module, &params),
            // A hub-owned name (§8.3: `net.*`, `audio.inputs.*`, `facts.*`, `channel.*` …) is the
            // hub's to send, never a module's: a module can't forge another stream's
            // `net.data`, nor a `facts.changed` for `mic.*` (v1.12, #1107 review).
            m if HUB_OWNED.iter().any(|p| covers(p, m)) => {
                log::warn!("router: {module} sent {m}, a hub-owned name; dropped");
            }
            m => self.pass_on(conn, &module, m, params, out),
        }
    }

    fn response(&mut self, conn: ConnId, id: Value, msg: &Map<String, Value>, out: &mut Vec<Out>) {
        let Some(n) = id.as_i64() else { return };
        let Some(p) = self.take_pending(&(conn, n)) else {
            log::debug!("router: an answer nobody waits for (late or unknown id {n})");
            return;
        };
        let result = match (msg.get("result"), msg.get("error")) {
            (Some(r), _) => Ok(r.clone()),
            (None, Some(e)) => Err(e.clone()),
            _ => Err(json!({"code": code::INVALID_REQUEST, "message": "invalid response"})),
        };
        let envelope = |id: &Value, r: Result<Value, Value>| match r {
            Ok(v) => ok(id, v),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        };
        match p.waiter {
            Waiter::Caller(c, id) => {
                // A result carrying `lease` makes the caller its holder (§8.5, v1.3).
                let result = self.take_lease(conn, c, &p.method, p.needs, result, out);
                out.push(Out::Send(c, envelope(&id, result)))
            }
            Waiter::Channel {
                caller,
                id,
                nonce,
                module,
                channel,
            } => {
                let pid = self.conns.get(&caller).and_then(|c| c.pid);
                // What the caller held when it asked may be gone by now (the user forgot the
                // program while the provider made the pipe): the grant is not handed out, and
                // the provider drops the pipe it made.
                if self.channels_held(caller)
                    || self
                        .conns
                        .get(&caller)
                        .is_some_and(|c| c.revoked || !c.caps.opens(&module, &channel))
                {
                    if result.is_ok() {
                        channel_closed_to(conn, &channel, pid, out);
                    }
                    let reason = self.channel_refusal(caller, &module, &channel);
                    out.push(Out::Send(caller, denied(&id, Some(&reason))));
                    return;
                }
                // The same for what the provider may offer.
                if !self.still_offers(conn, &module, &channel) {
                    if result.is_ok() {
                        channel_closed_to(conn, &channel, pid, out);
                    }
                    let waiter = Waiter::Channel {
                        caller,
                        id,
                        nonce,
                        module: module.clone(),
                        channel: channel.clone(),
                    };
                    self.no_channel(waiter, conn, &module, &channel, out);
                    return;
                }
                let r = crate::channels::grant(result, &nonce, &self.provider(conn));
                if let (true, Some(consumer)) = (r.is_ok(), self.consumer_of(caller)) {
                    let handed = Handed {
                        consumer,
                        provider: conn,
                        module,
                        channel,
                        pid,
                    };
                    self.keep_channel(handed, out);
                }
                out.push(Out::Send(caller, envelope(&id, r)));
            }
            Waiter::Host {
                module,
                channel,
                nonce,
            } => {
                // `channel.create` named this process as the consumer.
                let pid = Some(std::process::id());
                if !self.still_offers(conn, &module, &channel) {
                    if result.is_ok() {
                        channel_closed_to(conn, &channel, pid, out);
                    }
                    let waiter = Waiter::Host {
                        module: module.clone(),
                        channel: channel.clone(),
                        nonce,
                    };
                    self.no_channel(waiter, conn, &module, &channel, out);
                    return;
                }
                let mut r = crate::channels::grant(result, &nonce, &self.provider(conn));
                // Only the router says a preview isn't allowed ([`Router::no_channel`]).
                let data = r.as_mut().err().and_then(|e| e.get_mut("data"));
                if let Some(data) = data.and_then(Value::as_object_mut) {
                    data.remove("not_allowed");
                }
                if r.is_ok() {
                    let handed = Handed {
                        consumer: Consumer::Panels,
                        provider: conn,
                        module: module.clone(),
                        channel: channel.clone(),
                        pid,
                    };
                    self.keep_channel(handed, out);
                }
                out.push(Out::HostChannel {
                    module,
                    channel,
                    result: r,
                });
            }
            Waiter::Hub(tag) => out.push(Out::HubResult { tag, result }),
            Waiter::Gone => {
                // The caller left while the provider handed out a lease: nobody holds it, so
                // it ends now (§8.5, v1.14), unless the provider reused an id another caller
                // holds live (that holder keeps it, and its provider must not drop it).
                if let Some(lease) = result.as_ref().ok().and_then(named_lease) {
                    let provider = match self.conns.get(&conn).map(|c| &c.who) {
                        Some(Who::Module { id, .. }) => id.clone(),
                        _ => String::new(),
                    };
                    if hideout_contract::lease::valid_id(lease)
                        && !self.leases.contains_key(&(provider, lease.to_string()))
                    {
                        lease_closed_to(
                            conn,
                            lease,
                            hideout_contract::lease::reason::DISCONNECT,
                            out,
                        );
                    }
                }
            }
        }
    }

    /// Sends a call to `provider` on behalf of `waiter`.
    fn forward(
        &mut self,
        provider: ConnId,
        waiter: Waiter,
        method: &str,
        params: Value,
        deadline: Instant,
        out: &mut Vec<Out>,
    ) {
        self.forward_slot(
            provider,
            waiter,
            None,
            Vec::new(),
            method,
            params,
            deadline,
            out,
        );
    }

    /// A caller's call to a provider, counted in the in-flight caps (the caller checked
    /// [`Self::admits`]). The params carry `_deadline_ms`, the time left before the router fails
    /// the call with error 4, so the provider can drop a call that is already dead (#1156).
    #[allow(clippy::too_many_arguments)]
    fn forward_counted(
        &mut self,
        provider: ConnId,
        caller: ConnId,
        id: Value,
        method: &str,
        params: Value,
        deadline: Instant,
        out: &mut Vec<Out>,
    ) {
        let who = self.caller_key(caller);
        let needs = self.call_needs(provider, caller, method, &params);
        let mut params = params;
        if let Value::Object(m) = &mut params {
            let left = deadline.saturating_duration_since(self.last_now);
            m.insert("_deadline_ms".into(), json!(left.as_millis() as u64));
        }
        self.forward_slot(
            provider,
            Waiter::Caller(caller, id),
            Some(who),
            needs,
            method,
            params,
            deadline,
            out,
        );
    }

    /// What `caller` needs to hold for a call to `provider`: the call's own permission, from
    /// its params, and what the lease its params name was handed out under, so a call under
    /// way can't give back a lease that ended meanwhile (§8.5).
    fn call_needs(
        &self,
        provider: ConnId,
        caller: ConnId,
        method: &str,
        params: &Value,
    ) -> Vec<Capability> {
        let mut needs: Vec<Capability> = needed_capability(method, params).into_iter().collect();
        if let Some(c) = self.conns.get(&caller) {
            needs.extend(Self::lease_need(&c.caps, method));
        }
        let held = match (
            self.conns.get(&provider).map(|c| &c.who),
            named_lease(params),
        ) {
            (Some(Who::Module { id, .. }), Some(l)) => self
                .leases
                .get(&(id.clone(), l.to_string()))
                .filter(|held| held.holder == caller),
            _ => None,
        };
        if let Some(held) = held {
            add_needs(&mut needs, &held.needs);
        }
        needs
    }

    #[allow(clippy::too_many_arguments)]
    fn forward_slot(
        &mut self,
        provider: ConnId,
        waiter: Waiter,
        slot: Option<String>,
        needs: Vec<Capability>,
        method: &str,
        params: Value,
        deadline: Instant,
        out: &mut Vec<Out>,
    ) {
        let n = self.next_call;
        self.next_call += 1;
        self.add_pending(
            (provider, n),
            Pending {
                waiter,
                deadline,
                slot,
                method: method.to_string(),
                needs,
            },
        );
        out.push(Out::Send(
            provider,
            json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params}),
        ));
    }

    /// Routes a provider method (§8.3): to the ready provider, or error 2 / −32601 (§8.1).
    fn route(
        &mut self,
        conn: ConnId,
        id: Value,
        method: &str,
        params: Value,
        now: Instant,
        out: &mut Vec<Out>,
    ) {
        self.last_now = now;
        // By-name params only (§8.5, v1.14): the lease check reads `lease` by name, so a call
        // whose params are positional could carry another caller's lease past it.
        if !(params.is_object() || params.is_null()) {
            return out.push(Out::Send(
                conn,
                error(
                    &id,
                    code::INVALID_PARAMS,
                    "invalid params",
                    Some("A routed call's params must be an object."),
                ),
            ));
        }
        let deadline = now + self.settings.call_timeout;
        let live = self
            .routes
            .iter()
            .filter(|r| covers(&r.pattern, method))
            .max_by_key(|r| r.pattern.len())
            .map(|r| r.module.clone());
        // The grant never carries a name that resets, flashes, erases or re-bonds (#1155-B): the
        // answer is the same as for a method nobody provides.
        if live.as_deref() == Some(LEGACY_FOXGLOVE_ID)
            && never_name(method)
            && GRANT_AREAS.iter().any(|a| covers(a, method))
        {
            return out.push(Out::Send(
                conn,
                error(&id, code::METHOD_NOT_FOUND, "method not found", None),
            ));
        }
        if let Some(m) = &live {
            if let Some(p) = self.ready_conn(m) {
                // A lease is named only by its holder (§8.5, v1.14): a forged, guessed, ended or
                // another caller's id never reaches the provider.
                if let Some(e) = self.lease_refusal(conn, m, &id, &params) {
                    return out.push(Out::Send(conn, e));
                }
                // The per-caller bound first: a caller with MAX_INFLIGHT_PER_CALLER calls
                // unanswered at this provider gets BUSY and nothing is forwarded (#1156 M2).
                // Counted per caller module or tool, not per connection.
                let who = self.caller_key(conn);
                if !self.admits(p, &who, method) {
                    return out.push(Out::Send(conn, error(&id, code::BUSY, "busy", None)));
                }
                // The holder gives a lease back: the provider is told it ended (§8.5).
                let released = method
                    .ends_with(".release")
                    .then(|| named_lease(&params))
                    .flatten()
                    .map(|l| (m.clone(), l.to_string()))
                    .filter(|k| self.leases.get(k).is_some_and(|l| l.holder == conn));
                self.forward_counted(p, conn, id, method, params, deadline, out);
                if let Some(k) = released {
                    self.leases.remove(&k);
                    self.lease_closed(&k.0, &k.1, "released", out);
                }
                return;
            }
        }
        // Not live: a module whose catalog entry provides it, an adopted module whose manifest
        // declares it (it has no catalog entry), or the last registration.
        let owner = live
            .or_else(|| {
                self.modules
                    .values()
                    .filter(|m| {
                        // A reserved area is only ever a first-party module's: a third-party
                        // entry that lists one is never queued its calls (#1156).
                        (matches!(m.holder, Holder::FirstParty | Holder::ModulesModule)
                            || !FIRST_PARTY_AREAS.iter().any(|a| covers(a, method)))
                            && m.catalog_provide
                                .as_ref()
                                .is_some_and(|c| c.iter().any(|c| covers(c, method)))
                    })
                    // One that holds the grant before one that doesn't.
                    .max_by_key(|m| Caps::parse(&m.granted).provides(method))
                    .map(|m| m.id.clone())
            })
            .or_else(|| {
                // The same check as `module.register`, so an adopted module is never queued
                // calls it could not provide; the lowest id wins, never a hash order.
                self.modules
                    .values()
                    .filter(|m| {
                        m.registered_version.is_some()
                            && self.may_provide(&m.id, &Caps::parse(&m.granted), method)
                    })
                    .map(|m| m.id.clone())
                    .min()
            });
        let Some(owner) = owner else {
            // A registered module declares the method but the user has not allowed it (#1238):
            // the caller is told where the answer is, instead of "method not found".
            if let Some(m) = self.declared_but_ungranted(method) {
                return self.refuse_ungranted(conn, &id, m, method, out);
            }
            return out.push(Out::Send(
                conn,
                error(&id, code::METHOD_NOT_FOUND, "method not found", None),
            ));
        };
        // The provider isn't running, so nobody holds a lease there (they ended with its
        // connection): a call naming one is refused, and starts nothing (§8.5, v1.14).
        if let Some(e) = self.lease_refusal(conn, &owner, &id, &params) {
            return out.push(Out::Send(conn, e));
        }
        let entry = &self.modules[&owner];
        // A catalog's provider the user has not allowed the method (an adopted owner was
        // checked above): nothing is started or queued for it.
        if entry.registered_version.is_none() && !Caps::parse(&entry.granted).provides(method) {
            return self.refuse_ungranted(conn, &id, owner, method, out);
        }
        if entry.activate_on_call {
            // The cap first: a capped caller starts nothing. Counted per caller module (or
            // tool), not per connection, so more connections buy no more room.
            let who = self.caller_key(conn);
            if self
                .queue
                .iter()
                .filter(|q| self.caller_key(q.caller) == who)
                .count()
                >= MAX_QUEUED_PER_CALLER
            {
                return out.push(Out::Send(conn, error(&id, code::BUSY, "busy", None)));
            }
            if self.module_conn(&owner).is_none() && !self.queue.iter().any(|q| q.module == owner) {
                out.push(Out::Activate(owner.clone()));
            }
            self.queue.push_back(Queued {
                module: owner,
                caller: conn,
                id,
                method: method.into(),
                params,
                deadline,
            });
            return;
        }
        let reason = format!("Waiting for {}", entry.name);
        out.push(Out::Send(
            conn,
            error(&id, code::DISCONNECTED, "disconnected", Some(&reason)),
        ));
    }

    /// Whether the fact key or pattern `name` is one the caller on `conn` never reads: an app
    /// fact, asked about by a program outside Hideout (S1), whatever that program was allowed.
    /// Every road a fact takes to a caller asks here: `facts.get`, `facts.list`,
    /// `facts.subscribe` and each `facts.changed`.
    fn kept_from(&self, conn: ConnId, name: &str) -> bool {
        use hideout_contract::permission::{app_fact_pattern, first_party_fact};
        let who = self.conns.get(&conn).map(|c| &c.who);
        if app_fact_pattern(name) && matches!(who, Some(Who::Tool { .. })) {
            return true;
        }
        // The names of the running games (#2022): never a program outside Hideout's. An app
        // (a module) asks for it and the user's Allow decides.
        first_party_fact(name) && matches!(who, Some(Who::Tool { .. }))
    }

    #[allow(clippy::too_many_arguments)]
    fn channel_open(
        &mut self,
        conn: ConnId,
        who: &Who,
        caps: &Caps,
        id: Value,
        params: &Value,
        now: Instant,
        out: &mut Vec<Out>,
    ) {
        let module = params["module"].as_str().unwrap_or_default().to_string();
        let channel = params["channel"].as_str().unwrap_or_default().to_string();
        // For the provider's log only (§8.4). A program writes its own name, so the name
        // arrives as one line, cut, with no quote mark.
        let consumer = match who {
            Who::Tool { name, .. } => format!(
                "tool:{}",
                hideout_contract::module::unquoted_line(name, Self::LOG_NAME_MAX)
                    .unwrap_or_else(|| "A program".into())
            ),
            Who::Module { id, .. } => format!("module:{id}"),
            Who::New => String::new(),
        };
        let mcp = matches!(
            who,
            Who::Tool {
                holder: Holder::Mcp,
                ..
            }
        );
        let risk = self
            .modules
            .get(&module)
            .and_then(|m| m.channel_risk.get(&channel))
            .map(String::as_str);
        if mcp && risk == Some("keys") {
            let reason = "Key presses are never shared with AI agents";
            return out.push(Out::Send(conn, denied(&id, Some(reason))));
        }
        // Any program outside Hideout: a keys-class or unknown-class channel is an app's alone.
        if matches!(who, Who::Tool { .. })
            && hideout_contract::capability::tool_class(
                &Capability::ChannelOpen {
                    module: module.clone(),
                    channel: channel.clone(),
                },
                risk,
            ) == hideout_contract::capability::ToolClass::Never
        {
            let reason = "Hideout never lets a program outside Hideout open this. Only an app you allowed in Hideout can.";
            return out.push(Out::Send(conn, denied(&id, Some(reason))));
        }
        let revoked = self.conns.get(&conn).is_some_and(|c| c.revoked);
        if revoked || self.channels_held(conn) || !caps.opens(&module, &channel) {
            let reason = self.channel_refusal(conn, &module, &channel);
            return out.push(Out::Send(conn, denied(&id, Some(&reason))));
        }
        let nonce = fresh_secret();
        let waiter = Waiter::Channel {
            caller: conn,
            id,
            nonce: nonce.clone(),
            module: module.clone(),
            channel: channel.clone(),
        };
        self.create_channel(&module, &channel, &consumer, None, nonce, waiter, now, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn create_channel(
        &mut self,
        module: &str,
        channel: &str,
        consumer: &str,
        asking: Option<(&str, &str)>,
        nonce: String,
        waiter: Waiter,
        now: Instant,
        out: &mut Vec<Out>,
    ) {
        let registered = self
            .channels
            .get(module)
            .is_some_and(|c| c.iter().any(|c| c == channel));
        match self.ready_conn(module) {
            Some(p) if registered && self.still_offers(p, module, channel) => {
                let mut params = json!({"channel": channel, "consumer": consumer, "nonce": nonce});
                // Who the pipe is for (v1.10, #1092): the provider admits that process only,
                // and lets its AppContainer in when it runs in one.
                let (pid, sid) = match &waiter {
                    Waiter::Channel { caller, .. } => self
                        .conns
                        .get(caller)
                        .map_or((None, None), |c| (c.pid, c.app_container.clone())),
                    // The hub's own panel host reads the stream.
                    _ => (Some(std::process::id()), None),
                };
                if let Some(pid) = pid {
                    params["consumer_pid"] = json!(pid);
                }
                if let Some(sid) = sid {
                    params["consumer_sid"] = json!(sid);
                }
                // The panel and node whose stream asks (v1.33), from the hub's panel host.
                if let Some((panel, node)) = asking {
                    params["panel"] = json!(panel);
                    params["node"] = json!(node);
                }
                let deadline = now + self.settings.call_timeout;
                self.forward(p, waiter, "channel.create", params, deadline, out);
            }
            Some(p) => self.no_channel(waiter, p, module, channel, out),
            None => {
                let name = self.modules.get(module).map_or(module, |m| m.name.as_str());
                let reason = format!("Waiting for {name}");
                self.fail(
                    waiter,
                    code::DISCONNECTED,
                    "disconnected",
                    Some(&reason),
                    out,
                )
            }
        }
    }

    /// Whether app `module`, holding `caps`, may offer `channel` (§8.4). The manifest's
    /// `provides = ["channel:<name>"]` offers it as the grant `channel.offer:<name>` does,
    /// unless the app asks for that permission and isn't allowed it (v1.26): a channel is
    /// always under the app's own id, and the catalog still decides for an app that has an
    /// entry (§6.2). Asked at registration and again at every use.
    fn may_offer(&self, module: &str, caps: &Caps, channel: &str) -> bool {
        let declared =
            self.declares_channel(module, channel) && !self.offer_off(module, caps, channel);
        (caps.offers(channel) || declared) && self.catalog_allows(module, channel)
    }

    /// Whether `module`, holding `caps`, asks to offer `channel` and isn't allowed it.
    fn offer_off(&self, module: &str, caps: &Caps, channel: &str) -> bool {
        self.asked_but_off(
            module,
            caps,
            |c| matches!(c, Capability::ChannelOffer(n) if n == channel),
        )
    }

    /// Whether some Allow could let `module` offer `channel`: it declares or asks for it.
    fn could_offer(&self, module: &str, channel: &str) -> bool {
        let offer = Capability::ChannelOffer(channel.into());
        let asks = self
            .asked_manifest
            .get(module)
            .is_some_and(|a| a.contains(&offer));
        (asks || self.declares_channel(module, channel)) && self.catalog_allows(module, channel)
    }

    fn declares_channel(&self, module: &str, channel: &str) -> bool {
        self.channels_decl
            .get(module)
            .is_some_and(|d| d.iter().any(|d| d == channel))
    }

    /// Whether the app is known and its catalog entry, if it has one, lists `channel`.
    fn catalog_allows(&self, module: &str, channel: &str) -> bool {
        self.modules
            .get(module)
            .is_some_and(|e| e.catalog_provide.is_none() || e.channel_risk.contains_key(channel))
    }

    /// [`Router::may_offer`] for what the provider connection `conn` holds now. A revoked or
    /// held one offers nothing.
    fn still_offers(&self, conn: ConnId, module: &str, channel: &str) -> bool {
        self.conns.get(&conn).is_some_and(|c| {
            !c.revoked && !self.channels_held(conn) && self.may_offer(module, &c.caps, channel)
        })
    }

    /// Refuses a channel open the provider connection `provider` can't serve. The reason names
    /// the Allow when that is what is missing; otherwise it is a channel the app doesn't have.
    fn no_channel(
        &mut self,
        waiter: Waiter,
        provider: ConnId,
        module: &str,
        channel: &str,
        out: &mut Vec<Out>,
    ) {
        let not_allowed = self.conns.get(&provider).is_some_and(|c| {
            !c.revoked
                && !self.channels_held(provider)
                && self.could_offer(module, channel)
                && self.offer_off(module, &c.caps, channel)
        });
        let name = self.modules.get(module).map_or(module, |m| m.name.as_str());
        let reason = if not_allowed {
            format!(
                "{name} isn't allowed to offer {channel}. Allow it in Hideout's permissions for \
                 {name}."
            )
        } else {
            format!(
                "{name} has no channel called {channel}. Check the channel name, or update {name}."
            )
        };
        let host = matches!(waiter, Waiter::Host { .. });
        self.fail(
            waiter,
            code::METHOD_NOT_FOUND,
            "method not found",
            Some(&reason),
            out,
        );
        // The panel host words this refusal apart: an Allow undoes it.
        if host && not_allowed {
            if let Some(Out::HostChannel { result: Err(e), .. }) = out.last_mut() {
                e["data"]["not_allowed"] = json!(true);
            }
        }
    }

    /// Who a channel handed to the connection `caller` is kept under. `None` for a program the
    /// hub can't identify: it is never allowed more than any program may open without asking.
    fn consumer_of(&self, caller: ConnId) -> Option<Consumer> {
        match &self.conns.get(&caller)?.who {
            Who::Module { id, .. } => Some(Consumer::App(id.clone())),
            Who::Tool { .. } => self
                .tool_identity(caller)
                .map(|i| Consumer::Tool(i.image_path)),
            Who::New => None,
        }
    }

    /// Notes a channel handed out, so that it can be ended later. One past a limit ends at
    /// its provider now.
    fn keep_channel(&mut self, handed: Handed, out: &mut Vec<Out>) {
        for old in self.handed.keep(handed) {
            channel_closed_to(old.provider, &old.channel, old.pid, out);
        }
    }

    /// A provider connection's display name, for refusals.
    fn provider_name(&self, conn: ConnId) -> String {
        match self.conns.get(&conn).map(|c| &c.who) {
            Some(Who::Module { id, .. }) => {
                self.modules.get(id).map_or(id.clone(), |m| m.name.clone())
            }
            _ => "This app".into(),
        }
    }

    /// What the channel grant needs of a provider connection (§8.4).
    fn provider(&self, conn: ConnId) -> crate::channels::Provider {
        let c = self.conns.get(&conn);
        crate::channels::Provider {
            name: self.provider_name(conn),
            pid: c.and_then(|c| c.pid),
            app_container: c.and_then(|c| c.app_container.clone()),
        }
    }

    /// The hub's panel host opens a module's stream channel (§5.4): the same grant as any
    /// consumer, the module's own `channel.offer`. The answer comes as [`Out::HostChannel`].
    pub fn open_host_channel(&mut self, module: &str, channel: &str, now: Instant) -> Vec<Out> {
        self.host_channel(module, channel, None, now)
    }

    /// [`Router::open_host_channel`] for one stream node: `channel.create` also names the panel
    /// and the node that ask (v1.33), so a provider can tell its pages apart.
    pub fn open_stream_channel(
        &mut self,
        module: &str,
        channel: &str,
        panel: &str,
        node: &str,
        now: Instant,
    ) -> Vec<Out> {
        self.host_channel(module, channel, Some((panel, node)), now)
    }

    fn host_channel(
        &mut self,
        module: &str,
        channel: &str,
        asking: Option<(&str, &str)>,
        now: Instant,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        let nonce = fresh_secret();
        let waiter = Waiter::Host {
            module: module.into(),
            channel: channel.into(),
            nonce: nonce.clone(),
        };
        self.create_channel(
            module,
            channel,
            HOST_CONSUMER,
            asking,
            nonce,
            waiter,
            now,
            &mut out,
        );
        out
    }

    /// A call from the hub to a ready module (`module.drain`, `settings.get`, `ui.event`, ...).
    /// The answer comes as [`Out::HubResult`] with `tag`.
    pub fn call_module(
        &mut self,
        module: &str,
        method: &str,
        params: Value,
        tag: u64,
        now: Instant,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        match self.module_conn(module) {
            Some(p) => {
                let deadline = now + self.settings.call_timeout;
                self.forward(p, Waiter::Hub(tag), method, params, deadline, &mut out);
            }
            None => self.fail(
                Waiter::Hub(tag),
                code::DISCONNECTED,
                "disconnected",
                None,
                &mut out,
            ),
        }
        out
    }
}
