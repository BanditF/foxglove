//! The local route (plan A3 §3, slice S2): Claude on this PC through a model server, with no key
//! and no cloud. Everything about the server, its command-line tool and its models is data
//! ([`LOCAL_TOML`]: `runtimes/lm-studio.toml` and `models.toml`, the engine registry, G1); this is the sequence On-call proved in
//! `local-test-route.ps1`, in Rust:
//!
//! 1. **Reservation.** While the GPU is set aside for a game (the `gpu.reserved` fact, or
//!    Thicket's reservation file), or Gaming mode is on (the hub's `hub.gaming` fact, read live
//!    through [`Machine::gaming`] up to just before the load tool runs), nothing starts.
//! 2. **Server.** One read of the model list. The server is shared (Hub, 12/08) and the
//!    Workbench never starts or stops it itself. When nothing answers, [`warm`] asks the hub to
//!    start it (`local.service.start`, A3 S2b, #1762), which runs it apart from every job and
//!    stops it again only if the hub started it; when the hub can't, Send is refused with what
//!    to do in the server (S2's words, with Retry). No started-record is written here, so
//!    nothing of Thicket's stops it on our behalf either.
//! 3. **Model.** The first `[[model]]` that is on this PC and fits the free graphics memory (a
//!    measured `vram_mib`, else its size and GPU share plus `reserve_mib`); an unknown reading
//!    counts as fitting. One already loaded is used as it is.
//! 4. **Load.** Under Thicket's GPU lock (the same byte-0 lock and holder record), `lms load`
//!    with the idle TTL, the context (always sent: the tool ignores a saved one) and the GPU
//!    share; then the list is read again for the context it really got.
//! 5. **Engine.** The route's `[env]`, filled in, for [`hideout_acp::ChildEnv::add_route_env`].
//!
//! Only a model loaded here is ever unloaded here ([`LocalRoute::release`]): when the last local
//! engine closes, when the GPU is set aside for a game and no local reply runs, and when Hideout
//! quits. The server's own TTL unloads it too, even if Hideout was killed; and the loads are kept
//! in a small record in the app's data folder ([`record`], SD2), so a restarted Workbench takes
//! over what a dead one left ([`LocalRoute::adopt`]) and lets it go on the ordinary idle timer.
//!
//! Every outside effect goes through [`Machine`]: the real one ([`real::RealMachine`]) in the
//! app, a recorder in tests. Nothing here polls: each wait is one event with a time limit.

pub mod across;
pub mod gpu;
pub mod http;
pub mod ladder;
pub mod lock;
pub mod models;
pub mod proc;
pub mod real;
pub mod record;
pub mod roles;
pub mod tool;
pub mod vram;
pub mod warm;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hideout_acp::model::Failure;
use hideout_acp::{Auth, ChildEnv, EngineProblem};
use serde::Deserialize;
use serde_json::Value;

use crate::page::shown_name;

pub use ladder::{Cause, Short};
pub use roles::{Offered, PageWakes, RoleSpec, Roles, Seen};

/// The shipped runtime file (G1): what is true of the one model server, `runtimes/lm-studio.toml`.
pub const RUNTIME_TOML: &str = include_str!("../runtimes/lm-studio.toml");
/// The shipped models file (G1): each model with its `runtime`, `kind` and `roles`.
pub const MODELS_TOML: &str = include_str!("../models.toml");
/// The route's data as shipped: the two files as one text in the old single-file layout
/// (`routes/local.toml`), which [`LocalSpec::parse`] still reads, so a copy of either layout
/// reads the same.
pub const LOCAL_TOML: &str = concat!(
    include_str!("../runtimes/lm-studio.toml"),
    "\n",
    include_str!("../models.toml")
);

/// The id of the one runtime this route drives, and what a model without a `runtime` means.
pub const RUNTIME_LM_STUDIO: &str = "lm-studio";
/// The kinds of model the data knows. Only `chat` is run; the others are known so a later runtime
/// can list them, and a model of a kind its runtime doesn't list is refused when the data loads.
pub const KNOWN_CAPABILITIES: [&str; 1] = ["images"];
pub const KNOWN_KINDS: [&str; 4] = ["chat", "vision", "image", "video"];
/// The most roles one model may carry, and the longest role name.
pub const MAX_ROLES: usize = 8;
pub const MAX_ROLE_LEN: usize = 32;
/// The longest switch time (`switch_s`) the data may say, in seconds.
pub const SWITCH_MAX_S: u64 = 600;
/// Said (in the log, never on a page: no shipped data reaches it) for a model whose runtime this
/// app has no file for.
pub const NEEDS_NEWER_APP: &str =
    "this model needs a runtime this app doesn't have yet: update the app, or take that model out of the models file";

/// The most list entries read from the server.
pub const MAX_LISTED: usize = 500;
/// The longest model id taken from the server (it is passed to the tool as one argument).
pub const MAX_ID: usize = 200;

/// The idle time when the data says nothing or says something damaged: 2 minutes (SD7, from
/// On-call's measured cold wake of about 20 s). The shipped data says the same.
pub const IDLE_DEFAULT_S: u64 = 120;
/// The shortest and longest idle time the data may ask for, in seconds.
pub const IDLE_MIN_S: u64 = 10;
pub const IDLE_MAX_S: u64 = 3600;
/// What a load's own `--ttl` adds to the idle time, so the server never undercuts it and a
/// Workbench that was killed still frees the card a minute after the idle time.
pub const TTL_SLACK_S: u64 = 60;

fn default_runtime() -> String {
    RUNTIME_LM_STUDIO.to_string()
}

fn default_kind() -> String {
    "chat".to_string()
}

fn default_kinds() -> Vec<String> {
    vec![default_kind()]
}

fn default_idle_s() -> u64 {
    IDLE_DEFAULT_S
}

/// `idle_s`, read leniently: a wrong type, a fraction or a number outside
/// [`IDLE_MIN_S`]..=[`IDLE_MAX_S`] is the default (one log line, never an error: a damaged value
/// never stops the app).
fn lenient_idle_s<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let v = toml::Value::deserialize(d)?;
    match v.as_integer().and_then(|n| u64::try_from(n).ok()) {
        Some(n) if (IDLE_MIN_S..=IDLE_MAX_S).contains(&n) => Ok(n),
        _ => {
            log::warn!(
                "workbench: the route's idle_s isn't a whole number from {IDLE_MIN_S} to {IDLE_MAX_S}: \
                 {IDLE_DEFAULT_S} is used"
            );
            Ok(IDLE_DEFAULT_S)
        }
    }
}

/// The route's data (`runtimes/lm-studio.toml` + `models.toml`), read and checked.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSpec {
    /// This runtime's id, which a model's `runtime` names (G1). Only `lm-studio` is driven here.
    #[serde(default = "default_runtime")]
    pub id: String,
    /// The kinds of model this runtime can run (G1): `chat` unless the data says more.
    #[serde(default = "default_kinds")]
    pub kinds: Vec<String>,
    /// The server's name, said only where the user must act in it ("LM Studio").
    pub name: String,
    /// Where the server answers, on this PC only.
    pub address: String,
    /// The tool's path, `%NAME%` expanded from this user's environment.
    pub lms: String,
    pub ttl_s: u64,
    /// Seconds idle, then the Workbench lets its model go (SD1): data, 10 to 3600, default 120.
    /// A value that isn't a whole number in that range is the default, with one log line.
    #[serde(default = "default_idle_s", deserialize_with = "lenient_idle_s")]
    pub idle_s: u64,
    pub check_s: u64,
    pub load_s: u64,
    pub unload_s: u64,
    /// Thicket's GPU lock file: from `runtimes/arbiter.toml` ([`gpu::Arbiter::gpu_lock`]), the one
    /// place that names it. A copy of an older route file may still carry its own `gpu_lock`
    /// line, which wins for that copy and is checked like the data's.
    #[serde(default)]
    pub gpu_lock: PathBuf,
    pub lock_wait_s: u64,
    pub unload_lock_wait_s: u64,
    /// Thicket's gaming reservation file: from the arbiter's data like `gpu_lock`.
    #[serde(default)]
    pub reservation: PathBuf,
    pub reserve_mib: u64,
    /// The context sizes tried, largest first (plan W3-1): a model goes down it while the free
    /// graphics memory is short, and stops at the last step at or under its everyday size.
    #[serde(default = "ladder::default_ladder")]
    pub ladder: Vec<u64>,
    /// The largest Long size any model may be given (plan W3-2), from data: a size in the
    /// per-PC model file above it is not offered.
    #[serde(default = "ladder::default_long_max")]
    pub long_max: u64,
    /// The most graphics memory (MiB) a measured Long need may say: the recall command refuses
    /// more (a typing slip, not a measurement).
    #[serde(default = "ladder::default_long_mib_max")]
    pub long_mib_max: u64,
    pub default_gpu: String,
    /// The name each load of ours is given (`{pid}`, `{n}` filled in), so only that instance
    /// is ever unloaded.
    pub identifier: String,
    /// The server as the hub starts it (A3 S2b): the manifest's `[[local_service]]`.
    pub service: ServiceSpec,
    pub list: ListSpec,
    pub commands: Commands,
    pub env: BTreeMap<String, String>,
    /// (G2) What the models are for, in the order the page offers them (`[[role]]` of the models
    /// file); the first is what a conversation with no role runs on. Empty in an older copy of
    /// the data: then no start is filtered by role.
    #[serde(default)]
    pub role: Vec<RoleSpec>,
    /// (G2) What the Workbench page with no conversation wakes ([`PageWakes`]); the runtime file's
    /// own key.
    #[serde(default)]
    pub page_wakes: PageWakes,
    pub model: Vec<ModelSpec>,
}

/// The server as the hub starts it (`[service]`, A3 S2b): the id of the Workbench manifest's
/// `[[local_service]]` and the same commands, which are the hub's to run (a test keeps the two
/// the same; nothing here runs them).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceSpec {
    pub id: String,
    /// The manifest's `start_s`: the longest the hub's start takes.
    pub start_s: u64,
    pub start: Vec<Vec<String>>,
    pub stop: Vec<Vec<String>>,
    pub health: String,
    /// The manifest's `stop_with_app` (contract 1.44): the hub stops the server it started when
    /// Hideout quits. Read only so a test keeps it the same as the manifest's.
    #[serde(default)]
    pub stop_with_app: bool,
}

/// How the server lists its models.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListSpec {
    pub path: String,
    pub list_key: String,
    pub id_field: String,
    pub size_field: String,
    pub loaded_field: String,
    /// A dotted path inside one loaded instance.
    pub loaded_context: String,
}

/// The tool's commands; `{model}`, `{ttl}`, `{context}` and `{gpu}` are filled in.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commands {
    pub load: Vec<String>,
    pub unload: Vec<String>,
}

/// One model the route may load, the same keys as Thicket's `local_models.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSpec {
    /// The runtime that runs it (G1): the id of a file in `runtimes/`; `lm-studio` when left out.
    #[serde(default = "default_runtime")]
    pub runtime: String,
    /// What it makes (G1): `chat`; `vision`, `image` and `video` are known and unused so far.
    #[serde(default = "default_kind")]
    pub kind: String,
    /// Roles (G1, read since G2): short names such as `catcher` or `reasoner`. A start walks only
    /// the entries that name its role; a role no `[[role]]` lists is carried and never offered.
    #[serde(default)]
    pub roles: Vec<String>,
    /// A pattern on the server's id: `*` is anything, case ignored.
    #[serde(rename = "match")]
    pub pattern: String,
    /// What the page says when the server doesn't list it.
    pub name: String,
    /// The context it is tried at first (`context_length` in a hand-edited copy).
    #[serde(alias = "context_length")]
    pub everyday_context: u64,
    #[serde(default)]
    pub gpu_offload: Option<f64>,
    /// The measured peak on this PC at the everyday size, context included.
    #[serde(default)]
    pub vram_mib: Option<u64>,
    /// Measured peaks at other ladder steps (`{ 131072 = 26000 }`): beat the straight-line
    /// estimate.
    #[serde(default)]
    pub vram_mib_at: BTreeMap<String, u64>,
    /// (G2) What switching to this model from another of ours measured, in seconds (unload and
    /// load together): 1 to 600. The page says "about {n} seconds" from it (or "usually {min} to {n}
    /// seconds" with the two below), and says no number when it is missing.
    #[serde(default)]
    pub switch_s: Option<u64>,
    /// What the quick switches measured at the fast end, in seconds: 1 to `switch_s`. The page
    /// says "usually {min} to {switch_s} seconds". Missing: no low end is said.
    #[serde(default)]
    pub switch_min_s: Option<u64>,
    /// The slowest switch measured, in seconds (a slow disk reads a model at a third of the
    /// speed): `switch_s` to 600. Missing means not measured, never 0; the page then says only
    /// the typical time.
    #[serde(default)]
    pub switch_max_s: Option<u64>,
    /// (G2b) True when `vram_mib` and `vram_mib_at` are readings of this model's own use, taken on
    /// this PC. Then the data must have a reading for every size the model is tried at: a size
    /// with no reading is never left to a guess.
    #[serde(default)]
    pub mib_measured: bool,
    /// (G2b) Context sizes that are loaded only when the card holds no other model of ours (a
    /// swap-in): such a size is never picked to load beside another model, whatever the free
    /// reading says.
    #[serde(default)]
    pub swap_only: Vec<u64>,
    /// What this model was measured to do, beyond text (`images`: it read a picture correctly on
    /// this PC). A name here is a reading, never a guess from the model's listing: a picture
    /// request is offered only to a model that has it.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// (#1845) What this model was measured to use beside another model of ours, loaded together
    /// (`[[model.pair]]`). One row serves both models of the pair, whichever is the one asked.
    #[serde(default)]
    pub pair: Vec<Pair>,
}

/// (#1845) One measured pairing: this model at `context` and the model named `with` at
/// `with_context`, both on the card at once. The sizes are readings taken on this PC, never
/// estimates: a row that is not marked `mib_measured` is never used to say a pair fits.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    /// The other model's `name`.
    pub with: String,
    /// This model's context in the reading.
    pub context: u64,
    /// The other model's context in the reading.
    pub with_context: u64,
    /// The card's use by both together, MiB (less than the two alone when they share overhead).
    pub mib: u64,
    /// The other model's own use alone at `with_context`, MiB: what is given back when it is
    /// the one loaded, so the pair needs `mib - with_mib` free beside it.
    pub with_mib: u64,
    /// True when `mib` and `with_mib` are readings taken on this PC.
    #[serde(default)]
    pub mib_measured: bool,
    /// True when the pair was measured to spill past the card's own memory (first words slow,
    /// main memory growing) even though the card's numbers fit: it is never loaded together.
    #[serde(default)]
    pub spills: bool,
    /// The day the pair was measured (`YYYY-MM-DD`).
    pub measured_on: String,
}

impl Pair {
    /// Whether the pair is known to fit with `free` MiB showing beside the model already loaded.
    /// Only a measured, non-spilling row with a known free reading says yes: a missing reading
    /// is never 0 and never "fits".
    pub fn admits(&self, free: Option<u64>) -> bool {
        gpu::budget::admit_pair(self.need(), free, 0) == gpu::budget::Admit::Fits
    }

    /// What the row says about the pair, for the budget's rule: a spilling row is `Spills`, a row
    /// not marked measured is `Unmeasured`. (The route keeps no margin for a pair: the rows were
    /// measured with the desktop running and the tests pin the exact boundary.)
    pub fn need(&self) -> gpu::budget::PairNeed {
        if self.spills {
            gpu::budget::PairNeed::Spills
        } else if !self.mib_measured {
            gpu::budget::PairNeed::Unmeasured
        } else {
            gpu::budget::PairNeed::Measured {
                together: self.mib,
                other_alone: self.with_mib,
            }
        }
    }
}

impl LocalSpec {
    /// Reads and checks a route file.
    ///
    /// What must hold: the address is on this PC (`127.0.0.1`, `localhost` or `[::1]`, a port,
    /// no path); every `[env]` name is one a route may set; there is at least one model; every
    /// command has words; every time limit is above 0.
    pub fn parse(text: &str) -> Result<LocalSpec, EngineProblem> {
        let s: LocalSpec =
            toml::from_str(text).map_err(|e| EngineProblem::Spec(e.message().to_string()))?;
        Self::check(s)
    }

    /// Reads the route from its two files (G1): the runtime's own keys and the models file
    /// (`[[model]]` tables only). The same checks as [`LocalSpec::parse`]; a runtime file that
    /// lists models, or a models file that holds anything but models, is refused.
    pub fn from_parts(runtime: &str, models: &str) -> Result<LocalSpec, EngineProblem> {
        let spec = |e: toml::de::Error| EngineProblem::Spec(e.message().to_string());
        let mut route: toml::Table = toml::from_str(runtime).map_err(spec)?;
        let mut file: toml::Table = toml::from_str(models).map_err(spec)?;
        if route.contains_key("model") || route.contains_key("role") {
            return Err(EngineProblem::Spec(
                "a runtime file lists no models: they are in the models file".to_string(),
            ));
        }
        if file.keys().any(|k| k != "model" && k != "role") {
            return Err(EngineProblem::Spec(
                "the models file holds only models and their roles".to_string(),
            ));
        }
        if let Some(v) = file.remove("role") {
            route.insert("role".to_string(), v);
        }
        route.insert(
            "model".to_string(),
            file.remove("model")
                .unwrap_or_else(|| toml::Value::Array(Vec::new())),
        );
        let s: LocalSpec = route.try_into().map_err(spec)?;
        Self::check(s)
    }

    fn check(mut s: LocalSpec) -> Result<LocalSpec, EngineProblem> {
        let bad = |m: &str| Err(EngineProblem::Spec(m.to_string()));
        // The lock and reservation files come from the arbiter's data unless an older copy of this
        // file names its own; either way a path that hides where it is is refused.
        let arbiter = gpu::Arbiter::shipped();
        if s.gpu_lock.as_os_str().is_empty() {
            s.gpu_lock = arbiter.gpu_lock().to_path_buf();
        }
        if s.reservation.as_os_str().is_empty() {
            s.reservation = arbiter.reservation().to_path_buf();
        }
        for (what, p) in [("gpu_lock", &s.gpu_lock), ("reservation", &s.reservation)] {
            gpu::check_path(what, p).map_err(|e| EngineProblem::Spec(e.0))?;
        }
        if http::loopback(&s.address).is_none() {
            return bad("the route's address must be a server on this PC");
        }
        if s.id != RUNTIME_LM_STUDIO {
            return bad("this route drives only the lm-studio runtime");
        }
        if s.kinds.iter().any(|k| !KNOWN_KINDS.contains(&k.as_str())) {
            return bad("a runtime lists only kinds this app knows");
        }
        if s.model.is_empty() {
            return bad("the route lists no model");
        }
        for m in &s.model {
            if m.runtime != s.id {
                return bad(NEEDS_NEWER_APP);
            }
            if !KNOWN_KINDS.contains(&m.kind.as_str()) {
                return bad("a model's kind isn't one this app knows");
            }
            if !s.kinds.contains(&m.kind) {
                return bad("a model's kind isn't one its runtime can run");
            }
            let short = |r: &String| {
                !r.is_empty()
                    && r.len() <= MAX_ROLE_LEN
                    && r.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'
                    })
            };
            if m.roles.len() > MAX_ROLES || !m.roles.iter().all(short) {
                return bad("a model's roles are short lowercase names");
            }
            if m.capabilities
                .iter()
                .any(|c| !KNOWN_CAPABILITIES.contains(&c.as_str()))
            {
                return bad("a model's capabilities are ones this app knows");
            }
        }
        if s.ladder.is_empty() || s.ladder.contains(&0) || s.ladder.windows(2).any(|w| w[0] <= w[1])
        {
            return bad("the ladder lists context sizes, largest first");
        }
        if s.long_max <= s.ladder[0] {
            return bad("the largest Long size is above the ladder's top");
        }
        for m in &s.model {
            let steps_ok = m.vram_mib_at.iter().all(|(k, v)| {
                k.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == *k) && *v > 0
            });
            if m.everyday_context == 0 || !steps_ok {
                return bad("a model's context sizes and measured needs are plain numbers above 0");
            }
            // (G2) A chat model's smallest size is the ladder's floor: the engine's own
            // instructions and tools take about 22K before the first word, so a smaller
            // window could not hold one turn.
            if m.kind == "chat"
                && s.ladder
                    .last()
                    .is_some_and(|floor| m.everyday_context < *floor)
            {
                return bad("a chat model's everyday context is at least the ladder's last step");
            }
            if m.switch_s.is_some_and(|n| !(1..=SWITCH_MAX_S).contains(&n)) {
                return bad("a model's switch time is from 1 to 600 seconds");
            }
            if let Some(lo) = m.switch_min_s {
                if m.switch_s.is_none_or(|n| !(1..=n).contains(&lo)) {
                    return bad("a model's quickest switch time is from 1 second up to its usual switch time, which must be set");
                }
            }
            if let Some(hi) = m.switch_max_s {
                if m.switch_s.is_none_or(|n| !(n..=SWITCH_MAX_S).contains(&hi)) {
                    return bad("a model's slowest switch time is from its usual switch time up to 600 seconds, and the usual time must be set");
                }
            }
            // (G2b) A measured model has a reading at every size it is tried at; a missing
            // reading is never taken as 0 or as "fits".
            if m.mib_measured
                && (m.vram_mib.is_none()
                    || s.rungs(m).iter().any(|r| {
                        *r != m.everyday_context && !m.vram_mib_at.contains_key(&r.to_string())
                    }))
            {
                return bad("a measured model has a reading at every size it is tried at");
            }
            if m.swap_only.iter().any(|r| !s.rungs(m).contains(r)) {
                return bad("a swap-in size is one the model is tried at");
            }
            // (#1845) A measured pair names another model of ours and has plain numbers: the
            // two together are never below the other alone.
            // The two together are always above the other alone, so a row with them equal
            // (which would admit with nothing free) is refused.
            let today = today_days();
            if m.pair.iter().any(|p| {
                p.with == m.name
                    || !s.model.iter().any(|o| o.name == p.with)
                    || p.context == 0
                    || p.with_context == 0
                    || p.mib == 0
                    || p.with_mib == 0
                    || p.mib <= p.with_mib
                    || !date_days(&p.measured_on).is_some_and(|d| d <= today)
            }) {
                return bad("a pair names another model, with sizes above 0 and a measured day that is a date not in the future");
            }
        }
        // (#1845) A pairing is measured once: the same two models at the same two sizes, written
        // on either model's entry, is two rows for one reading and is refused.
        type Side<'a> = (&'a str, u64);
        let mut seen: Vec<(Side<'_>, Side<'_>)> = Vec::new();
        for m in &s.model {
            for p in &m.pair {
                let (a, b) = (
                    (m.name.as_str(), p.context),
                    (p.with.as_str(), p.with_context),
                );
                let key = if a <= b { (a, b) } else { (b, a) };
                if seen.contains(&key) {
                    return bad("a pair of models at two sizes is measured once");
                }
                seen.push(key);
            }
        }
        // (G2) The roles: short unique names, plain words, at most one that is woken by name.
        let short = |r: &String| {
            !r.is_empty()
                && r.len() <= MAX_ROLE_LEN
                && r.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        };
        if s.role.len() > roles::MAX_ROLE_TABLE
            || !s.role.iter().all(|r| short(&r.id))
            || s.role
                .iter()
                .enumerate()
                .any(|(i, r)| s.role[..i].iter().any(|o| o.id == r.id))
        {
            return bad("the roles are a few short lowercase names, each once");
        }
        if s.role
            .iter()
            .any(|r| r.words.as_deref().is_some_and(|w| !roles::words_ok(w)))
        {
            return bad("a role's words are 1 to 40 letters and spaces");
        }
        if s.role.iter().filter(|r| r.wake).count() > 1 {
            return bad("only one role may be the one the page wakes");
        }
        for name in s.env.keys() {
            if hideout_acp::env::route_env_name(name).is_none() {
                return Err(EngineProblem::Spec(format!("a route may not set {name}")));
            }
        }
        let c = &s.commands;
        if [&c.load, &c.unload].iter().any(|v| v.is_empty()) {
            return bad("every command needs its words");
        }
        if s.service.id.is_empty() || s.service.start.is_empty() {
            return bad("the route's server needs its id and start commands");
        }
        if !s.service.health.starts_with(&s.address) {
            return bad("the server's health address is the route's address");
        }
        if [
            s.ttl_s,
            s.check_s,
            s.load_s,
            s.unload_s,
            s.lock_wait_s,
            s.service.start_s,
        ]
        .contains(&0)
        {
            return bad("every time limit must be above 0");
        }
        let names_ours = |v: &[String]| v.iter().any(|w| w.contains("{identifier}"));
        if !s.identifier.contains("{n}")
            || !names_ours(&s.commands.load)
            || !names_ours(&s.commands.unload)
        {
            return bad("loads and unloads name the Workbench's own identifier");
        }
        if !s.list.path.starts_with('/') || s.list.path.starts_with("//") {
            return bad("the list path starts with one /");
        }
        Ok(s)
    }

    /// The shipped route.
    pub fn shipped() -> LocalSpec {
        LocalSpec::from_parts(RUNTIME_TOML, MODELS_TOML).expect("the shipped local route is valid")
    }

    /// The `--ttl` a load is given: the longer of `ttl_s` and the idle time plus a minute.
    pub fn load_ttl_s(&self) -> u64 {
        self.ttl_for(self.idle_s)
    }

    /// [`LocalSpec::load_ttl_s`] for an idle time in effect (SD3: the user's sleep setting).
    pub fn ttl_for(&self, idle_s: u64) -> u64 {
        self.ttl_s.max(idle_s.saturating_add(TTL_SLACK_S))
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// The GPU share a model loads with ("max" counts as 1.0).
    fn share(&self, m: &ModelSpec) -> f64 {
        m.gpu_offload
            .or_else(|| self.default_gpu.parse::<f64>().ok())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0)
    }

    /// `{gpu}` for a model.
    fn gpu_arg(&self, m: &ModelSpec) -> String {
        match m.gpu_offload {
            Some(g) => format!("{:?}", g.clamp(0.0, 1.0)),
            None => self.default_gpu.clone(),
        }
    }

    /// (G3a) The graphics memory a load of `m` at `context` was measured to use on this PC, from
    /// the data: only when the model's numbers are marked as readings (`mib_measured`), and then
    /// the one for exactly this size. None otherwise: an estimate is never a measurement.
    pub fn measured_mib(&self, m: &ModelSpec, context: u64) -> Option<u64> {
        if !m.mib_measured {
            return None;
        }
        match m.vram_mib_at.get(&context.to_string()) {
            Some(v) => Some(*v),
            None if context == m.everyday_context => m.vram_mib,
            None => None,
        }
    }

    /// (#1845) The measured pairing of `cand` at `rung` with `other` loaded at `other_ctx`, from
    /// either model's data. None when that pair was never measured at those two sizes.
    pub fn pair_between(
        &self,
        cand: &ModelSpec,
        rung: u64,
        other: &ModelSpec,
        other_ctx: u64,
    ) -> Option<Pair> {
        let direct = cand
            .pair
            .iter()
            .find(|p| p.with == other.name && p.context == rung && p.with_context == other_ctx);
        if let Some(p) = direct {
            return Some(p.clone());
        }
        // The row written on the other model's entry: the same readings, read from the other
        // side (the pair's total is the same; what is given back is the candidate's own use).
        other
            .pair
            .iter()
            .find(|p| p.with == cand.name && p.context == other_ctx && p.with_context == rung)
            .map(|p| {
                // `with_mib` there is the candidate's own use alone; here it must be the other's.
                // The reverse row says "fits" only when the other's alone reading is known: that is
                // `measured_mib` (a reading, never an estimate, never 0). Without it the row is
                // still found (a spilling pair stays refused) but never admits.
                let own = self.measured_mib(other, other_ctx);
                Pair {
                    with: other.name.clone(),
                    context: rung,
                    with_context: other_ctx,
                    mib: p.mib,
                    with_mib: own.unwrap_or(p.mib),
                    mib_measured: p.mib_measured && own.is_some(),
                    spills: p.spills,
                    measured_on: p.measured_on.clone(),
                }
            })
    }

    /// The GPU memory a model needs: its measured peak, else its size times its share plus
    /// the reserve. None when neither is known.
    pub fn need_mib(&self, m: &ModelSpec, size_mib: Option<u64>) -> Option<u64> {
        m.vram_mib.or_else(|| {
            size_mib.map(|s| (s as f64 * self.share(m)).ceil() as u64 + self.reserve_mib)
        })
    }

    /// The `[[model]]` entry the server's `id` is, if any.
    pub fn entry_for(&self, id: &str) -> Option<&ModelSpec> {
        self.model.iter().find(|m| glob(&m.pattern, id))
    }
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date; None when it is not a real date.
fn date_days(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = &text[r];
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let last = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if y < 1970 || !(1..=last).contains(&d) {
        return None;
    }
    // Days from civil (Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Today as days since 1970-01-01 (UTC); a clock before 1970 is day 0.
fn today_days() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| (d.as_secs() / 86_400) as i64)
}

/// `*` (anything) and `?` (one character) matching, case ignored.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            mark = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// How a run of the tool ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    /// It exited with this code.
    Exited(i32),
    /// It was still running at its limit and was ended.
    TimedOut,
    /// It couldn't be started.
    NotStarted,
}

/// The GPU lock, held until dropped.
pub struct Held(#[allow(dead_code)] Box<dyn Send>);

impl Held {
    pub fn new(inner: impl Send + 'static) -> Held {
        Held(Box::new(inner))
    }
}

/// Every outside effect of the route. [`real::RealMachine`] in the app; a recorder in tests.
pub trait Machine {
    /// One GET of the server's model list: its JSON on 200, else None. Bounded by `limit`.
    fn list(&self, limit: Duration) -> Option<Value>;
    /// Whether the server's tool is on this PC (a file check, never a run).
    fn tool_present(&self) -> bool;
    /// Runs the tool (load and unload only), hidden, in the app's job, ended at `limit`.
    fn run_tool(&self, args: &[String], limit: Duration) -> Ran;
    /// Free graphics memory in MiB, or None when it can't be read (never 0 for unknown).
    fn free_vram_mib(&self) -> Option<u64>;
    /// Whether Thicket's reservation file is there.
    fn reserved_file(&self) -> bool;
    /// Whether Gaming mode is on, the hub's `hub.gaming` fact as last told: read live at every
    /// point a model load could be issued. No fact (an older hub) is false. A machine that
    /// keeps no flag says false.
    fn gaming(&self) -> bool {
        false
    }
    /// The `hub.gaming` fact was told ([`crate::service::Service`] and [`warm::Warm`] call it;
    /// they are the only writers).
    fn set_gaming(&self, _on: bool) {}
    /// Whether process `pid` is alive and when it started (SD2, read-only: a process is never
    /// ended from here). A machine that can't tell says [`Proc::Unknown`], so a leftover load is
    /// never taken over on a guess.
    fn process(&self, _pid: u32) -> Proc {
        Proc::Unknown
    }
    /// When this PC booted, in seconds since 1970 (G3a: the resident file says it, so a file of
    /// another boot is stale). None when it can't be read: no boot check is made.
    fn boot_secs(&self) -> Option<u64> {
        None
    }
    /// Takes Thicket's GPU lock for `purpose`, waiting at most `wait`. `waiting` is called
    /// once if it is held by someone else when asked. None when it stayed held.
    fn lock(&self, purpose: &str, wait: Duration, waiting: &mut dyn FnMut()) -> Option<Held>;
}

/// What is known of a process (SD2): whether it is alive, and when it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proc {
    /// No such process.
    Gone,
    /// It runs, and started at this time (an opaque number: equal means the same process).
    Running { started: u64 },
    /// It can't be told (access refused, a platform that can't read it): never taken for gone.
    Unknown,
}

/// One model the server lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub size_mib: Option<u64>,
    /// The model file's size in bytes, as the server lists it (rounded down to a whole number).
    pub size_bytes: Option<u64>,
    pub loaded: bool,
    /// The context the model is loaded with, for the engine's window: the smallest of its
    /// instances (the server may route to any), and None when there is no instance or any
    /// instance has no readable value (a string, a float, 0 or nothing is no value).
    pub loaded_context: Option<u64>,
    /// Each loaded instance's id and its own context, as the server reports it.
    pub contexts: Vec<(String, Option<u64>)>,
    /// The loaded instances' ids (an identifier given at load, else the model's id).
    pub instances: Vec<String>,
}

/// Whether an id from the server's list may be passed to the tool as one argument: one plain
/// line of at most [`MAX_ID`] characters that doesn't start with `-` (so it is never read as an
/// option).
fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID
        && !id.starts_with('-')
        && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The server's list, read with the route's field names. Entries without a usable id are
/// skipped: an id is passed to the tool as one argument, so it is one plain line of at most
/// [`MAX_ID`] characters that doesn't start with `-`.
pub fn listed(spec: &ListSpec, body: &Value) -> Vec<Listed> {
    let Some(items) = body.get(&spec.list_key).and_then(Value::as_array) else {
        return vec![];
    };
    items
        .iter()
        .take(MAX_LISTED)
        .filter_map(|e| {
            let id = e.get(&spec.id_field)?.as_str()?;
            if !id_ok(id) {
                return None;
            }
            let size = e
                .get(&spec.size_field)
                .and_then(Value::as_f64)
                .filter(|s| s.is_finite() && *s > 0.0);
            let size_mib = size.map(|s| (s / (1024.0 * 1024.0)).ceil() as u64);
            let size_bytes = size.map(|s| s as u64);
            let loaded_v = e.get(&spec.loaded_field);
            let loaded = match loaded_v {
                Some(Value::Array(a)) => !a.is_empty(),
                Some(Value::Bool(b)) => *b,
                _ => false,
            };
            let contexts: Vec<(String, Option<u64>)> = loaded_v
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .take(MAX_LISTED)
                        .map(|inst| {
                            let id = inst
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let c = spec
                                .loaded_context
                                .split('.')
                                .try_fold(inst, |v, k| v.get(k))
                                .and_then(Value::as_u64)
                                .filter(|c| *c > 0);
                            (id, c)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let loaded_context = contexts
                .iter()
                .map(|(_, c)| *c)
                .collect::<Option<Vec<u64>>>()
                .and_then(|v| v.into_iter().min());
            let instances = loaded_v
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|i| i.get("id").and_then(Value::as_str))
                        .take(MAX_LISTED)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Some(Listed {
                id: id.to_string(),
                size_mib,
                size_bytes,
                loaded,
                loaded_context,
                contexts,
                instances,
            })
        })
        .collect()
}

/// (#2123) The context `model` is loaded with right now: one read of the server's list, for a
/// request that is about to go out on a warm start whose numbers are minutes old (someone may
/// have loaded it again with another size). None when the list can't be read, has a shape the
/// route doesn't know, doesn't show the model loaded, or says no value: a missing reading is
/// never a size, and never 0.
///
/// Several instances may be loaded (ours and another program's, at other sizes): the one the
/// request goes to is the one whose id is `api_id`; only when none has that id is it the
/// smallest, as the start reads it.
pub fn loaded_context_now(
    spec: &LocalSpec,
    m: &dyn Machine,
    model: &str,
    api_id: &str,
) -> Option<u64> {
    let body = m
        .list(LocalSpec::secs(spec.check_s))
        .filter(|b| LocalRoute::list_ok(&spec.list, b))?;
    let e = listed(&spec.list, &body)
        .into_iter()
        .find(|e| e.id == model && e.loaded)?;
    let mine = e
        .contexts
        .iter()
        .find(|(id, _)| id == api_id)
        .and_then(|(_, c)| *c);
    mine.or(e.loaded_context).filter(|c| *c > 0)
}

/// A step of the start, for the conversation's status line (plan A3 §4.2 E).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Another job holds the GPU lock; it is waited for.
    WaitingGpu,
    Loading {
        model: String,
    },
    /// The user's press: another program's model is being unloaded.
    Unloading {
        model: String,
    },
}

/// A step's words. Each is drawn in the `active` tone.
pub fn step_words(step: &Step) -> String {
    match step {
        Step::WaitingGpu => "Waiting for the GPU: another AI job is using it.".into(),
        // (SD3) A load is a wake: no "a few minutes" up front.
        Step::Loading { .. } => warm::words::WAKING.into(),
        Step::Unloading { model } => {
            format!("Unloading {}\u{2026}", crate::page::shown_name(model))
        }
    }
}

/// What the route got ready for one engine start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The server's id of the model loaded ("qwen/qwen4-35b-a3b"): the model's shown name too.
    pub model: String,
    /// What the engine asks the server for: the identifier of our own load, else the model's
    /// id (a model already loaded by someone else).
    pub api_id: String,
    /// The window the engine is told: the smaller of the size this conversation asks for and the
    /// context the model is loaded with (W3-3: an Everyday conversation on a Long load keeps its
    /// Everyday window). The server's reading of the instance the engine will use; after our own
    /// load whose list says nothing, the one asked for (`context_known` is true: the load was sent
    /// exactly that). Meaningless when `context_known` is false.
    pub context: u64,
    /// (W3-3) The context the model is really loaded with (what a reload loads it with again):
    /// the server's reading, else the one asked.
    pub load: u64,
    /// (W3-3) The model's everyday size, and its Long size when a recall pass offered one at the
    /// time of this start: what a conversation's Memory asks for ([`Prepared::asks`]).
    pub everyday: u64,
    pub long: Option<u64>,
    /// (W3-3) The load is one of ours (its identifier is the app's own).
    pub own: bool,
    /// False for a model someone else loaded whose context the server didn't say, even on a
    /// second look: nothing is guessed, and the window variable is left unset.
    pub context_known: bool,
    /// The quiet fallback line, when the first choice wasn't used.
    pub note: Option<String>,
    /// Set when Claude starts with less memory than the model's everyday size: our own load
    /// went down the ladder (or the server gave less than was asked), or the model someone
    /// else loaded is smaller. The page says it once, until the next start.
    pub short: Option<Short>,
    /// The server's address: the engine's only base address.
    pub address: String,
}

impl Prepared {
    /// The size a conversation's Memory asks for: Long only when a pass offered it.
    pub fn asks(&self, memory: Memory) -> u64 {
        match memory {
            Memory::Everyday => self.everyday,
            Memory::Long => self.long.unwrap_or(self.everyday),
        }
    }

    /// This start as one conversation sees it (W3-3): its window is the smaller of what it asks
    /// for and what is loaded, and the shorter-memory line is about what it asks for.
    pub fn for_memory(&self, memory: Memory) -> Prepared {
        let asked = self.asks(memory);
        let mut p = self.clone();
        if self.context_known {
            p.context = self.load.min(asked);
        }
        let cause = match (self.short.map(|s| s.cause), self.own) {
            (Some(c), _) => c,
            (None, true) => Cause::Memory,
            (None, false) => Cause::Loaded,
        };
        p.short = (self.context_known && self.load < asked).then_some(Short {
            asked,
            got: self.load,
            cause,
        });
        p
    }

    /// The engine's way to the model: this route's address and its dummy key.
    pub fn auth(&self) -> Auth {
        Auth::Route {
            base_url: self.address.clone(),
        }
    }

    /// The route's `[env]`, `{model}` and `{context}` filled in. A variable that needs the
    /// context is left out when it isn't known.
    pub fn env(&self, spec: &LocalSpec) -> Vec<(String, String)> {
        spec.env
            .iter()
            .filter(|(_, v)| self.context_known || !v.contains("{context}"))
            .map(|(k, v)| {
                let v = v
                    .replace("{model}", &self.api_id)
                    .replace("{context}", &self.context.to_string());
                (k.clone(), v)
            })
            .collect()
    }

    /// Adds the route's variables to a block built with [`Prepared::auth`].
    pub fn apply(&self, spec: &LocalSpec, env: &mut ChildEnv) -> Result<(), EngineProblem> {
        env.add_route_env(&self.env(spec))
    }
}

/// What the Engines section says about Claude on this PC (plan A3 §4.2 B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    /// Before the first Test this run.
    NotChecked,
    Checking,
    /// The server answers and lists a route model.
    Ready,
    /// The tool is here but the server isn't running: the user starts it in the server.
    ServerStopped {
        server: String,
    },
    /// No tool and no server answering.
    NeedsServer {
        server: String,
    },
    /// The server answers, no route model is loaded, and its tool (which loads one) isn't here.
    ToolMissing {
        server: String,
    },
    /// The server answers but lists none of the route's models.
    NeedsModel {
        model: String,
        server: String,
    },
    /// The engine's pinned files can't be used: `why` is the same case the turn's card shows.
    NotInstalled {
        why: hideout_acp::model::EngineFilesWhy,
    },
}

/// Why [`LocalRoute::prepare`] didn't get a model ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotPrepared {
    /// A refusal, for the turn's failure line with Retry.
    Refused(Failure),
    /// The user pressed Stop: the turn ends as stopped, with nothing loaded.
    Stopped,
}

impl From<Failure> for NotPrepared {
    fn from(f: Failure) -> NotPrepared {
        NotPrepared::Refused(f)
    }
}

/// What [`LocalRoute::reload`] did for a Send on a running engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reload {
    /// The model is loaded: nothing ran.
    Present,
    /// It was gone and is loaded again, under the same identifier and context.
    Reloaded,
    /// A reload isn't possible (or isn't ours to do): close the idle engine and start as usual.
    Restart,
    /// Refused: gaming, the reservation, Stop, a busy GPU lock, a load that failed.
    Refused(NotPrepared),
}

/// Numbers the loads of this process: `{n}` of the identifier.
static LOADS: AtomicU64 = AtomicU64::new(0);

/// Why a model wasn't used.
enum Miss {
    Missing {
        name: String,
    },
    /// `least`: what the smallest size it could be loaded at needs.
    NoFit {
        name: String,
        need: u64,
        least: u64,
        free: u64,
    },
}

/// Loads as (listed model id, instance id) pairs: what a card about another program's loads
/// named, and so all its press may unload.
pub type Loads = Vec<(String, String)>;

/// Asked with loads about to be unloaded: the model among them another conversation of this app
/// is using, if any.
pub type InUse<'a> = dyn Fn(&[(String, String)]) -> Option<String> + 'a;

/// The models of `loads`, each once, in order.
fn models_of_loads(loads: &[(String, String)]) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    for (m, _) in loads {
        if !models.contains(m) {
            models.push(m.clone());
        }
    }
    models
}

/// The most models the card about another program's loads names (and the press unloads).
const MAX_OTHERS: usize = 8;

/// The loads on the list that aren't ours and that the user's press could unload: of at most
/// [`MAX_OTHERS`] models in list order, the instances whose ids pass [`id_ok`].
fn others(list: &[Listed], ours: &BTreeSet<String>) -> Loads {
    let mut loads = Loads::new();
    let mut models = 0;
    for l in list {
        let theirs: Vec<&String> = l
            .instances
            .iter()
            .filter(|i| !ours.contains(*i) && id_ok(i))
            .collect();
        if theirs.is_empty() || models == MAX_OTHERS {
            continue;
        }
        models += 1;
        loads.extend(theirs.into_iter().map(|i| (l.id.clone(), i.clone())));
    }
    loads
}

/// What [`LocalRoute::pick`] chose.
struct Picked<'a> {
    entry: &'a Listed,
    spec: &'a ModelSpec,
    /// The fallback line, when the first model wasn't used.
    note: Option<String>,
    /// The ladder step to ask for; None for a model already loaded (used as it is).
    rung: Option<u64>,
    /// The size the start was meant to get: the Long size when one is allowed, else the
    /// model's everyday size. A smaller one in use is said.
    top: u64,
    /// The Long size and need a recall pass offers for this model, whatever the start asked.
    offer: Option<models::Long>,
    /// (G2) A model of ours that serves another role is loaded, and this one can't be shown to
    /// fit beside it: it is unloaded first ([`LocalRoute::swap_across`]).
    across: Option<&'a Listed>,
}

/// What one load is for ([`LocalRoute::load_locked`]).
struct LoadFor<'a> {
    id: String,
    spec: &'a ModelSpec,
    /// The context the tool is sent.
    asked: u64,
    /// The size the start was meant to get (a smaller one in use is said).
    top: u64,
    /// The Long size a pass offers this model, when it does.
    long: Option<u64>,
    note: Option<String>,
}

/// Which size a start asks for (plan W3-2): the everyday one, or the Long one when a recall
/// pass allows it. The Memory picker (W3-3) chooses it per conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Memory {
    #[default]
    Everyday,
    Long,
}

impl Memory {
    /// The word it is kept as (`workbench.toml` `[memory]`, a conversation's index entry).
    pub fn word(self) -> &'static str {
        match self {
            Memory::Everyday => "everyday",
            Memory::Long => "long",
        }
    }

    /// The choice a kept word is; anything else is None.
    pub fn from_word(word: &str) -> Option<Memory> {
        match word {
            "everyday" => Some(Memory::Everyday),
            "long" => Some(Memory::Long),
            _ => None,
        }
    }
}

/// (W3-3) What the app last read of the server's list: each listed model's file size in bytes
/// (None for one that listed none). `None` until a list was read this run: an unknown is never a
/// pass, so no Long is offered before then. Shared with the page, which never locks the route.
pub type Sizes = Arc<Mutex<Option<BTreeMap<String, Option<u64>>>>>;

/// The models the last list showed as loaded, each with its loaded instances' ids, less what
/// this app has unloaded since. Read by the Models section, which never locks the route.
pub type Residents = Arc<Mutex<BTreeMap<String, BTreeSet<String>>>>;

/// `instance` was unloaded: a model with no other instance left is not loaded.
fn unmark(cell: &Residents, instance: &str) {
    cell.lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, v| !v.remove(instance) || !v.is_empty());
}

/// (W3-3) What a start may do to a smaller load of our own when it asks for more: the checks the
/// caller owns, called at the moments the route decides. Nothing here polls.
pub struct Swap<'a> {
    /// A local reply, a tool, an open permission card or another start holds the model (SD1's
    /// holds, this start and its own turn left out).
    pub busy: &'a dyn Fn() -> bool,
    /// Closes the idle engines of other conversations; false when that couldn't be done (the
    /// swap then doesn't happen). It is called with the GPU lock held and waits on the app's
    /// loop (milliseconds; at most the loop's own wait when it is stuck), so Thicket's own wait
    /// for the lock can see that long. The loop never takes the route or the lock.
    pub close_idle: &'a dyn Fn() -> bool,
}

/// What [`LocalRoute::upgrade`] did for a message in a conversation that started short.
#[derive(Debug, PartialEq, Eq)]
pub enum Upgrade {
    /// Nothing was changed: the load stays as it is.
    No,
    /// The load was swapped for a larger one: this (the new start's facts) is what is loaded.
    Done(Box<Prepared>),
    /// Refused (gaming, the reservation, Stop, a load that failed).
    Refused(NotPrepared),
}

/// What [`LocalRoute::swap_up`] did.
enum Swapped {
    /// The load stays; the cause is said when the start is shorter than it asked.
    Keep(Option<Cause>),
    /// Unloaded and loaded again at the larger size.
    Done(Box<Prepared>),
}

/// The local route, with the models it loaded itself.
pub struct LocalRoute {
    pub spec: LocalSpec,
    ours: BTreeSet<String>,
    /// The ownership record (SD2), when the app has a data folder to keep it in.
    record: Option<record::Record>,
    /// (G3a) This app's resident file on the graphics card: written when a load is made or
    /// gone, nothing reads it yet.
    gpu: Option<gpu::ledger::Own>,
    /// (SD3) The idle time in effect, in seconds: the data's `idle_s` until the user's sleep
    /// setting says otherwise. The warm-up holds the same cell, so a pick needs no route lock;
    /// a load's `--ttl` is set from it at load time.
    idle: Arc<AtomicU64>,
    /// (W3-2) The per-PC model file, read when a start asks for Long.
    models: Option<PathBuf>,
    /// (W3-3) The file sizes of the last list read, for the page's Long offer.
    sizes: Sizes,
    /// What the last list showed as loaded, for the Models section.
    residents: Residents,
    /// (W3-3) A Long load that failed, by model and size: Long counts as not fitting for it until
    /// the app restarts or a Long load of it succeeds (no retry loop at 1M).
    long_failed: BTreeSet<(String, u64)>,
}

/// What [`LocalRoute::adopt`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Adopted {
    /// Leftover loads taken over: they spin down on the ordinary timer.
    pub taken: usize,
    /// The record had entries and the server's list was read: the server answers, so the hub is
    /// asked about it (it runs nothing for a server that is up and says whether it is its own).
    pub server_up: bool,
}

impl LocalRoute {
    pub fn new(spec: LocalSpec) -> LocalRoute {
        LocalRoute {
            idle: Arc::new(AtomicU64::new(spec.idle_s)),
            spec,
            ours: BTreeSet::new(),
            record: None,
            gpu: None,
            models: None,
            sizes: Sizes::default(),
            residents: Residents::default(),
            long_failed: BTreeSet::new(),
        }
    }

    /// (W3-3) What the page needs to say which Long sizes are offered, without the route's lock
    /// (a load can hold it for minutes): the route's data, the per-PC model file's place and the
    /// cell of the last list's file sizes. None where there is no model file.
    pub fn offering(&self) -> Option<crate::memory::Offering> {
        Some(crate::memory::Offering::new(
            Arc::new(self.spec.clone()),
            self.models.clone()?,
            self.sizes.clone(),
        ))
    }

    /// (G2) What the page needs to say which roles are offered, without the route's lock: the
    /// route's data and the cell of the last list's models.
    pub fn roles(&self) -> Roles {
        Roles::new(Arc::new(self.spec.clone()), self.sizes.clone())
            .with_residents(self.residents.clone())
    }

    /// (W3-3) The list just read: its file sizes are what a recall pass is compared with.
    fn note_list(&self, list: &[Listed]) {
        LocalRoute::note_sizes(&self.sizes, &self.residents, list);
    }

    /// The list read after a load, noted when it is one.
    fn read_back(&self, body: &Value) -> Vec<Listed> {
        let list = listed(&self.spec.list, body);
        if LocalRoute::list_ok(&self.spec.list, body) {
            self.note_list(&list);
        }
        list
    }

    fn note_sizes(cell: &Sizes, residents: &Residents, list: &[Listed]) {
        *residents.lock().unwrap_or_else(|e| e.into_inner()) = list
            .iter()
            .filter(|l| l.loaded)
            .map(|l| (l.id.clone(), l.instances.iter().cloned().collect()))
            .collect();
        let sizes = list
            .iter()
            .map(|l| (l.id.clone(), l.size_bytes))
            .collect::<BTreeMap<_, _>>();
        *cell.lock().unwrap_or_else(|e| e.into_inner()) = Some(sizes);
    }

    /// (W3-2) Keeps the per-PC model file's place (`local-models.toml` in the app's own data
    /// folder). It is read only when a start asks for Long.
    pub fn with_models(mut self, path: PathBuf) -> LocalRoute {
        self.models = Some(path);
        self
    }

    /// (SD3) The cell of the idle time in effect, shared with the warm-up.
    pub fn idle_cell(&self) -> Arc<AtomicU64> {
        self.idle.clone()
    }

    /// (SD3) The idle time in effect, in seconds.
    pub fn idle_s(&self) -> u64 {
        self.idle.load(Ordering::SeqCst)
    }

    /// Keeps the ownership record (SD2) in the file `path` (`local-loads.json` in the app's own
    /// data folder), and reads it once: a damaged file is set aside and ignored. What it lists
    /// waits for [`LocalRoute::adopt`].
    pub fn with_record(mut self, path: PathBuf) -> LocalRoute {
        let mut rec = record::Record::new(path);
        rec.open(&self.spec);
        self.record = Some(rec);
        self
    }

    /// (G3a) Keeps this app's resident file (what it holds on the graphics card) in the folder
    /// the arbiter's data names, written at [`LocalRoute::remember`], [`LocalRoute::forget`] and
    /// the take-over; the busy flag is written by the warm-up. Nothing reads it yet.
    pub fn with_gpu(mut self, own: gpu::ledger::Own) -> LocalRoute {
        self.gpu = Some(own);
        self
    }

    /// (G3a) The resident file's writer, shared with the warm-up (None without one).
    pub fn gpu_own(&self) -> Option<gpu::ledger::Own> {
        self.gpu.clone()
    }

    /// (G3a) Every role of the data that `model` serves: a hold through any of them makes its
    /// entry busy (the entry's `class` is only the first). A model of no role: none.
    fn resident_roles(&self, model: &str) -> Vec<String> {
        self.spec
            .entry_for(model)
            .map(|s| {
                s.roles
                    .iter()
                    .filter(|r| self.spec.role.iter().any(|x| &x.id == *r))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// (G3a) The resident-file entry for a load of ours. Its size is the measured one for the
    /// model and size when the data has it; else the straight-line estimate, said so; else
    /// unknown (never 0). A model that serves no role is of class `other`.
    pub fn resident_entry(
        &self,
        identifier: &str,
        model: &str,
        context: u64,
        now: u64,
    ) -> gpu::ledger::Entry {
        let spec = self.spec.entry_for(model);
        let (mib, mib_measured) = match spec {
            Some(s) => match self.spec.measured_mib(s, context) {
                Some(v) => (Some(v), true),
                None => (self.spec.need_at(s, None, context), false),
            },
            None => (None, false),
        };
        let class = spec
            .and_then(|s| s.roles.first())
            .filter(|r| self.spec.role.iter().any(|x| &x.id == *r))
            .cloned()
            .unwrap_or_else(|| gpu::ledger::OTHER.to_string());
        gpu::ledger::Entry {
            runtime: self.spec.id.clone(),
            instance: identifier.to_string(),
            model: model.to_string(),
            class,
            context,
            fit: if spec.and_then(|s| s.gpu_offload).is_some_and(|g| g < 1.0) {
                "partial".to_string()
            } else {
                "all-gpu".to_string()
            },
            mib,
            mib_measured,
            ram_mib: None,
            busy: false,
            since: now,
            last_use: now,
        }
    }

    /// Whether a list answer has the shape the route reads: an array at the list key, short of
    /// the most read. Anything else (an error body with status 200, a half-started server, a list
    /// cut at the limit) is no reading, never "nothing loaded".
    fn list_ok(spec: &ListSpec, body: &Value) -> bool {
        body.get(&spec.list_key)
            .and_then(Value::as_array)
            .is_some_and(|a| a.len() < MAX_LISTED)
    }

    /// The loads the record holds, for tests and the log.
    pub fn recorded(&self) -> Vec<record::Entry> {
        self.record
            .as_ref()
            .map(|r| r.entries.clone())
            .unwrap_or_default()
    }

    /// A load of ours was made (or may finish on the server): in memory and in the record.
    fn remember(&mut self, m: &dyn Machine, identifier: &str, model: &str, context: u64) {
        self.ours.insert(identifier.to_string());
        if let Some(r) = self.record.as_mut() {
            r.add(m, identifier, model, context);
            r.save();
        }
        if let Some(g) = &self.gpu {
            let e = self.resident_entry(identifier, model, context, g.now());
            g.put_roles(e, self.resident_roles(model));
        }
    }

    /// A load of ours is gone for certain (the server doesn't list it, or the unload ran).
    fn forget(&mut self, identifier: &str) {
        self.ours.remove(identifier);
        unmark(&self.residents, identifier);
        if let Some(r) = self.record.as_mut() {
            if r.remove(identifier) {
                r.save();
            }
        }
        if let Some(g) = &self.gpu {
            g.remove(identifier);
        }
    }

    /// Takes over the loads a Workbench that is gone left behind (SD2). One read of the server's
    /// list, once. For each entry of the record that another process owned:
    /// - not listed loaded under that exact identifier (and model): dropped from the record;
    /// - listed, and its owner is gone, or its id is now another process (a different start
    ///   time): adopted into `ours`, so the ordinary idle timer unloads it, and the record is
    ///   this process's from now on;
    /// - listed, and its owner is alive (or can't be told): left alone, never adopted.
    ///
    /// A list that can't be read adopts nothing and keeps the record whole for the next start
    /// (unknown is never "not loaded"). A model loaded under a name that is not in the record is
    /// never looked at. A process is only looked at, never ended.
    pub fn adopt(&mut self, m: &dyn Machine) -> Adopted {
        let Some(rec) = self.record.as_mut() else {
            return Adopted::default();
        };
        // A record that couldn't be read at start is read again now.
        rec.reopen(&self.spec);
        // Mine: this process's id and start time (an id that was reused is not mine).
        let (me, my_start) = rec.me(m);
        let mine = |e: &record::Entry| e.pid == me && e.pid_started == my_start;
        if rec.entries.iter().all(mine) {
            return Adopted::default();
        }
        let Some(body) = m
            .list(LocalSpec::secs(self.spec.check_s))
            .filter(|b| LocalRoute::list_ok(&self.spec.list, b))
        else {
            log::warn!("workbench: the server's list couldn't be read; the record is kept for the next start");
            return Adopted::default();
        };
        let list = listed(&self.spec.list, &body);
        LocalRoute::note_sizes(&self.sizes, &self.residents, &list);
        let mut taken = Vec::new();
        let mut adopted = Vec::new();
        let mut changed = false;
        let mut kept = Vec::new();
        for mut e in std::mem::take(&mut rec.entries) {
            if mine(&e) {
                kept.push(e);
                continue;
            }
            let loaded = list
                .iter()
                .any(|l| l.id == e.model && l.instances.contains(&e.identifier));
            if !loaded {
                changed = true;
                continue;
            }
            let ownerless = match m.process(e.pid) {
                Proc::Gone => true,
                Proc::Running { started } => e.pid_started.is_some_and(|s| s != started),
                Proc::Unknown => false,
            };
            if ownerless {
                e.pid = me;
                e.pid_started = my_start;
                taken.push(e.identifier.clone());
                adopted.push((
                    e.identifier.clone(),
                    e.model.clone(),
                    e.context,
                    e.loaded_at,
                ));
                changed = true;
            }
            kept.push(e);
        }
        rec.entries = kept;
        if changed {
            rec.save();
        }
        let n = taken.len();
        self.ours.extend(taken);
        // (G3a) What was taken over is this app's own to say from now on.
        if let Some(g) = self.gpu.clone() {
            for (identifier, model, context, loaded_at) in adopted {
                let mut entry = self.resident_entry(&identifier, &model, context, g.now());
                entry.since = loaded_at;
                g.put_roles(entry, self.resident_roles(&model));
            }
        }
        Adopted {
            taken: n,
            server_up: true,
        }
    }

    /// The models loaded here that may still be loaded.
    pub fn ours(&self) -> impl Iterator<Item = &str> {
        self.ours.iter().map(String::as_str)
    }

    fn fill(
        &self,
        words: &[String],
        model: &str,
        identifier: &str,
        m: Option<&ModelSpec>,
        ctx: u64,
    ) -> Vec<String> {
        let gpu = m.map(|m| self.spec.gpu_arg(m)).unwrap_or_default();
        words
            .iter()
            .map(|w| {
                w.replace("{identifier}", identifier)
                    .replace("{model}", model)
                    .replace("{ttl}", &self.spec.ttl_for(self.idle_s()).to_string())
                    .replace("{context}", &ctx.to_string())
                    .replace("{gpu}", &gpu)
            })
            .collect()
    }

    fn reserved(&self, fact: bool, m: &dyn Machine) -> bool {
        fact || m.reserved_file()
    }

    /// The server's list. Nothing here starts the server: when nothing answers, the refusal
    /// says to start it (or that it isn't installed, without its tool).
    fn server(&self, m: &dyn Machine) -> Result<Value, Failure> {
        if let Some(body) = m.list(LocalSpec::secs(self.spec.check_s)) {
            if LocalRoute::list_ok(&self.spec.list, &body) {
                self.note_list(&listed(&self.spec.list, &body));
            }
            return Ok(body);
        }
        // Nothing answers: what is loaded is not known.
        self.residents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let server = self.spec.name.clone();
        Err(if m.tool_present() {
            Failure::ServerDown { server }
        } else {
            Failure::ServerMissing { server }
        })
    }

    /// About what unloading `loads` gives back, in MiB: each load at its data entry's need for
    /// its context, and never less than its file's size. None when any of them can't be told.
    fn freed_by(&self, list: &[Listed], loads: &[(String, String)]) -> Option<u64> {
        loads
            .iter()
            .map(|(model, instance)| {
                let l = list.iter().find(|l| l.id == *model)?;
                let needs = self.spec.entry_for(model).and_then(|rs| {
                    let ctx = l
                        .contexts
                        .iter()
                        .find(|(i, _)| i == instance)
                        .and_then(|(_, c)| *c)
                        .unwrap_or(rs.everyday_context);
                    self.spec.need_at(rs, l.size_mib, ctx)
                });
                needs.max(l.size_mib)
            })
            .try_fold(0u64, |sum, one| one.map(|o| sum.saturating_add(o)))
    }

    /// The model and the context size to use from the server's list: the first route model of
    /// the asked role (G2: only that role's entries; none asked is the first role) on this PC
    /// that fits (or is loaded) at some step of the ladder, largest step first, with the fallback
    /// line when it isn't the role's first model. A model already loaded is used as it is and has
    /// no step (None). Free memory is read at most once; an unknown reading, or an unknown need,
    /// counts as fitting, so the everyday size is asked, unless a model of ours that serves
    /// another role is loaded: then an unknown is never "fits", and a model that can't be shown
    /// to fit beside it is picked to swap it ([`Picked::across`]). Beside another program's load
    /// an unknown is never "fits" either; when nothing fits and there is such a load, the refusal
    /// names it ([`Failure::OtherLoaded`], whose `can_unload` the caller sets).
    fn pick<'a>(
        &'a self,
        list: &'a [Listed],
        free: &mut dyn FnMut() -> Option<u64>,
        notes: Option<&models::Models>,
        memory: Memory,
        role: Option<&str>,
    ) -> Result<Picked<'a>, Failure> {
        let mut misses = Vec::new();
        let mut free_read: Option<Option<u64>> = None;
        let theirs = others(list, &self.ours);
        // Another program has something loaded, whether or not its id could be unloaded.
        let others_loaded = list
            .iter()
            .any(|l| l.instances.iter().any(|i| !self.ours.contains(i)));
        // Nothing fit because the free reading is unknown and someone else's model is loaded.
        let mut crowded = false;
        let candidates = self.spec.models_of(role);
        // (G2) The models of ours in memory.
        let resident: Vec<&Listed> = list
            .iter()
            .filter(|l| l.instances.iter().any(|i| self.ours.contains(i)))
            .collect();
        for spec in candidates.iter().copied() {
            // Of several ids that match, a copy that is already in memory is the one used as it
            // is (never a second copy of the same model beside it, and no fit check for it):
            // one of ours first, then any loaded one, then the first by id (the page's choice,
            // `Roles::offered`), whatever order the server lists them in.
            let Some(e) = list
                .iter()
                .filter(|l| glob(&spec.pattern, &l.id))
                .min_by_key(|l| {
                    let ours = l.instances.iter().any(|i| self.ours.contains(i));
                    (!ours, !l.loaded, &l.id)
                })
            else {
                misses.push(Miss::Missing {
                    name: spec.name.clone(),
                });
                continue;
            };
            let mut rung = None;
            let mut across = None;
            // A Long size only with a pass for exactly this model and size.
            let offer = notes.and_then(|n| {
                n.long(
                    &e.id,
                    e.size_bytes,
                    self.spec.long_floor(spec),
                    self.spec.long_max,
                )
            });
            // What is offered is known to every start (a hand-over to a Long conversation needs
            // it); only an ask for Long goes up to it.
            let long = offer.filter(|_| memory == Memory::Long);
            let top = long.map_or(spec.everyday_context, |l| l.context);
            if !e.loaded {
                let free = *free_read.get_or_insert_with(&mut *free);
                // Any model of ours in memory makes an unknown reading "not fits"; only one that
                // does not serve the asked role may be swapped out (a model of the same role may
                // be answering: a reply of that role is not counted against the swap).
                let beside = resident.iter().copied().find(|l| l.id != e.id);
                let swappable = resident
                    .iter()
                    .copied()
                    .find(|l| l.id != e.id && !self.spec.serves(&l.id, role));
                // The first step that fits `free`. `strict`: an unknown reading or need is never
                // "fits" (a model of ours is in memory).
                let find_fit = |free: Option<u64>, strict: bool, swap_in: bool| {
                    self.spec.rungs_with(spec, long).into_iter().find(|r| {
                        // (G2b) A swap-in size is never loaded beside another model of ours.
                        if !swap_in && spec.swap_only.contains(r) && beside.is_some() {
                            return false;
                        }
                        let need = match long {
                            Some(l) if l.context == *r => self.spec.need_long(spec, e.size_mib, l),
                            _ => self.spec.need_at(spec, e.size_mib, *r),
                        };
                        let is_long = long.is_some_and(|l| l.context == *r);
                        // A Long load that failed counts as not fitting until the app restarts or
                        // a Long load of it works.
                        if is_long && self.long_failed.contains(&(e.id.clone(), *r)) {
                            return false;
                        }
                        // (#1845) Beside a model of ours at a size this pair was measured at, the
                        // measured pair total decides, not the alone need: it fits when the card
                        // holds the pair together. A pair measured to spill, or one with no
                        // reading of its own, never fits. A pair never measured keeps the rule
                        // below.
                        if !swap_in {
                            if let Some(v) = beside.and_then(|b| {
                                let rs = self.spec.entry_for(&b.id)?;
                                let p = self.spec.pair_between(spec, *r, rs, b.loaded_context?)?;
                                Some(p.admits(free))
                            }) {
                                return v;
                            }
                        }
                        match (need, free) {
                            (Some(need), Some(free)) => need <= free,
                            // The everyday steps keep the W3-1 rule (unknown counts as fitting).
                            // The Long step is the one size that can run the card out of memory,
                            // so with no reading or no need it goes on to the next step.
                            _ => !is_long && !strict,
                        }
                    })
                };
                // (#1848) Beside another program's load an unknown is never "fits" either.
                let direct = find_fit(free, beside.is_some() || others_loaded, false);
                let (fits, shown_free) = match (direct, swappable) {
                    (Some(r), _) => (Some(r), free),
                    (None, Some(res)) => {
                        // (G2) What is free once our other model is given back.
                        let back = self.spec.entry_for(&res.id).and_then(|rs| {
                            self.spec.need_at(
                                rs,
                                res.size_mib,
                                res.loaded_context.unwrap_or(rs.everyday_context),
                            )
                        });
                        let after = free.zip(back).map(|(f, b)| f.saturating_add(b));
                        across = Some(res);
                        // Known on both sides: the step that fits once it is given back. An
                        // unknown reading or need: the swap goes ahead at the everyday step
                        // (once ours is unloaded the W3-1 rule applies; the load itself says if
                        // it didn't fit).
                        match after {
                            Some(_) => (find_fit(after, true, true), after),
                            None => (find_fit(None, false, true), after),
                        }
                    }
                    (None, None) => (None, free),
                };
                match (fits, shown_free) {
                    (Some(r), _) => rung = Some(r),
                    (None, free) => {
                        // Not even its floor fits: the numbers said are for the everyday size.
                        let need = self.spec.need_mib(spec, e.size_mib);
                        if let (Some(need), Some(free)) = (need, free) {
                            let least = self
                                .spec
                                .rungs_with(spec, None)
                                .into_iter()
                                .filter_map(|r| self.spec.need_at(spec, e.size_mib, r))
                                .min()
                                .map_or(need, |l| l.min(need));
                            misses.push(Miss::NoFit {
                                name: e.id.clone(),
                                need,
                                least,
                                free,
                            });
                        }
                        crowded |= free.is_none() && others_loaded;
                        continue;
                    }
                }
            }
            let note = misses.first().map(|miss| {
                let (first, why) = match miss {
                    Miss::Missing { name } => (
                        shown_name(name),
                        format!("{} isn't on this PC", shown_name(name)),
                    ),
                    Miss::NoFit { name, .. } => {
                        (shown_name(name), "not enough graphics memory".to_string())
                    }
                };
                format!("{} is used instead of {first}: {why}.", shown_name(&e.id))
            });
            return Ok(Picked {
                entry: e,
                spec,
                note,
                rung,
                top,
                offer,
                across,
            });
        }
        let no_fit = misses.iter().find_map(|m| match m {
            Miss::NoFit {
                name, need, free, ..
            } => Some(Failure::NoFit {
                model: name.clone(),
                need_mib: *need,
                free_mib: *free,
            }),
            Miss::Missing { .. } => None,
        });
        // (#1848) Another program's model is in the way: say which, and offer to unload it. With
        // a known reading only when giving its memory back could make room; else the numbers
        // are the honest answer and nothing of another program's is put forward.
        let could_help = || {
            let freed = self.freed_by(list, &theirs);
            misses.iter().any(|m| match m {
                Miss::NoFit { least, free, .. } => {
                    freed.is_none_or(|f| *least <= free.saturating_add(f))
                }
                Miss::Missing { .. } => false,
            })
        };
        if !theirs.is_empty() && (crowded || could_help()) {
            return Err(Failure::OtherLoaded {
                models: models_of_loads(&theirs),
                loads: theirs,
                can_unload: false,
                server: self.spec.name.clone(),
                in_use: None,
            });
        }
        // An unknown reading with no instance id the tool could be given: never "isn't on this
        // PC", and never a number that wasn't read. The card names them and offers no press.
        if crowded && no_fit.is_none() {
            return Err(Failure::OtherLoaded {
                models: list
                    .iter()
                    .filter(|l| l.instances.iter().any(|i| !self.ours.contains(i)))
                    .map(|l| l.id.clone())
                    .take(MAX_OTHERS)
                    .collect(),
                loads: vec![],
                can_unload: false,
                server: self.spec.name.clone(),
                in_use: None,
            });
        }
        Err(no_fit.unwrap_or_else(|| Failure::ModelMissing {
            // (G2) The asked role's first entry, not another role's.
            model: candidates
                .first()
                .map_or_else(|| self.spec.model[0].name.clone(), |m| m.name.clone()),
            server: self.spec.name.clone(),
        }))
    }

    /// Gets the server and a model ready for an engine start (plan A3 §3 steps 1-4).
    /// `reserved_fact` is the hub's `gpu.reserved` as last told. `on_step` hears each step
    /// for the status line. `stop` is the conversation's Stop: looked at before the lock and
    /// again before the load, so a pressed Stop loads nothing (the lock's own wait and a load
    /// already running end at their limits). Refusals carry the words' names; nothing is left
    /// half-done except a load that ran past its limit (the server's TTL ends that one).
    pub fn prepare(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
    ) -> Result<Prepared, NotPrepared> {
        self.prepare_with(m, reserved_fact, stop, on_step, Memory::Everyday)
    }

    /// [`LocalRoute::prepare`] for a size: with [`Memory::Long`] the per-PC model file is read
    /// once and a model with a pass for its Long size is tried at that size first, then down
    /// the everyday ladder. Without a pass, or without a readable file, it is the everyday size.
    /// A model that is loaded is used as it is.
    pub fn prepare_with(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        memory: Memory,
    ) -> Result<Prepared, NotPrepared> {
        self.prepare_full(m, reserved_fact, stop, on_step, memory, None)
    }

    /// [`LocalRoute::prepare_with`] that may also swap a smaller load of our own for the size
    /// asked (W3-3, `swap`): see [`LocalRoute::swap_up`].
    pub fn prepare_full(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        memory: Memory,
        swap: Option<&Swap>,
    ) -> Result<Prepared, NotPrepared> {
        self.prepare_role(m, reserved_fact, stop, on_step, memory, swap, None, None)
    }

    /// [`LocalRoute::prepare_full`] for a role (G2): only the models that serve it are walked
    /// (none asked, or one the data doesn't list, is the first role). When a model of ours that
    /// serves another role is loaded and this one can't be shown to fit beside it, that model is
    /// unloaded and this one loaded under one lock ([`LocalRoute::clear_for`]), unless a
    /// conversation holds it (`across_sw.busy`, else `swap.busy`: the start fails with
    /// [`Failure::OtherModelBusy`], and nothing is locked, unloaded or loaded).
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_role(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        memory: Memory,
        swap: Option<&Swap>,
        role: Option<&str>,
        across_sw: Option<&Swap>,
    ) -> Result<Prepared, NotPrepared> {
        let reserved = || {
            Err(NotPrepared::Refused(Failure::GpuReserved {
                during_reply: false,
            }))
        };
        let gaming = || Err(NotPrepared::Refused(Failure::Gaming));
        // Gaming mode's words win over the reservation's.
        if m.gaming() {
            return gaming();
        }
        if self.reserved(reserved_fact, m) {
            return reserved();
        }
        let body = self.server(m)?;
        let list = listed(&self.spec.list, &body);
        // An ask for Long reads the file (a damaged one is set aside, as the start's own read);
        // any other start only looks, so a hand-over to a Long conversation knows what is offered.
        let notes = match (memory, &self.models) {
            (Memory::Long, Some(path)) => Some(models::read(path).0),
            (Memory::Everyday, Some(path)) => Some(models::peek(path)),
            _ => None,
        };
        let (entry, spec, note, rung, top, offer, across) = {
            let p = self
                .pick(
                    &list,
                    &mut || m.free_vram_mib(),
                    notes.as_ref(),
                    memory,
                    role,
                )
                .map_err(|f| match f {
                    Failure::OtherLoaded {
                        models,
                        loads,
                        server,
                        in_use,
                        ..
                    } => Failure::OtherLoaded {
                        can_unload: !loads.is_empty() && m.tool_present(),
                        models,
                        loads,
                        server,
                        in_use,
                    },
                    f => f,
                })?;
            (
                p.entry.clone(),
                p.spec.clone(),
                p.note,
                p.rung,
                p.top,
                p.offer,
                p.across.cloned(),
            )
        };
        // What the load is asked for: the step the free memory allows (a loaded model has none).
        let (id, asked) = (entry.id.clone(), rung.unwrap_or(top));
        let everyday = spec.everyday_context;
        let long_size = offer.map(|l| l.context);
        if entry.loaded {
            // Someone else's load: what the server says it has, read again once if it said
            // nothing; never what we would have asked for.
            let mut context = entry.loaded_context;
            if context.is_none() {
                context = m
                    .list(LocalSpec::secs(self.spec.check_s))
                    .map(|b| listed(&self.spec.list, &b))
                    .and_then(|l| l.into_iter().find(|e| e.id == id))
                    .and_then(|e| e.loaded_context);
            }
            if context.is_none() {
                log::warn!("workbench: the server didn't say the loaded context; no window is set");
            }
            // Used as it is, and said when it is smaller than the size asked. A model that
            // has an instance of ours (a second conversation while our load is held, a Retry
            // after a timed-out load that finished) is our own memory shortage, never another
            // program's.
            let own = entry.instances.iter().any(|i| self.ours.contains(i));
            // (W3-3) A smaller load of ours, and nothing else's, may be swapped for the size
            // asked: one instance, ours, its context known and below what is asked.
            let sole_own = entry.instances.len() == 1 && own;
            let mut cause = match own {
                true if long_size == Some(top) && self.long_failed.contains(&(id.clone(), top)) => {
                    Cause::LongFailed
                }
                true => Cause::Memory,
                false => Cause::Loaded,
            };
            if let (Some(sw), true, Some(have)) = (swap, sole_own, context) {
                if have < top {
                    match self.swap_up(
                        m,
                        reserved_fact,
                        stop,
                        on_step,
                        sw,
                        &entry,
                        &spec,
                        offer,
                        top,
                        have,
                        note.clone(),
                    )? {
                        Swapped::Done(p) => return Ok(*p),
                        Swapped::Keep(Some(c)) => cause = c,
                        Swapped::Keep(None) => {}
                    }
                }
            }
            let short = context.filter(|c| *c < top).map(|got| Short {
                asked: top,
                got,
                cause,
            });
            return Ok(Prepared {
                // The window: never above what this start asked for, never above what is loaded.
                context: context.map_or(asked, |c| c.min(top)),
                context_known: context.is_some(),
                load: context.unwrap_or(asked),
                everyday,
                long: long_size,
                own,
                api_id: id.clone(),
                model: id,
                note,
                short,
                address: self.spec.address.clone(),
            });
        }
        // (G2) A model of ours that serves another role is in memory: it goes first, then this
        // one is loaded, all under the one lock.
        if let Some(resident) = across {
            let held = self
                .clear_for(
                    m,
                    reserved_fact,
                    stop,
                    on_step,
                    across_sw.or(swap),
                    &resident,
                    &id,
                )
                .map_err(across::Blocked::prepared)?;
            return self.load_locked(
                m,
                held,
                on_step,
                LoadFor {
                    id,
                    spec: &spec,
                    asked,
                    top,
                    long: long_size,
                    note,
                },
            );
        }
        let server = self.spec.name.clone();
        // The reservation or Gaming mode may have begun since the first check.
        if m.gaming() {
            return gaming();
        }
        if m.reserved_file() {
            return reserved();
        }
        if !m.tool_present() {
            return Err(Failure::ToolMissing { server }.into());
        }
        if stop.load(Ordering::SeqCst) {
            return Err(NotPrepared::Stopped);
        }
        let Some(held) = m.lock(
            "Workbench: load a model",
            LocalSpec::secs(self.spec.lock_wait_s),
            &mut || on_step(Step::WaitingGpu),
        ) else {
            return Err(Failure::GpuBusy.into());
        };
        // Thicket sets the GPU aside while it holds this same lock: what was true before it
        // was had may not be now; Gaming mode may have begun during the wait, too.
        if m.gaming() {
            drop(held);
            return gaming();
        }
        if m.reserved_file() {
            drop(held);
            return reserved();
        }
        if stop.load(Ordering::SeqCst) {
            drop(held);
            return Err(NotPrepared::Stopped);
        }
        self.load_locked(
            m,
            held,
            on_step,
            LoadFor {
                id,
                spec: &spec,
                asked,
                top,
                long: long_size,
                note,
            },
        )
    }

    /// (#1848) The user's press on the card that named another program's models: unloads the
    /// loads in `named` (the pairs that card held) and nothing else. Only ever called for that
    /// press. Gaming mode, the reservation, a missing tool and Stop refuse it before anything is
    /// unloaded; the list is read again under the GPU lock, and an instance is unloaded only if
    /// it is named with the model it is still listed under, is not ours and passes [`id_ok`].
    /// One that is gone is skipped; a load that appeared since is left alone. `in_use` says
    /// which of these another conversation of this app is starting or replying with: then
    /// nothing is unloaded and the card comes back saying so. A server that stopped answering is
    /// left to the ordinary start that follows, which says so.
    pub fn unload_others(
        &mut self,
        m: &dyn Machine,
        named: &[(String, String)],
        reserved_fact: bool,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        in_use: &InUse,
    ) -> Result<(), NotPrepared> {
        let held_off = |m: &dyn Machine| -> Option<Failure> {
            if m.gaming() {
                Some(Failure::Gaming)
            } else if reserved_fact || m.reserved_file() {
                Some(Failure::GpuReserved {
                    during_reply: false,
                })
            } else {
                None
            }
        };
        if let Some(f) = held_off(m) {
            return Err(f.into());
        }
        let server = self.spec.name.clone();
        if !m.tool_present() {
            return Err(Failure::ToolMissing { server }.into());
        }
        if stop.load(Ordering::SeqCst) {
            return Err(NotPrepared::Stopped);
        }
        let Some(held) = m.lock(
            "Workbench: unload another program's model",
            LocalSpec::secs(self.spec.unload_lock_wait_s),
            &mut || on_step(Step::WaitingGpu),
        ) else {
            return Err(Failure::GpuBusy.into());
        };
        // What was true before the lock was had may not be now.
        if let Some(f) = held_off(m) {
            return Err(f.into());
        }
        let Some(body) = m
            .list(LocalSpec::secs(self.spec.check_s))
            .filter(|b| LocalRoute::list_ok(&self.spec.list, b))
        else {
            return Ok(());
        };
        let theirs: Loads = listed(&self.spec.list, &body)
            .into_iter()
            .flat_map(|e| {
                let id = e.id;
                e.instances
                    .into_iter()
                    .map(move |i| (id.clone(), i))
                    .filter(|p| named.contains(p))
            })
            .filter(|(_, i)| !self.ours.contains(i) && id_ok(i))
            .collect();
        let mut unloaded: Loads = Vec::new();
        for (n, (id, instance)) in theirs.iter().enumerate() {
            // Gaming may begin while an earlier one unloads: nothing more is touched.
            if let Some(f) = held_off(m) {
                return Err(f.into());
            }
            if stop.load(Ordering::SeqCst) {
                return Err(NotPrepared::Stopped);
            }
            if let Some(model) = in_use(&theirs[n..]) {
                return Err(Failure::OtherLoaded {
                    models: models_of_loads(&theirs[n..]),
                    loads: theirs[n..].to_vec(),
                    can_unload: true,
                    server,
                    in_use: Some(model),
                }
                .into());
            }
            on_step(Step::Unloading { model: id.clone() });
            // The instance id is another program's: it is put in last, so nothing in it is ever
            // read as a placeholder of the command.
            let args: Vec<String> = self
                .spec
                .commands
                .unload
                .iter()
                .map(|w| w.replace("{model}", id).replace("{identifier}", instance))
                .collect();
            if m.run_tool(&args, LocalSpec::secs(self.spec.unload_s)) != Ran::Exited(0) {
                return Err(Failure::UnloadFailed {
                    model: id.clone(),
                    server,
                    unloaded: models_of_loads(&unloaded)
                        .into_iter()
                        .filter(|u| u != id)
                        .collect(),
                }
                .into());
            }
            unmark(&self.residents, instance);
            unloaded.push((id.clone(), instance.clone()));
            // The Workbench has no logger: stderr reaches its log file.
            eprintln!(
                "workbench: unloaded another program's model on the user's press: {id} ({instance})"
            );
        }
        drop(held);
        Ok(())
    }

    /// The load itself, under the GPU lock already held (`held`, released as the tool ends): the
    /// tool runs once, what it loaded is remembered, and the context it got is read back.
    fn load_locked(
        &mut self,
        m: &dyn Machine,
        held: Held,
        on_step: &mut dyn FnMut(Step),
        load: LoadFor,
    ) -> Result<Prepared, NotPrepared> {
        let LoadFor {
            id,
            spec,
            asked,
            top,
            long,
            note,
        } = load;
        let server = self.spec.name.clone();
        let identifier = self
            .spec
            .identifier
            .replace("{pid}", &std::process::id().to_string())
            .replace(
                "{n}",
                &(LOADS.fetch_add(1, Ordering::SeqCst) + 1).to_string(),
            );
        on_step(Step::Loading { model: id.clone() });
        let args = self.fill(
            &self.spec.commands.load,
            &id,
            &identifier,
            Some(spec),
            asked,
        );
        let ran = m.run_tool(&args, LocalSpec::secs(self.spec.load_s));
        drop(held);
        // A Long load that doesn't work is not asked for again until the app restarts or one
        // works (no loop at 1M).
        let key = (id.clone(), asked);
        let is_long = long == Some(asked);
        match ran {
            Ran::Exited(0) => {
                if is_long {
                    self.long_failed.remove(&key);
                }
                self.remember(m, &identifier, &id, asked);
            }
            Ran::TimedOut => {
                if is_long {
                    self.long_failed.insert(key);
                }
                // It may still finish on the server: ours to unload, and its TTL ends it.
                self.remember(m, &identifier, &id, asked);
                return Err(Failure::LoadTimedOut {
                    model: id,
                    server,
                    limit_s: self.spec.load_s,
                }
                .into());
            }
            Ran::Exited(_) | Ran::NotStarted => {
                if is_long {
                    self.long_failed.insert(key);
                }
                return Err(Failure::LoadFailed { model: id, server }.into());
            }
        }
        // Our own load: the instance with our identifier, read again once if the server said
        // nothing. Failing that, what the load was sent is the best there is.
        let read = || {
            m.list(LocalSpec::secs(self.spec.check_s))
                .map(|b| self.read_back(&b))
                .and_then(|l| {
                    l.into_iter()
                        .flat_map(|e| e.contexts)
                        .find(|(i, _)| *i == identifier)
                })
                .and_then(|(_, c)| c)
        };
        let context = read().or_else(read).unwrap_or_else(|| {
            log::warn!("workbench: the server didn't say the loaded context; using the one asked");
            asked
        });
        let cause = if long == Some(top) && self.long_failed.contains(&(id.clone(), top)) {
            Cause::LongFailed
        } else {
            Cause::Memory
        };
        let short = (context < top).then_some(Short {
            asked: top,
            got: context,
            cause,
        });
        Ok(Prepared {
            model: id,
            api_id: identifier,
            context,
            context_known: true,
            load: context,
            everyday: spec.everyday_context,
            long,
            own: true,
            note,
            short,
            address: self.spec.address.clone(),
        })
    }

    /// (W3-3, closes 1793) Our own smaller load swapped for the size asked, the one new unload
    /// path of the Memory picker. What must hold:
    /// - Only our own load, and only when it is the model's one instance: another program's load
    ///   is never touched, and a model with a second instance is left as it is.
    /// - One free-memory read. The larger size must fit in what is free plus what our load frees
    ///   (its own need at its size); an unknown reading or need is no. A Long size that failed
    ///   before counts as not fitting.
    /// - Never while a local reply, a tool, a permission card or another start holds the model
    ///   (`sw.busy`, looked at before and after the lock; then the start keeps the load and the
    ///   line says [`Cause::Busy`]).
    /// - Gaming mode and the reservation are read live before the lock, after it, and between the
    ///   unload and the load; any of them (or Stop) ends it with their words, and loads nothing.
    /// - Other idle engines are closed (`sw.close_idle`) once the lock is had and nothing holds
    ///   the model, just before the unload; if that can't be done, nothing is swapped.
    /// - Stop ends it before the unload; after the unload the load follows, so the model is never
    ///   left unloaded by a Stop.
    /// - One unload, one load; a failed load is not retried smaller (the caller's Retry starts
    ///   again, and a failed Long load then falls to the everyday size).
    #[allow(clippy::too_many_arguments)]
    fn swap_up(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        on_step: &mut dyn FnMut(Step),
        sw: &Swap,
        e: &Listed,
        spec: &ModelSpec,
        offer: Option<models::Long>,
        top: u64,
        have: u64,
        note: Option<String>,
    ) -> Result<Swapped, NotPrepared> {
        let Some(identifier) = e.instances.first().cloned() else {
            return Ok(Swapped::Keep(None));
        };
        let long = offer.filter(|l| l.context == top);
        if long.is_some() && self.long_failed.contains(&(e.id.clone(), top)) {
            return Ok(Swapped::Keep(Some(Cause::LongFailed)));
        }
        if !m.tool_present() {
            return Ok(Swapped::Keep(None));
        }
        // The one read: what is free, plus what our own load gives back.
        let need_of = |ctx: u64| match offer {
            Some(l) if l.context == ctx => self.spec.need_long(spec, e.size_mib, l),
            _ => self.spec.need_at(spec, e.size_mib, ctx),
        };
        let fits = match (m.free_vram_mib(), need_of(top), need_of(have)) {
            (Some(free), Some(want), Some(back)) => want <= free.saturating_add(back),
            _ => false,
        };
        if !fits {
            return Ok(Swapped::Keep(None));
        }
        if (sw.busy)() {
            return Ok(Swapped::Keep(Some(Cause::Busy)));
        }
        // `stopped`: Stop is looked at too. After the unload it is not: the model is loaded again
        // first, so a Stop never leaves the model unloaded with nothing in its place.
        let held_off = |m: &dyn Machine, stopped: bool| -> Option<NotPrepared> {
            if m.gaming() {
                Some(NotPrepared::Refused(Failure::Gaming))
            } else if reserved_fact || m.reserved_file() {
                Some(NotPrepared::Refused(Failure::GpuReserved {
                    during_reply: false,
                }))
            } else if stopped && stop.load(Ordering::SeqCst) {
                Some(NotPrepared::Stopped)
            } else {
                None
            }
        };
        if let Some(why) = held_off(m, true) {
            return Err(why);
        }
        let Some(held) = m.lock(
            "Workbench: load a model",
            LocalSpec::secs(self.spec.lock_wait_s),
            &mut || on_step(Step::WaitingGpu),
        ) else {
            return Ok(Swapped::Keep(None));
        };
        // What was true before the lock was had may not be now.
        if let Some(why) = held_off(m, true) {
            drop(held);
            return Err(why);
        }
        if (sw.busy)() {
            drop(held);
            return Ok(Swapped::Keep(Some(Cause::Busy)));
        }
        // Other conversations' idle engines are closed only now that the swap is going ahead
        // (the lock is had and nothing holds the model); the close waits on the app's loop, never
        // on the lock, and ends in no swap when it can't be done.
        if !(sw.close_idle)() {
            drop(held);
            return Ok(Swapped::Keep(None));
        }
        if let Some(why) = held_off(m, true) {
            drop(held);
            return Err(why);
        }
        let args = self.fill(
            &self.spec.commands.unload,
            &e.id,
            &identifier,
            Some(spec),
            0,
        );
        if m.run_tool(&args, LocalSpec::secs(self.spec.unload_s)) != Ran::Exited(0) {
            // Still loaded as it was: nothing changed.
            drop(held);
            return Ok(Swapped::Keep(None));
        }
        self.forget(&identifier);
        // Between the unload and the load (Stop is not looked at: the load follows).
        if let Some(why) = held_off(m, false) {
            drop(held);
            return Err(why);
        }
        let got = self.load_locked(
            m,
            held,
            on_step,
            LoadFor {
                id: e.id.clone(),
                spec,
                asked: top,
                top,
                long: offer.map(|l| l.context),
                note,
            },
        )?;
        Ok(Swapped::Done(Box::new(got)))
    }

    /// (W3-3) A message in a conversation whose start was shorter than it asks, with its engine
    /// running on our own load `p`: if the size it asks for now fits, the load is swapped for it
    /// (the caller then closes the idle engine and starts again on the new load). One read of
    /// the list and one of the free memory; the same rules as [`LocalRoute::swap_up`]. Another
    /// program's load, or a start that wasn't short, is [`Upgrade::No`].
    #[allow(clippy::too_many_arguments)]
    pub fn upgrade(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        p: &Prepared,
        memory: Memory,
        sw: &Swap,
        on_step: &mut dyn FnMut(Step),
    ) -> Upgrade {
        if !p.own || !p.context_known || p.load >= p.asks(memory) {
            return Upgrade::No;
        }
        let Some(spec) = self.spec.entry_for(&p.model).cloned() else {
            return Upgrade::No;
        };
        let Some(body) = m
            .list(LocalSpec::secs(self.spec.check_s))
            .filter(|b| LocalRoute::list_ok(&self.spec.list, b))
        else {
            return Upgrade::No;
        };
        let list = listed(&self.spec.list, &body);
        self.note_list(&list);
        let Some(e) = list.iter().find(|l| l.id == p.model).cloned() else {
            return Upgrade::No;
        };
        // A Long size is only asked for with its pass, read as the start does (never renamed)
        // and against the file size of the list just read; the size asked is the pass's now.
        let offer = match (memory, &self.models) {
            (Memory::Long, Some(path)) => models::peek(path).long(
                &e.id,
                e.size_bytes,
                self.spec.long_floor(&spec),
                self.spec.long_max,
            ),
            _ => None,
        };
        let top = match (memory, offer) {
            (Memory::Long, Some(l)) => l.context,
            (Memory::Long, None) => return Upgrade::No,
            _ => p.asks(memory),
        };
        // Still our one instance (a start on a load we already held names the model, not the
        // instance), and still loaded: another program's load is never ours to swap.
        if e.instances.len() != 1 || !self.ours.contains(&e.instances[0]) {
            return Upgrade::No;
        }
        if m.gaming() {
            return Upgrade::Refused(NotPrepared::Refused(Failure::Gaming));
        }
        let have = e.loaded_context.unwrap_or(p.load);
        if have >= top {
            return Upgrade::No;
        }
        match self.swap_up(
            m,
            reserved_fact,
            stop,
            on_step,
            sw,
            &e,
            &spec,
            offer,
            top,
            have,
            None,
        ) {
            Ok(Swapped::Done(got)) => Upgrade::Done(got),
            Ok(Swapped::Keep(_)) => Upgrade::No,
            Err(why) => Upgrade::Refused(why),
        }
    }

    /// Unloads the loads of ours, by their own identifiers (the last local engine closed, the
    /// GPU was set aside, Hideout quits, the idle time passed): only while the server answers
    /// and lists them loaded, and only under the GPU lock. When the lock isn't had within
    /// `unload_lock_wait_s` nothing is unloaded (the server's TTL ends them), so quitting never
    /// hangs. The server itself is left as it is. True when it unloaded.
    ///
    /// A load whose unload didn't happen (no lock, no tool, an unload that failed) stays in
    /// the record, so a later release tries it again and it is never forgotten half unloaded.
    pub fn release(&mut self, m: &dyn Machine) -> bool {
        self.unload_ours(m, None)
    }

    /// [`LocalRoute::release`], for one identifier (`only`) or all of ours (None). Another
    /// app's model is never in the record, so it is never touched.
    fn unload_ours(&mut self, m: &dyn Machine, only: Option<&str>) -> bool {
        let wanted: BTreeSet<String> = self
            .ours
            .iter()
            .filter(|i| only.is_none_or(|o| o == i.as_str()))
            .cloned()
            .collect();
        if wanted.is_empty() {
            return false;
        }
        let Some(body) = m
            .list(LocalSpec::secs(self.spec.check_s))
            .filter(|b| LocalRoute::list_ok(&self.spec.list, b))
        else {
            // Nothing (readable) answers: they are gone with the server.
            // (The record keeps them: the next start looks at the list again.)
            for i in &wanted {
                self.ours.remove(i);
                unmark(&self.residents, i);
                // (G3a) This route no longer tracks it, so its resident file stops listing it.
                if let Some(g) = &self.gpu {
                    g.remove(i);
                }
            }
            return false;
        };
        let loaded: Vec<(String, String)> = listed(&self.spec.list, &body)
            .into_iter()
            .flat_map(|e| {
                let id = e.id;
                e.instances
                    .into_iter()
                    .filter(|i| wanted.contains(i))
                    .map(move |i| (id.clone(), i))
            })
            .collect();
        // What the server doesn't list any more is gone: no need to remember it.
        for i in &wanted {
            if !loaded.iter().any(|(_, l)| l == i) {
                self.forget(i);
            }
        }
        if loaded.is_empty() || !m.tool_present() {
            return false;
        }
        let Some(held) = m.lock(
            "Workbench: unload its model",
            LocalSpec::secs(self.spec.unload_lock_wait_s),
            &mut || {},
        ) else {
            return false;
        };
        for (id, identifier) in &loaded {
            let args = self.fill(
                &self.spec.commands.unload,
                id,
                identifier,
                self.spec.entry_for(id),
                0,
            );
            if m.run_tool(&args, LocalSpec::secs(self.spec.unload_s)) == Ran::Exited(0) {
                self.forget(identifier);
            }
        }
        drop(held);
        true
    }

    /// Whether `identifier` is one this app could have given a load: the route's template with
    /// this process's id and a number. Only such a name is ever loaded again by a reload.
    pub fn is_own_identifier(&self, identifier: &str) -> bool {
        let pid = std::process::id().to_string();
        let t = self.spec.identifier.replace("{pid}", &pid);
        let Some((head, tail)) = t.split_once("{n}") else {
            return false;
        };
        identifier
            .strip_prefix(head)
            .and_then(|r| r.strip_suffix(tail))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    }

    /// A Send on a conversation whose engine still runs (SD1): its model may have been let go
    /// since (the idle time, the server's own TTL, another tool). One read of the list, then
    ///
    /// - loaded: [`Reload::Present`], nothing runs;
    /// - not loaded, and it was ours: loaded again under the same identifier and the same
    ///   context, under the GPU lock, after the same gaming and reservation reads as any load;
    /// - anything that stops that (no answer, not our name, the model loaded some other way,
    ///   not enough free graphics memory, no tool, a smaller context than the engine was told):
    ///   [`Reload::Restart`], and the caller closes the idle engine and starts as usual.
    ///
    /// Gaming mode or the reservation refuses it with their words and loads nothing.
    pub fn reload(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        p: &Prepared,
        on_step: &mut dyn FnMut(Step),
    ) -> Reload {
        self.reload_across(m, reserved_fact, stop, p, on_step, None)
    }

    /// [`LocalRoute::reload`] that knows a model of ours serving another role may be loaded (G2).
    /// A model is never loaded beside it on a guess: without `sw` the answer is
    /// [`Reload::Restart`] (the ordinary start swaps), and with it the swap rules are the
    /// start's ([`LocalRoute::clear_for`]): idle, it is unloaded and this model loaded again
    /// under the same identifier and context, all under one lock; held by a conversation, the
    /// answer is a refusal with [`Failure::OtherModelBusy`] and nothing runs.
    pub fn reload_across(
        &mut self,
        m: &dyn Machine,
        reserved_fact: bool,
        stop: &AtomicBool,
        p: &Prepared,
        on_step: &mut dyn FnMut(Step),
        sw: Option<&Swap>,
    ) -> Reload {
        let Some(body) = m.list(LocalSpec::secs(self.spec.check_s)) else {
            return Reload::Restart;
        };
        let list = listed(&self.spec.list, &body);
        if LocalRoute::list_ok(&self.spec.list, &body) {
            self.note_list(&list);
        }
        let there = |l: &Listed| l.instances.contains(&p.api_id);
        if list
            .iter()
            .any(|l| there(l) || (l.id == p.api_id && l.loaded))
        {
            return Reload::Present;
        }
        // Not loaded: a load is what follows, so gaming and the reservation come first.
        if m.gaming() {
            return Reload::Refused(NotPrepared::Refused(Failure::Gaming));
        }
        if self.reserved(reserved_fact, m) {
            return Reload::Refused(NotPrepared::Refused(Failure::GpuReserved {
                during_reply: false,
            }));
        }
        if !self.is_own_identifier(&p.api_id) {
            return Reload::Restart;
        }
        // The model is loaded some other way (another conversation's newer load, another app's):
        // the ordinary start uses it as it is, and a second copy is never loaded beside it.
        let Some(entry) = list.iter().find(|l| l.id == p.model) else {
            return Reload::Restart;
        };
        let Some(spec) = self.spec.entry_for(&p.model).cloned() else {
            return Reload::Restart;
        };
        if entry.loaded {
            return Reload::Restart;
        }
        // (G2) A model of ours is in memory. Only one that does not serve this model's role may
        // be swapped out; one of the same role may be answering, so it is never touched: unless
        // this model provably fits beside it, the ordinary start runs (it uses what is loaded).
        let other = list
            .iter()
            .find(|l| l.id != p.model && l.instances.iter().any(|i| self.ours.contains(i)))
            .cloned();
        let role = self.spec.role_of_model(&p.model).map(|r| r.id.clone());
        let resident = other
            .clone()
            .filter(|l| !self.spec.serves(&l.id, role.as_deref()));
        // (#1845) A pair measured together at these two sizes is decided by its own total
        // (`Some(fits)`); any other pair keeps the alone-need rule.
        let free_now = m.free_vram_mib();
        let paired = other.as_ref().and_then(|o| {
            let os = self.spec.entry_for(&o.id)?;
            let pr = self
                .spec
                .pair_between(&spec, p.load, os, o.loaded_context?)?;
            Some(pr.admits(free_now))
        });
        let beside = match &other {
            Some(_) => match (
                paired,
                self.spec.need_at(&spec, entry.size_mib, p.load),
                free_now,
            ) {
                (Some(fits), _, _) => fits,
                // Known on both sides, and it fits: loaded beside it as the start would.
                (None, Some(need), Some(free)) => need <= free,
                _ => false,
            },
            None => false,
        };
        if other.is_some() && resident.is_none() && !beside {
            return Reload::Restart;
        }
        let held = match resident {
            Some(res) if !beside => {
                let Some(sw) = sw else {
                    return Reload::Restart;
                };
                match self.clear_for(m, reserved_fact, stop, on_step, Some(sw), &res, &p.model) {
                    Ok(held) => held,
                    Err(across::Blocked::Refuse(why)) => return Reload::Refused(why),
                    Err(across::Blocked::Keep(_)) => return Reload::Restart,
                }
            }
            _ => {
                if let (Some(need), Some(free)) =
                    (self.spec.need_at(&spec, entry.size_mib, p.load), free_now)
                {
                    if need > free && paired != Some(true) {
                        return Reload::Restart;
                    }
                }
                if !m.tool_present() {
                    return Reload::Restart;
                }
                if stop.load(Ordering::SeqCst) {
                    return Reload::Refused(NotPrepared::Stopped);
                }
                let Some(held) = m.lock(
                    "Workbench: load a model",
                    LocalSpec::secs(self.spec.lock_wait_s),
                    &mut || on_step(Step::WaitingGpu),
                ) else {
                    return Reload::Refused(Failure::GpuBusy.into());
                };
                // What was true before the lock was had may not be now.
                let late = if m.gaming() {
                    Some(NotPrepared::Refused(Failure::Gaming))
                } else if m.reserved_file() {
                    Some(NotPrepared::Refused(Failure::GpuReserved {
                        during_reply: false,
                    }))
                } else if stop.load(Ordering::SeqCst) {
                    Some(NotPrepared::Stopped)
                } else {
                    None
                };
                if let Some(why) = late {
                    drop(held);
                    return Reload::Refused(why);
                }
                held
            }
        };
        let server = self.spec.name.clone();
        on_step(Step::Loading {
            model: p.model.clone(),
        });
        let args = self.fill(
            &self.spec.commands.load,
            &p.model,
            &p.api_id,
            Some(&spec),
            p.load,
        );
        let ran = m.run_tool(&args, LocalSpec::secs(self.spec.load_s));
        drop(held);
        match ran {
            Ran::Exited(0) => {
                self.remember(m, &p.api_id, &p.model, p.load);
            }
            Ran::TimedOut => {
                self.remember(m, &p.api_id, &p.model, p.load);
                return Reload::Refused(
                    Failure::LoadTimedOut {
                        model: p.model.clone(),
                        server,
                        limit_s: self.spec.load_s,
                    }
                    .into(),
                );
            }
            Ran::Exited(_) | Ran::NotStarted => {
                return Reload::Refused(
                    Failure::LoadFailed {
                        model: p.model.clone(),
                        server,
                    }
                    .into(),
                )
            }
        }
        // The engine was told its window when it started: a smaller one is not that engine's.
        let got = m
            .list(LocalSpec::secs(self.spec.check_s))
            .map(|b| self.read_back(&b))
            .and_then(|l| {
                l.into_iter()
                    .flat_map(|e| e.contexts)
                    .find(|(i, _)| *i == p.api_id)
            })
            .and_then(|(_, c)| c);
        if got.is_some_and(|c| c < p.load) {
            self.unload_ours(m, Some(&p.api_id));
            return Reload::Restart;
        }
        Reload::Reloaded
    }

    /// (W3-3) The shorter-memory fact for a start `p` whose Long size has failed to load on this
    /// PC (this run): its Long size as asked, the load it has as got. None when it hasn't failed.
    /// A message that tried the swap and failed says this at once, not only at the next start.
    pub fn long_failed_short(&self, p: &Prepared) -> Option<Short> {
        let asked = p.long?;
        self.long_failed
            .contains(&(p.model.clone(), asked))
            .then_some(Short {
                asked,
                got: p.load,
                cause: Cause::LongFailed,
            })
    }

    /// Unloads one load of ours (a reload that finished after gaming began).
    pub fn release_one(&mut self, m: &dyn Machine, identifier: &str) -> bool {
        self.unload_ours(m, Some(identifier))
    }

    /// The GPU was set aside for a game: with no local reply running, the model loaded here is
    /// unloaded now. A running reply is never cut from here (Thicket's Free GPU ends it, and
    /// [`during_reservation`] words that). The server stays up.
    pub fn on_reserved(&mut self, m: &dyn Machine, local_reply_running: bool) -> bool {
        !local_reply_running && self.release(m)
    }

    /// The Engines section's Test (plan A3 §4.2 B): one read of the server's list, a file check
    /// for its tool, and `engine` (why the engine's pinned files can't be used; None: they
    /// can). It never loads a model and never runs the tool.
    pub fn test(
        &self,
        m: &dyn Machine,
        engine: Option<hideout_acp::model::EngineFilesWhy>,
    ) -> Readiness {
        if let Some(why) = engine {
            return Readiness::NotInstalled { why };
        }
        let server = self.spec.name.clone();
        match m.list(LocalSpec::secs(self.spec.check_s)) {
            Some(body) => {
                let list = listed(&self.spec.list, &body);
                if LocalRoute::list_ok(&self.spec.list, &body) {
                    self.note_list(&list);
                }
                let any = self
                    .spec
                    .model
                    .iter()
                    .any(|s| list.iter().any(|l| glob(&s.pattern, &l.id)));
                let loaded = list
                    .iter()
                    .any(|l| l.loaded && self.spec.entry_for(&l.id).is_some());
                if any && !loaded && !m.tool_present() {
                    Readiness::ToolMissing { server }
                } else if any {
                    Readiness::Ready
                } else {
                    Readiness::NeedsModel {
                        model: self.spec.model[0].name.clone(),
                        server,
                    }
                }
            }
            // The server is down: whether a model is on this PC isn't known, and not known
            // is not missing. Its tool is here, so it is installed but not running.
            None if m.tool_present() => Readiness::ServerStopped { server },
            None => Readiness::NeedsServer { server },
        }
    }
}

/// A local reply's failure while the GPU is set aside for a game: the reservation's words,
/// since Thicket's Free GPU unloaded the model under it; while Gaming mode is on, its words
/// instead. Other failures stay as they are.
pub fn during_reservation(f: Failure, reserved: bool, gaming: bool) -> Failure {
    match f {
        Failure::EngineStopped | Failure::Offline | Failure::Other(_) if gaming => Failure::Gaming,
        Failure::EngineStopped | Failure::Offline | Failure::Other(_) if reserved => {
            Failure::GpuReserved { during_reply: true }
        }
        f => f,
    }
}

/// `%NAME%` in `text` replaced by `parent(NAME)`; an unknown name stays as written.
pub fn expand(text: &str, parent: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                match parent(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_route_reads() {
        let s = LocalSpec::shipped();
        assert_eq!(s.name, "LM Studio");
        assert_eq!(s.address, "http://127.0.0.1:1234");
        assert_eq!(s.ttl_s, 600);
        assert_eq!(s.model[0].everyday_context, 262_144);
        assert_eq!(s.ladder, [262_144, 131_072, 65_536, 32_768]);
        assert_eq!(s.model[0].vram_mib, Some(28_200));
        assert_eq!(s.model[1].everyday_context, 32_768);
        assert_eq!(s.env.len(), hideout_acp::env::ROUTE_ENV_NAMES.len());
    }

    #[test]
    fn a_route_file_may_not_name_a_key_or_another_address() {
        let with = |from: &str, to: &str| LocalSpec::parse(&LOCAL_TOML.replace(from, to));
        assert!(with("API_TIMEOUT_MS =", "ANTHROPIC_AUTH_TOKEN =").is_err());
        assert!(with("API_TIMEOUT_MS =", "ANTHROPIC_BASE_URL =").is_err());
        assert!(with("API_TIMEOUT_MS =", "CLAUDE_CONFIG_DIR =").is_err());
        assert!(with("http://127.0.0.1:1234", "http://example.com:1234").is_err());
        assert!(with("http://127.0.0.1:1234", "http://10.0.0.2:1234").is_err());
        assert!(with("ttl_s = 600", "ttl_s = 0").is_err());
    }

    #[test]
    fn globs() {
        assert!(glob("*qwen4-35b-a3b*", "qwen/Qwen4-35B-A3B"));
        assert!(glob("*qwen4-35b-a3b*", "qwen4-35b-a3b"));
        assert!(!glob("*qwen4-35b-a3b*", "qwen/qwen3.8-27b"));
        assert!(glob("a?c", "abc") && !glob("a?c", "ac"));
        assert!(glob("*", ""));
    }

    #[test]
    fn expands_names_it_knows() {
        let p = |n: &str| (n == "USERPROFILE").then(|| r"C:\Users\me".to_string());
        assert_eq!(
            expand(r"%USERPROFILE%\.lmstudio\bin\lms.exe", &p),
            r"C:\Users\me\.lmstudio\bin\lms.exe"
        );
        assert_eq!(expand("%NOPE%\\x", &p), "%NOPE%\\x");
        assert_eq!(expand("50% off", &p), "50% off");
    }

    #[test]
    fn the_list_is_read_with_the_routes_names_and_odd_ids_are_skipped() {
        let s = LocalSpec::shipped();
        let body = serde_json::json!({"models": [
            {"key": "qwen/qwen4-35b-a3b", "size_bytes": 21474836480u64,
             "loaded_instances": [{"id": "x", "config": {"context_length": 262144}}]},
            {"key": "qwen/qwen3.8-27b", "size_bytes": 1048576, "loaded_instances": []},
            {"key": "--evil"},
            {"key": "two words"},
            {"name": "no key"}
        ]});
        let l = listed(&s.list, &body);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].size_mib, Some(20480));
        assert!(l[0].loaded);
        assert_eq!(l[0].loaded_context, Some(262_144));
        assert!(!l[1].loaded);
        assert_eq!(l[1].loaded_context, None);
    }
}
