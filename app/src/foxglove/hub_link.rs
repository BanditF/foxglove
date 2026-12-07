//! Foxglove as the hub's legacy module (v3 H3.1, contract §7.5 and §8, #1143 P5, #1138).
//!
//! `foxglove.exe --module` is the one switch. The hub starts the app that way with
//! `HIDEOUT_PIPE`, `HIDEOUT_TOKEN`, `HIDEOUT_INSTANCE` and `HIDEOUT_HUB_PID` set; without the
//! flag nothing here runs and the app is the standalone one it always was (the values are never
//! read, so a stray `HIDEOUT_PIPE` changes nothing).
//!
//! In module mode:
//!
//! - **Identity.** The module is `foxglove`, kind `adopted` (contract §3: the MSI made this
//!   install, the hub did not; the manifest is [`MANIFEST`], registered with
//!   `hideout.exe --adopt`). `initialize` carries the build's version, which the hub compares
//!   with the registration.
//! - **Authority.** The launch token is held in memory only ([`Launch`] redacts it from `Debug`)
//!   and the `HIDEOUT_*` values are removed from the process environment at start, so no child
//!   process (a plugin, the updater) inherits them. Nothing is sent until the pipe's server is
//!   the hub's own process (`HIDEOUT_HUB_PID`, §7.5); after a hub restart, whose pid nobody
//!   knows, the server must instead be a `hideout.exe` of this user (`owner::probe`). The
//!   module asks for `facts.write:keyboard.*` and registers the fact pattern `keyboard.*`; what
//!   the hub refuses it does not do (no retry loop, one log line).
//! - **Facts.** The `keyboard.*` facts the app already keeps (`keyboard_facts`, `keyboard.game_mode`
//!   included) are mirrored to the hub through `facts.set`, on change only: a snapshot when the
//!   module is ready, then one call per change. Nothing polls.
//! - **Methods (P6).** The v1 methods in [`SERVED`] come through the router: the module declares
//!   them (`method:` in the manifest, `provide:` in its permissions), registers them, and the
//!   hub's router checks the caller's permission *before* forwarding a call, so the module's
//!   handler only ever runs for a call the router let through. The module acts for the caller
//!   and holds no authority of its own to lend: [`Hub`] answers only the names in [`SERVED`]
//!   (each of which carries a permission in the API's method table, tested), everything else is
//!   -32601, and the `lighting.*`, `art.*`, `screens.*`, `devices.*`, `behaviors.*`, `profiles.*`
//!   and `focus.*` areas stay out because the contract gives an adopted module no first-party
//!   area (§6.3). See [`SERVED`] for what is left out and why.
//! - **Panels (P8).** Three tiles (Keyboard, Keyboard lights, Keyboard art) and one page
//!   ("Foxglove") in the hub, drawn by [`super::hub_panels`] from the same `keyboard.*` facts and
//!   nothing else: `ui.register` when the module is ready, `ui.patch` on each change (a new
//!   `ui.register` when the shape changes), driven by the fact changes and the page guard's
//!   (event-driven, no poll). The one button, "Open Foxglove settings", comes back as a plain
//!   `ui.event`; the module opens its own Settings window at that part's page. Standalone, none
//!   of this runs.
//! - **Hand-off (P9).** With `facts.read:module.*` the module reads which methods the other
//!   registered modules provide (the hub's `module.<id>.provides`, listed after `initialize` and
//!   followed through `facts.changed`; nothing polls). A feature in [`super::features`] whose
//!   methods another module provides is switched off here: the module registers without those
//!   methods (a new `module.register` replaces the old one, so there is one writer) and the
//!   feature's device duties end ([`super::features::apply`]). When that module goes, the
//!   methods are claimed again at once and a feature that had to be stopped starts with a
//!   planned restart of this process (contract section 7.7; nothing counts as a crash); one that
//!   only refuses writes (`pc_lighting.*`) is on again at once. Standalone none of this runs.
//! - **No tray, no pipe.** The tray is not created ([`crate::tray::Tray::none`]) and the app
//!   serves no `foxglove-<user>` pipe (the hub owns that alias, §8.6); every device duty stays.
//!   The self-restarts that would start a plain copy (identity registration) are off; the GPU
//!   reset and the updater's manual install are planned exits ([`planned_exit`], #1143 P7).
//! - **Liveness (§7.9).** When the hub's pipe closes the app keeps running, retries with a
//!   bounded backoff for the 30-second grace period, and then hands everything back and exits 0.
//!   `module.exit` does the same at once. If the hub's exe is gone for good (the image recorded
//!   at start no longer exists), the exit is instead one restart as standalone `--tray`, once per run (H5.5). A hub that refuses `initialize` ends the module.
//!
//! The wire is the SDK's [`Session`]; the state machine here ([`Link`]) is generic over the
//! writer so the tests drive it against the hub's own `Router` with no pipe and no window.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use foxglove_devices::facts::{Change, Value as Fact};
use foxglove_plugin::hideout::{
    code, ActionInvoke, DrainResult, Handler, Incoming, InitializeModule, ModuleDrain,
    ModuleRegister, PatchOp, Register, RegisterResult, RpcError, Session, SessionError, UiEvent,
    UiPatch,
};
use serde_json::{json, Value};

#[cfg(test)]
mod tests;

/// The switch the hub passes.
pub const FLAG: &str = "--module";
/// The module's id (contract §4.3: a one-label first-party id).
pub const ID: &str = "foxglove";
/// The `hub` version this module is written for (§8.7); it uses nothing newer than 1.0.
const HUB: &str = "1.0";
/// The fact pattern the module publishes and registers.
const FACTS: &str = "keyboard.*";
/// The permission that lets it publish them (§6.1).
const GRANT: &str = "facts.write:keyboard.*";
/// The permission that lets it read the hub's `module.*` facts: which methods the other
/// registered modules provide (`module.<id>.provides`), the registry check of the feature
/// hand-off (P9, [`super::features`]). Without it nothing is handed off and the module serves
/// everything in [`SERVED`], as before.
const GRANT_REGISTRY: &str = "facts.read:module.*";
/// The optional permission that lets it read the PC sensors app's readings (`sensor.*`), for the
/// Temperature effect ([`super::temperature_feed`]). Optional: without it Foxglove runs as
/// before and Temperature says it is not allowed. Nothing is subscribed until Temperature is
/// the look that lights something (and it ends with it); the hub counts the subscription as a
/// listener, so the sensors app samples only meanwhile.
const GRANT_SENSORS: &str = "facts.read:sensor.*";
/// The grant that lets the module use the keyboard.
const GRANT_KEYBOARD: &str = "device.hid:keyboard";
/// The Foxglove API this module serves: the plugin API's own version, so a client built for it
/// (the CLI, the SDK) is not refused with code 7. A test keeps it, `module.toml` and the crate
/// constant equal.
const API: &str = "1.19";
/// How long a lost hub is waited for (§7.9).
const GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// The v1 methods this module serves through the router (contract §4.5 `method:`, §6.3).
///
/// Exactly the app's v1 methods that lie outside the areas the contract keeps for first-party
/// catalogs (`lighting.*`, `screens.*`, `art.*`, `devices.*`, `behaviors.*`, `profiles.*`,
/// `focus.*`, `gpu.*` ...: `hideout_router::checks::FIRST_PARTY_AREAS`) and the names the hub
/// answers itself (`facts.*`, `initialize`, `ping` ...). Every entry has a permission in the
/// API's method table, so the router refuses a caller without it before the module is asked
/// (tests pin both).
///
/// Left out on purpose:
/// - the first-party areas above (so `devices.list`, which `foxglove-cli status` calls, and the
///   art/lights/screens/behaviors/profiles/focus methods stay with the standalone pipe until a
///   legacy module can be granted those areas: follow-up issue). Without `devices.list` a
///   caller can't learn a keyboard's id, so the calls in [`FOR_THE_KEYBOARD`] may leave it out
///   (#1736);
/// - `lighting.lease/update/release`, `key.event`, `behaviors.invoke` and everything of the
///   contract's never-list: not served, so unreachable here whatever a caller holds.
pub const SERVED: &[&str] = &[
    "health.read",
    "lights.page",
    "scenes.page",
    // #1377: the scene and the lights, readable and startable through the hub. `scene.start`
    // needs the caller to hold `lighting.write` (the router checks); `scene.repaint` and
    // `scene.stop` stay with the standalone pipe.
    "lights.status",
    "scene.status",
    "scene.start",
    "overlay.window",
    "overlay.restore",
    "overlay.shown",
    "overlay.set_shown",
    "tray.panel",
    "tray.set_panel",
    "pc_lighting.list",
    "pc_lighting.set_zone",
    // Wallpaper Engine's pause (#1120 slice C): its leases follow the contract's lease rules
    // (section 8.5). Every routed caller is `ROUTED_CONN` here; the router keeps them apart
    // (only a lease's holder may name it, and each caller holds at most
    // `hideout_router::MAX_LEASES_PER_CALLER`), `lease.closed` ends one lease, and the link
    // dropping ends them all ([`Link`]'s drop), so a caller that dies never leaves Wallpaper
    // Engine paused.
    "wallpaper-engine.pause",
    "wallpaper-engine.release",
    "wallpaper-engine.status",
];

/// The hub's notice that a lease the module handed out ended (contract section 8.5).
const LEASE_CLOSED: &str = "lease.closed";
/// The hub tells the provider the user pressed Resume at its tray (contract v1.18).
const LEASE_END: &str = "lease.end";

/// Routed calls waiting for the worker, all callers together (#1156 M2). The router already
/// caps one caller at `hideout_router::MAX_INFLIGHT_PER_CALLER` forwarded and unanswered calls
/// (the module never sees who calls, so the per-caller bound lives there); this is the module's
/// own bound on what its one worker has queued. A call over it is answered BUSY (error 3,
/// contract section 8.1 "busy") at once, before anything runs.
pub const MAX_QUEUED_CALLS: usize = 16;

/// How long a routed call may wait for a worker when the router did not say (an older hub):
/// the router answers its caller TIMEOUT after `CALL_TIMEOUT` (30 s) and forgets the call, and
/// running it after that would land side effects for a caller that was told it failed.
pub const CALL_EXPIRY: Duration = Duration::from_secs(20);

/// The router puts the time left before its deadline into a forwarded call's params as
/// `_deadline_ms` (hideout-router `forward_counted`); the module takes it out before the
/// handler sees the params and drops the call this long before that deadline.
const DEADLINE_KEY: &str = "_deadline_ms";
const EXPIRY_MARGIN: Duration = Duration::from_secs(2);

/// Workers per connection: one slow call (a 5-10 s device wait) cannot hold every other
/// caller's call behind it. With the router's provider-wide cap (12 of the queue's 16) and its
/// per-caller cap (4), one caller can occupy at most 3 workers' worth of time only briefly.
pub const CALL_WORKERS: usize = 3;

/// The connection number the module hands the app's handlers for a routed call. Plugin-host
/// connections count from 1, so 0 is nobody's. Only the `wallpaper-engine.*` leases keep
/// anything per connection, under the hub's lease rules (see [`SERVED`]).
pub(crate) const ROUTED_CONN: u64 = 0;

/// The manifest `hideout.exe --adopt` reads, with `@VERSION@` and `@EXE@` to fill ([`manifest`]).
#[cfg_attr(not(test), allow(dead_code))] // read by tests and by the lab, which copies the file
pub const MANIFEST: &str = include_str!("hub_link/module.toml");

/// The manifest for this build, with `exe` as `run[0]`.
pub fn manifest(exe: &str) -> String {
    MANIFEST
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
        .replace("@EXE@", &exe.replace('\\', "\\\\"))
}

/// The values the hub launches the module with (§7.5).
#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    pub pipe: String,
    pub token: String,
    pub instance: String,
    pub hub_pid: u32,
}

impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Launch")
            .field("pipe", &self.pipe)
            .field("token", &"<redacted>")
            .field("instance", &self.instance)
            .field("hub_pid", &self.hub_pid)
            .finish()
    }
}

/// What every hub's router pipe name starts with (§8.2). A launch naming any other pipe (the
/// `foxglove-<user>` alias, a stray name) is refused before anything is opened.
const ROUTER_PIPE_PREFIX: &str = r"\\.\pipe\hideout-";

/// Reads the launch from the command line and environment. `Ok(None)`: no `--module`, so the
/// standalone app (the environment is not looked at). `Err`: `--module` without what the hub
/// passes, in words for the log; the caller exits and never falls back to the user's pipe.
pub fn parse_launch(
    args: impl IntoIterator<Item = OsString>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<Launch>, String> {
    if !args.into_iter().skip(1).any(|a| a == FLAG) {
        return Ok(None);
    }
    let get = |k: &str| env(k).filter(|v| !v.is_empty());
    let (pipe, token, instance, pid) = (
        get("HIDEOUT_PIPE"),
        get("HIDEOUT_TOKEN"),
        get("HIDEOUT_INSTANCE"),
        get("HIDEOUT_HUB_PID"),
    );
    let missing: Vec<&str> = [
        ("HIDEOUT_PIPE", pipe.is_some()),
        ("HIDEOUT_TOKEN", token.is_some()),
        ("HIDEOUT_INSTANCE", instance.is_some()),
        ("HIDEOUT_HUB_PID", pid.is_some()),
    ]
    .into_iter()
    .filter(|(_, there)| !there)
    .map(|(k, _)| k)
    .collect();
    if !missing.is_empty() {
        return Err(format!(
            "Foxglove: --module is for the Hideout hub, which starts this program with {} set; \
             missing: {}. Nothing was started. Run Foxglove without --module to use it on its own.",
            "HIDEOUT_PIPE, HIDEOUT_TOKEN, HIDEOUT_INSTANCE and HIDEOUT_HUB_PID",
            missing.join(", ")
        ));
    }
    let (pipe, token, instance, pid) = (
        pipe.unwrap(),
        token.unwrap(),
        instance.unwrap(),
        pid.unwrap(),
    );
    if !pipe.to_ascii_lowercase().starts_with(ROUTER_PIPE_PREFIX) {
        return Err(format!(
            "Foxglove: --module: HIDEOUT_PIPE is not a Hideout router pipe name ({ROUTER_PIPE_PREFIX}...); \
             nothing was started."
        ));
    }
    let hub_pid =
        pid.trim().parse::<u32>().ok().filter(|p| *p != 0).ok_or(
            "Foxglove: --module: HIDEOUT_HUB_PID is not a process id; nothing was started.",
        )?;
    Ok(Some(Launch {
        pipe,
        token,
        instance,
        hub_pid,
    }))
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();

/// Whether this process runs as the hub's module. False unless [`enter`] found `--module`.
pub fn module_mode() -> bool {
    LAUNCH.get().is_some()
}

/// A planned exit (#1143 P7, contract §7.7): hands everything back as Quit does and ends with
/// `PLANNED_EXIT_CODE` (contract crate), so the hub's supervisor restarts the module without
/// counting a crash. The code is read from the exit of the process the supervisor launched;
/// nothing is sent on the link for it, so no other module can claim or fake it. Module mode
/// only; the callers check.
pub fn planned_exit(why: &str) -> ! {
    crate::foxglove::quit::leave_or_wait();
    crate::foxglove::quit::hand_back(why);
    end_process(foxglove_plugin_api::hideout::PLANNED_EXIT_CODE)
}

/// Ends the process now with `code`. After a GPU reset the driver may hold a lock in its DLL
/// detach that a normal exit would wait on, so Windows ends the process directly.
fn end_process(code: i32) -> ! {
    #[cfg(windows)]
    // SAFETY: the pseudo-handle for this process needs no closing.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        let _ = TerminateProcess(GetCurrentProcess(), code as u32);
    }
    std::process::exit(code)
}

/// First thing in `main`, before any thread: reads the launch, keeps it in memory and removes
/// the `HIDEOUT_*` values from the environment. `Ok(false)` standalone, `Ok(true)` module mode,
/// `Err` for the log and exit code 2.
pub fn enter() -> Result<bool, String> {
    let launch = parse_launch(std::env::args_os(), |k| std::env::var(k).ok());
    // Whatever the outcome, a child process never inherits the hub's values (only with --module
    // is anything read; a standalone start leaves the environment as it found it).
    if !matches!(launch, Ok(None)) {
        for k in [
            "HIDEOUT_PIPE",
            "HIDEOUT_TOKEN",
            "HIDEOUT_INSTANCE",
            "HIDEOUT_HUB_PID",
        ] {
            std::env::remove_var(k);
        }
    }
    match launch? {
        None => Ok(false),
        Some(_) if !cfg!(windows) => {
            Err("Foxglove: --module needs Windows; nothing was started.".into())
        }
        Some(l) => {
            let _ = LAUNCH.set(l);
            Ok(true)
        }
    }
}

// ---- the module's side of the wire, apart from any pipe ----

/// The hub's calls on this module. The legacy module has nothing to hand over, so a drain is
/// done at once; `module.exit` is noted for the runner.
#[derive(Default)]
struct Hub {
    exit: bool,
    /// The app's v1 handlers; `None` answers every routed call with "disconnected".
    devices: Option<std::sync::Arc<dyn foxglove_plugin_host::Devices>>,
    /// The hub has the module (registered and ready): calls are answered only then.
    live: bool,
    /// Opens Settings at a page for a panel's button; `None` uses the host's
    /// ([`super::settings_open::open_page_from_hub`]).
    opener: Option<Opener>,
    /// `module.<id>.provides` facts the hub sent (`facts.changed`), for the link to read.
    changes: Vec<(String, Value)>,
    /// The sensors' facts the hub sent (`sensor.*` and the sensors app's state), in order.
    sensor_changes: Vec<(String, Value)>,
    /// Who holds this module's Wallpaper Engine leases, by the hub's names (#1142, the hub
    /// fact `module.foxglove.lease_holders`), and whether that changed since the panels last
    /// looked.
    holders: Vec<String>,
    holders_changed: bool,
    /// The page's Resume was pressed: the link ends the hub's leases (`lease.end`).
    resume_asked: bool,
    /// Resume was pressed here or at the hub's tray: the section says "Resumed." once.
    resumed: bool,
    /// The row keys of the allow list the hub was last shown, by index: a switch's node names
    /// only an index, and it means the wallpaper that row was when the hub drew it.
    we_keys: Vec<String>,
    /// Told the hub's `starts_at_sign_in` fact (a change, or its first sight); `None` ignores it.
    signin: Option<Box<dyn Fn(bool) + Send>>,
    /// The Lighting page's wiring (#1696).
    lights: super::hub_lights::Lights,
}

/// The hub fact saying Hideout starts at sign-in (read-only).
fn signin_key() -> String {
    format!("module.{ID}.starts_at_sign_in")
}

/// The hub fact naming who holds this module's leases (contract section 8.5, v1.17).
fn holders_key() -> String {
    format!("module.{ID}.lease_holders")
}

/// The manifest's one action: Identify shows the layer overlay.
const IDENTIFY: &str = "identify";

/// The lease family Wallpaper Engine's pause belongs to.
const WE_FAMILY: &str = "wallpaper-engine";

/// The holder names of the Wallpaper Engine family in a `lease_holders` value.
fn we_holders(value: &Value) -> Vec<String> {
    value[WE_FAMILY]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str().map(String::from))
        .collect()
}

/// What a panel's button opens Settings with.
pub type Opener = Arc<dyn Fn(super::shell::Page) + Send + Sync>;

impl Handler for Hub {
    fn drain(&mut self, _drain: ModuleDrain) -> Result<DrainResult, RpcError> {
        Ok(DrainResult::Done)
    }
    fn exit(&mut self) {
        self.exit = true;
    }
    fn notification(&mut self, method: &str, params: Value) {
        if method == LEASE_CLOSED {
            // Any reason ends it: `released` (the release call came first and may still be
            // queued; the lease table keeps the outcome for it), `disconnect`, `revoked`,
            // `restart`, and reasons a later contract adds. Only ever one lease, and only the
            // hub can send this (a hub-owned name, section 8.3).
            if params["reason"].as_str() == Some("disconnect") {
                // The app that held it stopped: if it was the last, the section says so.
                super::we_after::holder_stopped(std::time::Instant::now());
            }
            if let (Some(d), Some(lease)) = (self.devices.as_ref(), params["lease"].as_str()) {
                d.lease_closed(ROUTED_CONN, lease);
            }
            return;
        }
        if method == LEASE_END {
            // The user's Resume at the hub's tray (v1.18, #1248): the hub ended its routed
            // leases already; the local API's callers end here, so the tray ends the same
            // pauses as the page's Resume. Nothing goes back to the hub.
            if params["family"].as_str() == Some(WE_FAMILY) {
                self.resumed = true;
                super::wallpaper_sync::resume_all();
            }
            return;
        }
        if method == "ui.visibility" {
            if params["panel"].as_str() == Some(super::hub_lighting::PANEL) {
                if let Some(state) = params["state"].as_str() {
                    self.lights.visibility(state);
                }
            }
            return;
        }
        if method != "facts.changed" {
            return;
        }
        if params["key"].as_str() == Some(holders_key().as_str()) {
            self.set_holders(we_holders(&params["value"]));
            return;
        }
        if params["key"].as_str() == Some(signin_key().as_str()) {
            if let (Some(tell), Some(on)) = (&self.signin, params["value"].as_bool()) {
                tell(on);
            }
            return;
        }
        if let Some(key) = params["key"]
            .as_str()
            .filter(|k| *k == super::temperature_feed::APP_STATE_KEY || k.starts_with("sensor."))
        {
            self.sensor_changes
                .push((key.to_string(), params["value"].clone()));
            return;
        }
        if let Some(key) = params["key"].as_str().filter(|k| is_provides(k)) {
            self.changes
                .push((key.to_string(), params["value"].clone()));
        }
    }
    /// A click on one of the panels' buttons (the hub sends `kind: "click"`): opens Settings at
    /// the page of that part. Only while the hub has the module; nothing else is a button.
    fn ui_event(&mut self, event: UiEvent) -> Result<Value, RpcError> {
        if !self.live {
            return Err(RpcError::new(code::DISCONNECTED, "disconnected"));
        }
        if event.panel == super::hub_panels::PAGE && event.node.starts_with("we-") {
            let value = event.value.as_bool();
            if matches!(event.kind.as_str(), "click" | "change") && event.node != "we-resume" {
                let done = super::we_panel::handle(&event.node, value, &self.we_keys);
                super::we_panel::changed();
                return match done {
                    Ok(()) => Ok(json!({})),
                    Err(why) => Err(RpcError::new(code::INVALID_PARAMS, &why)),
                };
            }
        }
        if event.kind == "click" && super::hub_panels::is_resume(&event.panel, &event.node) {
            // The user's word (#1142): every hold ends, the local API's at once, the hub's
            // callers' through `lease.end` (sent by the link after this answer).
            super::wallpaper_sync::resume_all();
            self.resume_asked = true;
            self.resumed = true;
            return Ok(json!({}));
        }
        let part = super::hub_panels::Part::of_event(&event.panel, &event.node);
        if event.panel == super::hub_lighting::PANEL && part.is_none() {
            return match self.lights.event(&event.node, &event.kind, &event.value) {
                Ok(()) => Ok(json!({})),
                Err(why) => Err(RpcError::new(code::INVALID_PARAMS, &why)),
            };
        }
        if event.kind == "click" {
            if let Some(part) = part {
                let page = part.settings_page();
                match &self.opener {
                    Some(open) => open(page),
                    None => super::settings_open::open_page_from_hub(page),
                }
            }
        }
        Ok(json!({}))
    }
    /// `action.invoke` for the manifest's `identify` (the hub's Identify): shows the layer
    /// overlay, the same setting as the Keyboard page's checkbox (`overlay.set_shown`). Only
    /// while the hub has the module; any other id is not an action of this module.
    fn action(&mut self, action: ActionInvoke) -> Result<Value, RpcError> {
        if !self.live {
            return Err(RpcError::new(code::DISCONNECTED, "disconnected"));
        }
        if action.action != IDENTIFY {
            return Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("no action {}", action.action),
            ));
        }
        let Some(devices) = self.devices.as_ref() else {
            return Err(RpcError::new(code::DISCONNECTED, "disconnected"));
        };
        run_handler(devices.as_ref(), "overlay.set_shown", json!({"on": true}))?;
        Ok(json!({}))
    }
    /// A routed v1 call. The router has already checked the caller's permission; the name is
    /// checked again here against [`SERVED`], so a hub that routes more than the manifest names
    /// still reaches nothing else.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        if !SERVED.contains(&method) {
            return Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("no method {method}"),
            ));
        }
        let Some(devices) = self.devices.as_ref().filter(|_| self.live) else {
            return Err(RpcError::new(code::DISCONNECTED, "disconnected"));
        };
        run_handler(devices.as_ref(), method, params)
    }
}

impl Hub {
    fn set_holders(&mut self, names: Vec<String>) {
        if names != self.holders {
            self.holders = names;
            self.holders_changed = true;
        }
    }
}

/// Whether `key` is `module.<id>.provides`.
fn is_provides(key: &str) -> bool {
    key.strip_prefix("module.")
        .and_then(|k| k.strip_suffix(".provides"))
        .is_some_and(|id| !id.is_empty())
}

/// The module id of a `module.<id>.provides` key.
fn provider_of(key: &str) -> &str {
    key.strip_prefix("module.")
        .and_then(|k| k.strip_suffix(".provides"))
        .unwrap_or(key)
}

/// The served methods that name a keyboard (`device`, the plugin API's `DeviceParams`) and, through
/// the hub, may leave it out to mean the one keyboard this module serves (#1736).
///
/// The hub routes no `devices.*` call to this module (see [`SERVED`]), so a caller of the hub has
/// no way to learn the id these calls ask for: `foxglove-lab health`, which reads the keyboard's
/// health through `health.read`, failed at `devices.list` (-32601). Without `device` the module
/// fills in the keyboard it holds its own host link to (`Devices::host_keyboard`), never another
/// device (a VIA board).
///
/// What must hold: nothing here widens what a caller may do. The router has already checked the
/// caller's permission for the method (`devices.read` for both) exactly as before; a call that
/// names a device is passed on unchanged, and the standalone pipe still requires the id. The id
/// is never returned to the caller: an error on a call the module filled in is answered in fixed
/// words ([`FILLED_FAILED`]) with the handler's code and nothing of its message or data.
pub const FOR_THE_KEYBOARD: &[&str] = &["health.read", "lights.page"];

/// The app's handler for one routed call (it may block for seconds).
fn run_handler(
    devices: &dyn foxglove_plugin_host::Devices,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let (params, filled) = for_the_keyboard(devices, method, params)?;
    devices.call_from(ROUTED_CONN, method, params).map_err(|e| {
        if filled {
            RpcError::new(i64::from(e.code), FILLED_FAILED)
        } else {
            RpcError {
                code: i64::from(e.code),
                message: e.message,
                data: e.data,
            }
        }
    })
}

/// What a caller is told when no keyboard is there for a call the module would fill in.
pub const NO_KEYBOARD: &str = "no keyboard with Foxglove's host link";

/// What a caller is told when a call the module filled in failed: the handler's own message
/// could name the id, so it is not passed on (the code is).
pub const FILLED_FAILED: &str = "the keyboard with Foxglove's host link couldn't answer this call";

/// `params` with `device` set to the keyboard this module holds its host link to, for a
/// [`FOR_THE_KEYBOARD`] call that names none, and whether it was filled in; any other call as it
/// came. No such keyboard: DISCONNECTED ([`NO_KEYBOARD`]), as the standalone handler answers for
/// a keyboard that isn't there, and the handler is not asked.
fn for_the_keyboard(
    devices: &dyn foxglove_plugin_host::Devices,
    method: &str,
    params: Value,
) -> Result<(Value, bool), RpcError> {
    let named = params.get("device").is_some_and(|d| !d.is_null());
    if !FOR_THE_KEYBOARD.contains(&method) || named {
        return Ok((params, false));
    }
    let id = devices
        .host_keyboard()
        .ok_or_else(|| RpcError::new(code::DISCONNECTED, NO_KEYBOARD))?;
    let mut params = match params {
        Value::Object(_) => params,
        _ => json!({}),
    };
    params["device"] = json!(id);
    Ok((params, true))
}

/// One routed call waiting for the worker.
pub(super) struct Job {
    id: Value,
    method: String,
    params: Value,
    /// Past this the router has timed the call out (or is about to): never run it.
    expires: Instant,
}

/// What the worker made of a [`Job`]: the answer for the hub.
pub(super) struct Reply {
    id: Value,
    outcome: Result<Value, RpcError>,
}

/// The bounded queue between the link thread and the worker. Closed with its connection: a
/// call queued for a link that has gone is never run.
#[derive(Default)]
pub(super) struct CallQueue {
    state: Mutex<(VecDeque<Job>, bool)>,
    wake: Condvar,
}

impl CallQueue {
    fn lock(&self) -> std::sync::MutexGuard<'_, (VecDeque<Job>, bool)> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues a job; `false` when the queue is full (or closed). Jobs already past
    /// [`CALL_EXPIRY`] are dropped first: their callers were answered TIMEOUT by the router.
    fn push(&self, job: Job, now: Instant) -> bool {
        let mut g = self.lock();
        g.0.retain(|j| !expired(j, now));
        if g.1 || g.0.len() >= MAX_QUEUED_CALLS {
            return false;
        }
        g.0.push_back(job);
        self.wake.notify_one();
        true
    }

    /// The next job without waiting (tests; the worker uses [`CallQueue::wait`]).
    #[cfg(test)]
    fn try_pop(&self) -> Option<Job> {
        self.lock().0.pop_front()
    }

    /// Waits for the next job; `None` when the queue is closed.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn wait(&self) -> Option<Job> {
        let mut g = self.lock();
        loop {
            if g.1 {
                return None;
            }
            if let Some(j) = g.0.pop_front() {
                return Some(j);
            }
            g = self.wake.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn close(&self) {
        let mut g = self.lock();
        g.1 = true;
        g.0.clear();
        self.wake.notify_all();
    }

    fn is_closed(&self) -> bool {
        self.lock().1
    }
}

/// A lease a reply hands out, if any (a string `lease` in a result, contract section 8.5).
fn handed_out(reply: &Reply) -> Option<&str> {
    reply.outcome.as_ref().ok()?.get("lease")?.as_str()
}

fn expired(job: &Job, now: Instant) -> bool {
    now >= job.expires
}

/// Runs one job unless it expired while queued (then `None`: dropped, never run).
pub(super) fn execute(
    devices: &dyn foxglove_plugin_host::Devices,
    job: Job,
    now: Instant,
) -> Option<Reply> {
    if expired(&job, now) {
        return None;
    }
    // A handler that panics answers an internal error: the caller is not left to the router's
    // timeout and the worker lives on (#1156 review).
    let (method, params) = (job.method, job.params);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_handler(devices, &method, params)
    }))
    .unwrap_or_else(|_| {
        crate::foxglove::app_log::line(&format!(
            "Foxglove: the handler of {method} panicked; answered an internal error"
        ));
        Err(RpcError::new(code::INTERNAL, "internal error"))
    });
    Some(Reply {
        outcome,
        id: job.id,
    })
}

/// The worker: runs queued jobs one at a time until the queue closes, handing each answer to
/// `deliver` (which wakes the link thread; the link thread alone writes to the hub).
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn work(
    queue: &CallQueue,
    devices: &dyn foxglove_plugin_host::Devices,
    mut deliver: impl FnMut(Reply),
) {
    while let Some(job) = queue.wait() {
        if let Some(reply) = execute(devices, job, Instant::now()) {
            hand_over(queue, devices, reply, &mut deliver);
        }
    }
}

/// Gives a worker's answer to the link, unless the link has gone: then nobody can hold or name
/// a lease the answer hands out (the link ended every routed lease when it dropped, maybe
/// before this one existed), so that lease ends here.
pub(super) fn hand_over(
    queue: &CallQueue,
    devices: &dyn foxglove_plugin_host::Devices,
    reply: Reply,
    deliver: &mut impl FnMut(Reply),
) {
    if queue.is_closed() {
        if let Some(lease) = handed_out(&reply) {
            devices.lease_closed(ROUTED_CONN, lease);
        }
        return;
    }
    deliver(reply);
}

/// [`work`] that cannot end quietly: when the worker dies (a panic outside the handler, which
/// `execute` already answers), the queue is closed and `lost` runs, so the link ends the
/// connection instead of keeping a link whose calls nobody runs.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn run_worker(
    queue: &CallQueue,
    devices: &dyn foxglove_plugin_host::Devices,
    deliver: impl FnMut(Reply),
    lost: impl FnOnce(),
) {
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        work(queue, devices, deliver)
    }));
    if ended.is_err() {
        queue.close();
        lost();
    }
}

/// How far the handshake is (§7.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Fresh,
    Initializing,
    /// Asked the hub which methods the others provide; registers when it answers.
    Surveying,
    Registering,
    Live,
}

/// What a hub line led to.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing for the caller to do.
    Nothing,
    /// The hub has the module (`module.ready` sent): send the snapshot of the facts, and apply
    /// [`Link::off`].
    Ready,
    /// Another module started or stopped providing methods of a feature: [`Link::off`] is the
    /// set of features that are off now, and the registration was sent again without them.
    Handoff,
    /// `module.exit`: hand back and exit 0.
    Exit,
    /// The hub refused the module; the text is for the log. The module ends.
    Refused(String),
}

/// One connection's worth of module protocol over `W`.
pub struct Link<W: Write> {
    session: Session<io::Empty, W>,
    launch: Launch,
    hub: Hub,
    phase: Phase,
    /// Whether the hub lets this module publish `keyboard.*`.
    publishing: bool,
    /// What went wrong with facts, said once.
    said: bool,
    /// Log lines for the caller (kept apart so tests can read them).
    log: Vec<String>,
    /// Where routed calls go to run off the link thread; `None` runs them inline (tests).
    queue: Option<Arc<CallQueue>>,
    /// The panels the hub has now (what `ui.register` or the last patches made), for the next diff.
    shown: Option<Vec<Value>>,
    /// The hub lets the module read `module.*` (the registry check can run).
    watching: bool,
    /// Each other module's provided method patterns, from `module.<id>.provides`.
    provided: std::collections::BTreeMap<String, Vec<String>>,
    /// The features switched off for another module's sake now.
    off: Vec<&'static str>,
    /// Wallpaper Engine as the page shows it, for the hub's holder names (#1142); the app's
    /// reads Wallpaper Engine at each refresh, tests give their own.
    wallpaper: WallpaperProbe,
    /// What Temperature reads from the hub on this connection.
    sensors: Sensors,
    /// The local holders' names and whether a resume is owed, as the hub was told on this
    /// connection (#1120 slice 1; `owed`, contract 1.23, #1420).
    /// `None`: the last telling was refused, so the hub's state is unknown (tell again).
    held_sent: Option<(Vec<String>, bool)>,
    /// An older hub's refusal of `lease.holders` was logged (once).
    held_said: bool,
    /// The section's after-line for this connection (a new one forgets who was there).
    after: super::we_after::Tracker,
}

/// Temperature's side of one connection ([`super::temperature_feed`]): the facts, and the
/// subscription that is made only while the scene asks for it.
struct Sensors {
    feed: super::temperature_feed::Feed,
    sub: super::temperature_feed::Subscription,
    /// The `facts.list` request that carries the values now.
    list: Option<i64>,
    /// A missing grant was logged (once).
    said: bool,
    /// The last status handed to [`Link::take_sensor_status`].
    sent: Option<super::temperature_feed::Status>,
}

impl Sensors {
    fn new() -> Sensors {
        Sensors {
            feed: super::temperature_feed::Feed::new(super::temperature::DEFAULT_SOURCE),
            sub: Default::default(),
            list: None,
            said: false,
            sent: None,
        }
    }

    /// The hub lets this module read the sensors, and the link is up.
    fn allowed(&self) -> bool {
        !matches!(
            self.feed.status(),
            super::temperature_feed::Status::NotAllowed | super::temperature_feed::Status::HubLost
        )
    }
}

/// Reads Wallpaper Engine for the page's section, given the hub's holder names.
pub type WallpaperProbe = fn(&[String]) -> Option<super::hub_panels::Wallpaper>;

/// Wallpaper Engine now, read when the panels refresh (an event: a fact, a guard, a hub line),
/// never on a timer. `None` while it isn't installed (no section).
#[cfg(not(test))]
fn wallpaper_now(holders: &[String]) -> Option<super::hub_panels::Wallpaper> {
    if !super::wallpaper_engine::presence().installed() {
        return None;
    }
    let running = super::wallpaper_engine::running_now();
    let full_screen = !matches!(
        super::screen_glow::full_screen_now(),
        super::screen_glow::FullScreen::Nothing
    );
    // Wallpaper Engine quit during a pause and came back playing: the leases are still live
    // but hold nothing, so the page names no holder and offers no Resume.
    let stale = super::wallpaper_sync::pause_stale_now();
    Some(super::hub_panels::Wallpaper {
        running,
        user_paused: super::live_feed::wallpaper_paused(),
        playing: super::live_feed::wallpaper_playing(),
        engine: super::wallpaper_engine::NAME.to_string(),
        after: None,
        full_screen,
        holders: if stale { Vec::new() } else { holders.to_vec() },
        reasons: if stale {
            Vec::new()
        } else {
            super::wallpaper_sync::reasons_now()
        },
        // Not while a paired wallpaper plays: the user pressed Play, so nothing is owed.
        play_owed: super::wallpaper_sync::owed_shown_now(),
        allow: Some(super::we_panel::inputs_now(running)),
    })
}

/// Tests read no Wallpaper Engine unless they give a probe ([`Link::with_wallpaper`]).
#[cfg(test)]
fn wallpaper_now(_: &[String]) -> Option<super::hub_panels::Wallpaper> {
    None
}

impl<W: Write> Drop for Link<W> {
    fn drop(&mut self) {
        // The queue first: a call still running sees it closed and ends what it hands out.
        if let Some(q) = &self.queue {
            q.close();
        }
        // The hub is gone, so every lease its callers held through this link ends (section
        // 8.5: a provider treats the leases of a connection that ended as ended); the last
        // Wallpaper Engine pause plays. A reconnect starts with none.
        if let Some(d) = &self.hub.devices {
            d.closed(ROUTED_CONN);
        }
    }
}

impl<W: Write> Link<W> {
    pub fn new(writer: W, launch: Launch) -> Link<W> {
        Link {
            session: Session::new(io::empty(), writer),
            launch,
            hub: Hub::default(),
            phase: Phase::Fresh,
            publishing: false,
            said: false,
            log: Vec::new(),
            queue: None,
            shown: None,
            watching: false,
            provided: Default::default(),
            off: Vec::new(),
            wallpaper: wallpaper_now,
            sensors: Sensors::new(),
            // A new connection: the hub has no list of ours.
            held_sent: Some((Vec::new(), false)),
            held_said: false,
            after: Default::default(),
        }
    }

    /// Tells `tell` what the hub says about starting at sign-in.
    pub fn with_signin(mut self, tell: Box<dyn Fn(bool) + Send>) -> Self {
        self.hub.signin = Some(tell);
        self
    }

    /// Reads Wallpaper Engine for the page through `probe` (tests).
    #[cfg(test)]
    pub fn with_wallpaper(mut self, probe: WallpaperProbe) -> Self {
        self.wallpaper = probe;
        self
    }

    /// When the after-line that began with the last refresh ends: the loop arms one wake-up.
    pub fn take_note_deadline(&mut self) -> Option<Instant> {
        self.after.take_deadline()
    }

    /// The panels should be drawn again: the hub's holder names changed (#1142), or the
    /// Lighting page did (#1696).
    pub fn take_panels_stale(&mut self) -> bool {
        std::mem::take(&mut self.hub.holders_changed) | self.hub.lights.take_stale()
    }

    /// Gives the Lighting page a keyboard of the test's own.
    #[cfg(test)]
    pub fn with_lights(mut self, desk: Box<dyn super::hub_lights::Desk>) -> Self {
        self.hub.lights.set_desk(desk);
        self
    }

    /// Wakes the link thread once the Lighting page's read has ended.
    pub fn with_lights_wake(mut self, wake: super::hub_lights::Wake) -> Self {
        self.hub.lights.set_wake(wake);
        self
    }

    /// The app says the lights changed (#1696).
    pub fn lights_changed(&mut self) {
        self.hub.lights.lights_changed();
    }

    /// The Lighting page's read ended.
    pub fn lights_read(&mut self) {
        self.hub.lights.read_done();
    }

    /// The app that provides the lights' methods while they are off here.
    fn lights_owner(&self) -> Option<String> {
        if !self.off.contains(&"foxglove.lights") {
            return None;
        }
        self.provided
            .iter()
            .find(|(id, methods)| {
                let one = [((*id).clone(), (*methods).clone())].into();
                super::features::plan(ID, &one).contains(&"foxglove.lights")
            })
            .map(|(id, _)| id.clone())
    }

    /// The features that are off in this module because another module provides their methods.
    pub fn off(&self) -> &[&'static str] {
        &self.off
    }

    /// The v1 methods this module claims now: [`SERVED`] less the areas of the features that
    /// are off.
    pub fn claimed(&self) -> Vec<String> {
        SERVED
            .iter()
            .filter(|m| !super::features::withheld(m, &self.off))
            .map(|m| m.to_string())
            .collect()
    }

    fn send_register(&mut self) -> Result<(), SessionError> {
        let methods = self.claimed();
        self.session.register(&ModuleRegister {
            facts: vec![FACTS.into()],
            methods,
            apis: [("foxglove".to_string(), API.to_string())].into(),
            ..Default::default()
        })?;
        Ok(())
    }

    /// Takes the `module.<id>.provides` changes the hub sent into the registry view.
    fn absorb(&mut self, changes: Vec<(String, Value)>) {
        for (key, value) in changes {
            let id = provider_of(&key).to_string();
            if id == ID {
                continue;
            }
            let list: Vec<String> = value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            if list.is_empty() {
                self.provided.remove(&id);
            } else {
                self.provided.insert(id, list);
            }
        }
    }

    /// Re-reads the plan: when the set of features to turn off changed, registers again
    /// without (or with) their methods and says so.
    fn rehand(&mut self) -> Result<bool, SessionError> {
        let want = super::features::plan(ID, &self.provided);
        if want == self.off {
            return Ok(false);
        }
        let gone: Vec<&str> = want
            .iter()
            .filter(|f| !self.off.contains(f))
            .copied()
            .collect();
        let back: Vec<&str> = self
            .off
            .iter()
            .filter(|f| !want.contains(f))
            .copied()
            .collect();
        if !gone.is_empty() {
            self.log.push(format!(
                "Foxglove: another module provides the methods of {}; those features are off here",
                gone.join(", ")
            ));
        }
        if !back.is_empty() {
            self.log.push(format!(
                "Foxglove: the module that provided {} is gone; claiming them again",
                back.join(", ")
            ));
        }
        self.off = want;
        let owner = self.lights_owner();
        self.hub.lights.set_other_app(owner);
        self.send_register()?;
        Ok(true)
    }

    /// Opens Settings through `opener` for the panels' buttons (tests; the app uses the host's).
    #[cfg(test)]
    pub fn with_opener(mut self, opener: Opener) -> Self {
        self.hub.opener = Some(opener);
        self
    }

    /// Shows the panels for `facts` (the module's `keyboard.*`) and the guard's state: the
    /// first time `ui.register`, afterwards `ui.patch` of what changed (a new `ui.register` when
    /// the shape did). Nothing before the hub has the module, or when nothing changed.
    pub fn refresh_panels(
        &mut self,
        facts: &[(String, Fact)],
        stopped: super::hub_panels::Stopped,
    ) -> Result<(), SessionError> {
        if self.phase != Phase::Live {
            return Ok(());
        }
        let mut wallpaper = (self.wallpaper)(&self.hub.holders);
        if let Some(w) = wallpaper.as_mut() {
            let now = Instant::now();
            // A play owed (#1399) is a hold too: no "Resumed." shows while the wallpapers are
            // still paused.
            let held = w.held() || w.play_owed;
            if self.after.shrank(&w.holders, held) {
                super::we_after::clear_stop();
            }
            let stop = !held && super::we_after::take_stop(now);
            w.after = self
                .after
                .update(&w.holders, held, w.running, w.user_paused, stop, now);
        }
        self.hub.we_keys = wallpaper
            .as_ref()
            .and_then(|w| w.allow.as_ref())
            .map(|i| super::we_panel::view(i).keys)
            .unwrap_or_default();
        let mut view = super::hub_panels::View::of(facts, stopped).with_wallpaper(wallpaper);
        view.hub_1_8 = self.hub.lights.hub_1_8;
        view.lighting = self.hub.lights.page(
            view.connected,
            view.name.clone(),
            view.lights.source,
            view.layer.and_then(|l| u8::try_from(l).ok()),
        );
        let panels = super::hub_panels::panels(&view);
        if self.shown.as_ref() == Some(&panels) {
            return Ok(());
        }
        let patches = self.shown.as_ref().and_then(|old| {
            if old.len() != panels.len() {
                return None;
            }
            let mut all = Vec::new();
            for (o, n) in old.iter().zip(&panels) {
                if (&o["id"], &o["title"], &o["icon"], &o["slot"])
                    != (&n["id"], &n["title"], &n["icon"], &n["slot"])
                {
                    return None;
                }
                let ops = foxglove_plugin::ui::diff(&o["tree"], &n["tree"])?;
                if !ops.is_empty() {
                    all.push((n["id"].as_str()?.to_string(), ops));
                }
            }
            Some(all)
        });
        match patches {
            Some(all) => {
                for (panel, ops) in all {
                    let ops: Vec<PatchOp> = serde_json::from_value(Value::Array(ops))
                        .map_err(|e| SessionError::Protocol(e.to_string()))?;
                    self.session.ui_patch(&UiPatch { panel, ops })?;
                }
            }
            None => {
                self.session.ui_register(&Register {
                    instance: self.launch.instance.clone(),
                    panels: panels.clone(),
                })?;
            }
        }
        self.shown = Some(panels);
        Ok(())
    }

    /// Runs routed calls on a worker instead of inline (#1156 M2): the link thread only reads
    /// lines and writes answers, so a 5-10 s handler cannot hold up the keyboard facts or
    /// `module.exit`. Returns the queue for the worker ([`work`]).
    pub(super) fn with_worker(&mut self) -> Arc<CallQueue> {
        let q = Arc::new(CallQueue::default());
        self.queue = Some(q.clone());
        q
    }

    /// Sends the worker's answer to the hub.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn respond(&mut self, reply: Reply) -> Result<(), SessionError> {
        self.session.respond(reply.id, reply.outcome)
    }

    /// A routed request for a served name, taken apart; `None` for anything else (the SDK
    /// handles those, `-32601` for a name that is not served included).
    fn routed(text: &str) -> Option<(Value, String, Value)> {
        let msg: Value = serde_json::from_str(text).ok()?;
        if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return None;
        }
        let method = msg.get("method")?.as_str()?;
        let id = msg.get("id")?.clone();
        SERVED.contains(&method).then(|| {
            (
                id,
                method.to_string(),
                msg.get("params").cloned().unwrap_or_else(|| json!({})),
            )
        })
    }

    /// A routed call: refused at once when the hub does not have the module or the queue is
    /// full (BUSY, error 3), else queued for the worker (or run inline without one).
    fn submit(
        &mut self,
        (id, method, mut params): (Value, String, Value),
        now: Instant,
    ) -> Result<(), SessionError> {
        // The router's remaining time, out of the params the handler sees.
        let left = params
            .as_object_mut()
            .and_then(|m| m.remove(DEADLINE_KEY))
            .and_then(|v| v.as_u64())
            .map(Duration::from_millis);
        let expires = now
            + left
                .map(|l| l.saturating_sub(EXPIRY_MARGIN))
                .unwrap_or(CALL_EXPIRY);
        let live = self.hub.devices.is_some() && self.hub.live;
        let outcome = match (&self.queue, live) {
            (_, false) => Err(RpcError::new(code::DISCONNECTED, "disconnected")),
            (None, true) => self.hub.call(&method, params),
            (Some(q), true) => {
                let job = Job {
                    id: id.clone(),
                    method,
                    params,
                    expires,
                };
                // Already past what the router allows: it has answered the caller or is about
                // to, and nothing may run.
                if expired(&job, now) {
                    return Ok(());
                }
                if q.push(job, now) {
                    return Ok(());
                }
                Err(RpcError::new(code::BUSY, "busy"))
            }
        };
        self.session.respond(id, outcome)
    }

    /// Gives the module the app's v1 handlers to answer routed calls with.
    pub fn with_devices(
        mut self,
        devices: std::sync::Arc<dyn foxglove_plugin_host::Devices>,
    ) -> Self {
        self.hub.devices = Some(devices);
        self
    }

    /// The writer (in tests: what the module sent).
    #[cfg(test)]
    pub fn writer_mut(&mut self) -> &mut W {
        self.session.writer_mut()
    }

    /// Whether the hub has the module (registered, `module.ready` sent).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn registered(&self) -> bool {
        self.phase == Phase::Live
    }

    /// Whether facts are going to the hub.
    pub fn live(&self) -> bool {
        self.phase == Phase::Live && self.publishing
    }

    /// Takes the log lines so far.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// `initialize` (§7.5 step 2).
    pub fn start(&mut self) -> Result<(), SessionError> {
        self.session.initialize(&InitializeModule {
            id: ID.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            instance: self.launch.instance.clone(),
            token: self.launch.token.clone(),
            hub: HUB.into(),
            api: [("foxglove".to_string(), API.to_string())].into(),
        })?;
        self.phase = Phase::Initializing;
        Ok(())
    }

    /// One line from the hub.
    pub fn line(&mut self, text: &str) -> Result<Step, SessionError> {
        self.line_at(text, Instant::now())
    }

    /// [`Link::line`] with the clock given (tests use a fake one).
    pub(super) fn line_at(&mut self, text: &str, now: Instant) -> Result<Step, SessionError> {
        if let Some(call) = Self::routed(text) {
            self.submit(call, now)?;
            return Ok(Step::Nothing);
        }
        let got = self.session.handle_line(text, &mut self.hub)?;
        if self.hub.exit {
            return Ok(Step::Exit);
        }
        if std::mem::take(&mut self.hub.resumed) {
            // The names now, before the hub's facts drop them: the after-line says whose.
            self.after.resume_pressed(&self.hub.holders, Instant::now());
        }
        if std::mem::take(&mut self.hub.resume_asked) {
            self.log
                .push("Foxglove: Resume pressed; every Wallpaper Engine pause ends".into());
            self.session
                .request("lease.end", json!({ "family": WE_FAMILY }))?;
        }
        let changes = std::mem::take(&mut self.hub.changes);
        if !changes.is_empty() {
            self.absorb(changes);
            if self.phase == Phase::Live && self.rehand()? {
                return Ok(Step::Handoff);
            }
        }
        for (key, value) in std::mem::take(&mut self.hub.sensor_changes) {
            // The sensors' own facts only while subscribed (a late one is dropped); the sensors
            // app's state comes through the registry subscription at any time.
            if key == super::temperature_feed::APP_STATE_KEY || self.sensors.sub.listening() {
                self.sensors.feed.fact(&key, &value);
            }
        }
        let Incoming::Response {
            id,
            method,
            outcome,
        } = got
        else {
            return Ok(Step::Nothing);
        };
        match (method.as_str(), outcome) {
            ("facts.subscribe", outcome) if self.sensors.sub.owns(id) => {
                let number = match &outcome {
                    Ok(result) => result["subscription"].as_u64(),
                    Err(e) => {
                        // Refused: no retry loop; the next change of the wish asks again.
                        self.log.push(format!(
                            "Foxglove: the hub would not let it read the PC sensors ({})",
                            reason(e)
                        ));
                        None
                    }
                };
                if outcome.is_ok() && number.is_none() {
                    // Ok without a number: nothing to hold or to end, not a refusal.
                    self.sensors.sub.answered_without_number();
                    return Ok(Step::Nothing);
                }
                if let Some(super::temperature_feed::Act::Unsubscribe(n)) =
                    self.sensors.sub.answered(number)
                {
                    self.session
                        .request("facts.unsubscribe", json!({ "subscription": n }))?;
                    self.sensors.feed.clear();
                }
                Ok(Step::Nothing)
            }
            ("facts.list", outcome) if self.sensors.list == Some(id) => {
                self.sensors.list = None;
                // An error is fine: the values come with the changes.
                if let (Ok(result), true) = (outcome, self.sensors.sub.listening()) {
                    for f in result["facts"].as_array().into_iter().flatten() {
                        if let Some(key) = f["key"].as_str() {
                            self.sensors.feed.fact(key, &f["value"]);
                        }
                    }
                }
                Ok(Step::Nothing)
            }
            ("initialize", Ok(result)) => {
                self.hub.lights.hub_1_8 = result["hub"]
                    .as_str()
                    .is_some_and(super::hub_lighting::hub_takes_1_8);
                self.hub.lights.allowed = result["granted"]
                    .as_array()
                    .is_some_and(|g| g.iter().any(|p| p.as_str() == Some(GRANT_KEYBOARD)));
                self.sensors.feed.link(
                    true,
                    result["granted"]
                        .as_array()
                        .is_some_and(|g| g.iter().any(|p| p.as_str() == Some(GRANT_SENSORS))),
                );
                let granted = result["granted"]
                    .as_array()
                    .is_some_and(|g| g.iter().any(|p| p.as_str() == Some(GRANT)));
                self.publishing = granted;
                if !granted {
                    self.say(format!(
                        "Foxglove: the hub has not granted {GRANT}; the module runs without \
                         publishing the keyboard's facts to it"
                    ));
                }
                self.watching = result["granted"]
                    .as_array()
                    .is_some_and(|g| g.iter().any(|p| p.as_str() == Some(GRANT_REGISTRY)));
                if self.watching {
                    // Subscribe first, list second: a change between the two is not lost.
                    self.session
                        .request("facts.subscribe", json!({ "pattern": "module.*" }))?;
                    self.session
                        .request("facts.list", json!({ "pattern": "module.*" }))?;
                    self.phase = Phase::Surveying;
                    return Ok(Step::Nothing);
                }
                self.send_register()?;
                self.phase = Phase::Registering;
                Ok(Step::Nothing)
            }
            ("facts.list", outcome) if self.phase == Phase::Surveying => {
                match outcome {
                    Ok(result) => {
                        // The sensors app's state, or its absence: not installed.
                        let app = result["facts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|f| {
                                f["key"].as_str() == Some(super::temperature_feed::APP_STATE_KEY)
                            })
                            .map_or(Value::Null, |f| f["value"].clone());
                        self.sensors
                            .feed
                            .fact(super::temperature_feed::APP_STATE_KEY, &app);
                        let found = result["facts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|f| {
                                if f["key"].as_str() == Some(holders_key().as_str()) {
                                    self.hub.set_holders(we_holders(&f["value"]));
                                }
                                if f["key"].as_str() == Some(signin_key().as_str()) {
                                    if let (Some(tell), Some(on)) =
                                        (&self.hub.signin, f["value"].as_bool())
                                    {
                                        tell(on);
                                    }
                                }
                                f["key"].as_str().is_some_and(is_provides)
                            })
                            .map(|f| {
                                (
                                    f["key"].as_str().unwrap_or_default().to_string(),
                                    f["value"].clone(),
                                )
                            })
                            .collect();
                        self.absorb(found);
                    }
                    Err(e) => self.say(format!(
                        "Foxglove: the hub would not list the other modules ({}); no feature is \
                         handed off",
                        reason(&e)
                    )),
                }
                self.off = super::features::plan(ID, &self.provided);
                let owner = self.lights_owner();
                self.hub.lights.set_other_app(owner);
                self.send_register()?;
                self.phase = Phase::Registering;
                Ok(Step::Nothing)
            }
            ("initialize", Err(e)) => Ok(Step::Refused(format!(
                "Foxglove: the hub refused this module: {}",
                reason(&e)
            ))),
            ("module.register", Ok(_)) if self.phase == Phase::Live => Ok(Step::Nothing),
            ("module.register", Ok(result)) => {
                let result: RegisterResult = serde_json::from_value(result)
                    .map_err(|e| SessionError::Protocol(e.to_string()))?;
                if !result.rejected.is_empty() {
                    let items: Vec<String> = result
                        .rejected
                        .iter()
                        .map(|r| format!("{} ({})", r.item, r.error))
                        .collect();
                    self.say(format!(
                        "Foxglove: the hub refused to register {}",
                        items.join(", ")
                    ));
                }
                self.session.ready(&self.launch.instance)?;
                self.phase = Phase::Live;
                self.hub.live = true;
                // A change that came while registering.
                self.rehand()?;
                Ok(Step::Ready)
            }
            ("module.register", Err(e)) => Ok(Step::Refused(format!(
                "Foxglove: the hub refused the registration: {}",
                reason(&e)
            ))),
            ("ui.register", Ok(result)) => {
                if let Some(rejected) = result["rejected"].as_array().filter(|r| !r.is_empty()) {
                    self.say(format!("Foxglove: the hub refused panels: {rejected:?}"));
                }
                Ok(Step::Nothing)
            }
            ("ui.register", Err(e)) => {
                self.say(format!(
                    "Foxglove: the hub refused the panels: {}",
                    reason(&e)
                ));
                Ok(Step::Nothing)
            }
            ("lease.holders", Err(e)) => {
                // An older hub (before 1.21) lists only the callers it routes. Any other
                // refusal (rate limited, not ready) is retried with the next message.
                if e.code != code::METHOD_NOT_FOUND {
                    self.held_sent = None;
                }
                if !self.held_said {
                    self.held_said = true;
                    self.say(format!(
                        "Foxglove: the hub would not list the local wallpaper pause holders: {}",
                        reason(&e)
                    ));
                }
                Ok(Step::Nothing)
            }
            ("lease.end", Err(e)) => {
                // An older hub (no `lease.end`): its callers' leases stay with it; the local
                // ones ended already.
                self.say(format!(
                    "Foxglove: the hub would not end the wallpaper pauses: {}",
                    reason(&e)
                ));
                Ok(Step::Nothing)
            }
            ("facts.set", Err(e)) => {
                if e.code == code::DENIED {
                    // The grant went (or never was): stop, once. A later grant takes a restart.
                    self.publishing = false;
                }
                self.say(format!(
                    "Foxglove: the hub refused a keyboard fact: {}",
                    reason(&e)
                ));
                Ok(Step::Nothing)
            }
            _ => Ok(Step::Nothing),
        }
    }

    /// The local callers holding a Wallpaper Engine pause, by name, told to the hub as
    /// `lease.holders` (contract 1.21) so its fact, the page and the tray name them with the
    /// callers the hub routes. `owed` (contract 1.23, #1420) says a play failed and the
    /// wallpapers stay paused with nobody holding them, so the hub's tray keeps its Resume item
    /// (an older hub ignores it). Sent when the names or `owed` changed, once the hub has the
    /// module; the runner tells them again after each message, so a reconnect sends it once.
    /// Names are the callers' own words (cleaned, cut at 32): the hub vouches for none of them.
    pub fn sync_local_holders(&mut self, names: &[String], owed: bool) -> Result<(), SessionError> {
        let told = self
            .held_sent
            .as_ref()
            .is_some_and(|(n, o)| n.as_slice() == names && *o == owed);
        if !self.registered() || told {
            return Ok(());
        }
        self.session.request(
            "lease.holders",
            json!({ "family": WE_FAMILY, "names": names, "owed": owed }),
        )?;
        self.held_sent = Some((names.to_vec(), owed));
        Ok(())
    }

    /// Temperature's wish: read the sensors (the running scene's look reads and nothing holds
    /// it), or not. Subscribes and unsubscribes on a change, once each, and forgets the readings
    /// when it ends. Before the hub has the module nothing is sent; the runner tells the wish
    /// again after each message, so a reconnect subscribes once.
    pub fn sync_sensors(&mut self, want: bool) -> Result<(), SessionError> {
        if !self.registered() {
            return Ok(());
        }
        if want && !self.sensors.allowed() {
            if !self.sensors.said {
                self.sensors.said = true;
                self.log.push(format!(
                    "Foxglove: the hub has not granted {GRANT_SENSORS}; the Temperature effect \
                     has no readings"
                ));
            }
            return Ok(());
        }
        match self.sensors.sub.want(want) {
            Some(super::temperature_feed::Act::Subscribe) => {
                self.sensors.feed.clear();
                let pattern = super::temperature_feed::pattern(self.sensors.feed.group());
                // Subscribe first, list second: a change between the two is not lost.
                let id = self
                    .session
                    .request("facts.subscribe", json!({ "pattern": pattern }))?;
                self.sensors.sub.sent(id);
                self.sensors.list = Some(
                    self.session
                        .request("facts.list", json!({ "pattern": pattern }))?,
                );
            }
            Some(super::temperature_feed::Act::Unsubscribe(n)) => {
                self.session
                    .request("facts.unsubscribe", json!({ "subscription": n }))?;
                self.sensors.feed.clear();
                self.sensors.list = None;
            }
            None => {}
        }
        Ok(())
    }

    /// The look follows `group` (`temp_source`, a plain name: anything else is the default).
    /// Another group ends the subscription to the old one first; true once the link is free to
    /// subscribe to the new one (an answer still to come for the old one makes it wait for the
    /// next message, which the runner always sends after it).
    pub fn follow_source(&mut self, group: &str) -> Result<bool, SessionError> {
        let group = if super::temperature_feed::valid_source(group) {
            group
        } else {
            super::temperature::DEFAULT_SOURCE
        };
        if self.sensors.feed.group() == group {
            return Ok(true);
        }
        if !self.sensors.sub.idle() {
            self.sync_sensors(false)?;
        }
        if self.sensors.sub.idle() {
            self.sensors.feed.set_group(group);
            return Ok(true);
        }
        Ok(false)
    }

    /// Whether the subscription to the sensors is held or being made (tests).
    #[cfg(test)]
    fn sensors_listening(&self) -> bool {
        self.sensors.sub.listening()
    }

    /// What Temperature's reading is now, if it changed since this was last asked.
    pub fn take_sensor_status(&mut self) -> Option<super::temperature_feed::Status> {
        let now = self.sensors.feed.status();
        if self.sensors.sent == Some(now) {
            return None;
        }
        self.sensors.sent = Some(now);
        Some(now)
    }

    /// The facts the module holds now, sent when it is ready (and again after a reconnect).
    pub fn snapshot(&mut self, facts: Vec<(String, Fact)>) -> Result<(), SessionError> {
        for (key, value) in facts {
            self.set(&key, Some(&value))?;
        }
        Ok(())
    }

    /// One change of a fact (`None`: it is gone).
    pub fn change(&mut self, change: &Change) -> Result<(), SessionError> {
        self.set(&change.key, change.value.as_ref())
    }

    fn set(&mut self, key: &str, value: Option<&Fact>) -> Result<(), SessionError> {
        // Game mode changes how often the sensors sample; Temperature's line says so.
        if key == "keyboard.game_mode" {
            if let Some(Fact::Bool(on)) = value {
                self.sensors.feed.set_game(*on);
            }
        }
        // Only the pattern the module registered, whatever the caller hands it.
        if !self.live() || !key.starts_with("keyboard.") {
            return Ok(());
        }
        let value = match value {
            Some(v) => serde_json::to_value(to_wire(v))
                .map_err(|e| SessionError::Protocol(e.to_string()))?,
            None => Value::Null,
        };
        self.session
            .set_fact(json!({ "key": key, "value": value }))?;
        Ok(())
    }

    fn say(&mut self, text: String) {
        if !self.said {
            self.said = true;
            self.log.push(text);
        }
    }
}

fn reason(e: &RpcError) -> String {
    e.data
        .as_ref()
        .and_then(|d| d["reason"].as_str())
        .map_or_else(|| e.message.clone(), String::from)
}

fn to_wire(v: &Fact) -> foxglove_plugin::Fact {
    use base64::{engine::general_purpose::STANDARD, Engine};
    match v {
        Fact::Bool(b) => foxglove_plugin::Fact::Bool(*b),
        Fact::Int(i) => foxglove_plugin::Fact::Int(*i),
        Fact::Float(f) => foxglove_plugin::Fact::Float(*f),
        Fact::Text(t) => foxglove_plugin::Fact::Text(t.clone()),
        Fact::Bytes(b) => foxglove_plugin::Fact::Bytes {
            base64: STANDARD.encode(b),
        },
    }
}

// ---- the runner: a pipe, two threads and a bounded backoff ----

/// Starts the link when the app is the hub's module. Call once, after the devices are up.
pub fn start() {
    #[cfg(windows)]
    if let Some(launch) = LAUNCH.get() {
        let launch = launch.clone();
        super::services::spawn_named("hub-link", move || runner::run(launch));
    }
}

/// How long the hub has to answer `initialize` and `module.register` (L1 of the review).
#[cfg_attr(not(windows), allow(dead_code))]
const HANDSHAKE: std::time::Duration = std::time::Duration::from_secs(5);

/// Who the hub is, for a reconnect (M1 of the review): the process the launch named and the
/// full path of its image, recorded while that process was alive.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HubId {
    pub pid: u32,
    pub path: Option<std::path::PathBuf>,
}

/// What to do about a reconnect.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Pick {
    /// Open the pipe, requiring the server to be this process.
    Connect(u32),
    /// Nothing to connect to yet: try again within the grace period.
    Wait(String),
    /// A server that must not get the token.
    Refuse(String),
}

/// Chooses the server pid a reconnect may send the token to. While the original hub process is
/// alive it is the only one allowed (a different server on the pipe is refused by the pid check
/// in `connect_router`, never downgraded to a name check). Once it is gone, a new hub is taken
/// only if its image is exactly the recorded path, it runs as this user (the probe checks) at
/// Medium integrity or above, and it is no AppContainer.
#[cfg(windows)]
pub(super) fn pick(
    hub: &HubId,
    probe: impl FnOnce() -> foxglove_plugin::owner::Probe,
    image_of: impl Fn(u32) -> Option<std::path::PathBuf>,
    peer: impl Fn(u32) -> std::io::Result<hideout_acl::Peer>,
) -> Pick {
    use foxglove_plugin::owner::Probe;
    if let Some(image) = image_of(hub.pid) {
        if hub.path.as_ref().is_none_or(|p| same_path(p, &image)) {
            return Pick::Connect(hub.pid);
        }
    }
    let Some(path) = &hub.path else {
        return Pick::Wait("the hub is gone and its path was never known".into());
    };
    match probe() {
        Probe::Free => Pick::Wait("the hub's pipe is not there".into()),
        Probe::Foreign { why, .. } => {
            Pick::Refuse(format!("the pipe's server is not the hub: {why}"))
        }
        Probe::Verified { pid, image } => {
            if !same_path(path, &image) {
                return Pick::Refuse(format!(
                    "the pipe's server runs from a different folder or file than the hub's ({}, not {})",
                    image.file_name().unwrap_or_default().to_string_lossy(),
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            match peer(pid) {
                Ok(p) if p.app_container.is_none() && p.integrity >= hideout_acl::MEDIUM_RID => {
                    Pick::Connect(pid)
                }
                Ok(_) => Pick::Refuse(
                    "the pipe's server is below Medium integrity or in an AppContainer".into(),
                ),
                Err(e) => Pick::Refuse(format!("the pipe's server token is unreadable ({e})")),
            }
        }
    }
}

#[cfg(windows)]
fn same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// Whether a hub image is there. Only a definite "not found" counts as gone: access denied or any
/// other error answers present, so an unreadable image never restarts the module.
pub(super) fn image_present(p: &std::path::Path) -> bool {
    present_from(p.try_exists())
}

pub(super) fn present_from(r: std::io::Result<bool>) -> bool {
    r.unwrap_or(true)
}

/// What a module does at the end of the grace period (H5.5): restart standalone only when the
/// hub's recorded image no longer exists and this run has not restarted yet. No recorded image
/// (the hub's process could not be read) counts as "still there": the old exit stands.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn orphan_after_grace(
    hub: &HubId,
    exists: impl Fn(&std::path::Path) -> bool,
    already_restarted: bool,
) -> crate::foxglove::signin_handoff::Orphan {
    let present = hub.path.as_ref().is_none_or(|p| exists(p));
    crate::foxglove::signin_handoff::orphaned(true, present, already_restarted)
}

/// The grace period: it starts when the app starts and restarts only after a connection reached
/// `module.ready`, so a server that accepts and sends garbage cannot keep the app waiting.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct Grace {
    since: std::time::Instant,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Grace {
    pub fn new(now: std::time::Instant) -> Grace {
        Grace { since: now }
    }
    /// A connection reached ready and was then lost.
    pub fn lost_live(&mut self, now: std::time::Instant) {
        self.since = now;
    }
    pub fn expired(&self, now: std::time::Instant) -> bool {
        now.saturating_duration_since(self.since) >= GRACE
    }
}

/// Fact changes waiting for the link, by key: the latest value wins, so the queue is never
/// longer than the set of keys, whatever the hub does.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
pub(super) struct Pending {
    inner: std::sync::Mutex<(std::collections::BTreeMap<String, Option<Fact>>, bool)>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Pending {
    /// Records a change; true when the link needs waking (nothing was waiting).
    pub fn push(&self, c: Change) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.0.insert(c.key, c.value);
        !std::mem::replace(&mut g.1, true)
    }
    pub fn take(&self) -> Vec<Change> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.1 = false;
        std::mem::take(&mut g.0)
            .into_iter()
            .map(|(key, value)| Change { key, value })
            .collect()
    }
}

#[cfg(windows)]
mod runner {
    use std::io::{BufRead, BufReader, Read};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use foxglove_plugin::channel::{connect_router, ChannelConn};
    use foxglove_plugin::hideout::MAX_MESSAGE;
    use foxglove_plugin::owner::{self, Expect};

    use super::*;

    /// What the link thread waits on: the one place hub lines and fact changes meet.
    pub(super) enum Msg {
        /// A line from connection `.0`.
        Line(u64, String),
        /// Connection `.0` ended.
        Closed(u64),
        /// Changes are waiting in [`Pending`].
        Facts,
        /// A page's guard stopped or retried: the panels say so.
        Guard,
        /// The worker answered a routed call of connection `.0`.
        Reply(u64, super::Reply),
        /// A call worker of connection `.0` died: the connection ends.
        WorkerLost(u64),
        /// The scene's wish to read the sensors changed ([`temperature_feed::want`]).
        Sensors,
        /// The app says the lights changed, or a change to them ended (#1696).
        LightsChanged,
        /// The Lighting page's read of connection `.0` ended.
        LightsRead(u64),
    }

    /// Why a connection ended.
    pub(super) enum Ended {
        /// The pipe closed, broke or went quiet.
        Lost(String),
        Exit,
        Refused(String),
    }

    /// Reader threads running now (tests: none is left behind after a connection ends).
    pub(super) static READERS: AtomicUsize = AtomicUsize::new(0);

    /// Tests only: told each time a reader thread has gone, so a test waits on the event
    /// instead of racing `stop_reader`'s bound under load.
    #[cfg(test)]
    pub(super) static READER_GONE: (std::sync::Mutex<()>, std::sync::Condvar) =
        (std::sync::Mutex::new(()), std::sync::Condvar::new());

    /// Backoff between attempts: 0.5 s doubling to 8 s, within [`GRACE`] of the last time the
    /// hub was there.
    pub(super) fn delay(attempt: u32) -> Duration {
        Duration::from_millis(500u64 << attempt.min(4))
    }

    /// The facts whose change wakes the runner to tell the hub again (panels, holders, owed),
    /// with each watcher's thread name.
    pub(super) const GUARD_FACTS: [(&str, &str); 3] = [
        (
            crate::foxglove::wallpaper_sync::PAUSED_BY,
            "hub-link-wallpaper",
        ),
        (
            crate::foxglove::wallpaper_sync::LOCAL_HOLDERS,
            "hub-link-local-holders",
        ),
        (
            crate::foxglove::wallpaper_sync::PLAY_OWED,
            "hub-link-play-owed",
        ),
    ];

    pub fn run(launch: Launch) {
        let facts = crate::foxglove::devices::bus().facts().clone();
        let (tx, rx) = mpsc::channel::<Msg>();
        // Changes are forwarded for the life of the process, coalesced by key; while no hub is
        // connected they wait and are dropped on reconnect (the snapshot has the values).
        let pending = Arc::new(Pending::default());
        let changes = facts.subscribe(FACTS);
        let (ftx, fpending) = (tx.clone(), pending.clone());
        crate::foxglove::services::spawn_named("hub-link-facts", move || {
            for c in changes {
                if fpending.push(c) && ftx.send(Msg::Facts).is_err() {
                    break;
                }
            }
        });
        // The Wallpaper Engine section follows the pause's reasons (#1142), the local holders'
        // names (#1120 slice 1) and an owed resume (#1420): told by each fact's change, never
        // polled. The owed fact changes on its own (a play fails after the leases are gone).
        for (key, name) in GUARD_FACTS {
            let changes = facts.subscribe(key);
            let wtx = tx.clone();
            crate::foxglove::services::spawn_named(name, move || {
                for _ in changes {
                    if wtx.send(Msg::Guard).is_err() {
                        break;
                    }
                }
            });
        }
        // The Wallpaper Engine allow list follows its switches and sockets: told, never polled.
        let atx = tx.clone();
        crate::foxglove::we_panel::on_change(move || {
            let _ = atx.send(Msg::Guard);
        });
        // The panels follow the page guard (P8): told by its change, never polled.
        let gtx = tx.clone();
        crate::foxglove::hub_panels::on_guard_change(move || {
            let _ = gtx.send(Msg::Guard);
        });
        // The sensors subscription follows the scene's wish: told by its change, never polled.
        let stx = tx.clone();
        crate::foxglove::temperature_feed::on_want_change(move || {
            let _ = stx.send(Msg::Sensors);
        });
        let ltx = tx.clone();
        let _lights = crate::foxglove::keyboard_settings::on_lights_changed(move || {
            let _ = ltx.send(Msg::LightsChanged);
        });
        // Recorded while the hub's process is alive: a restarted hub must run this exact image.
        let mut hub = HubId {
            pid: launch.hub_pid,
            path: owner::image_of(launch.hub_pid),
        };
        let mut generation = 0u64;
        let mut grace = Grace::new(Instant::now());
        let mut attempt = 0u32;
        loop {
            generation += 1;
            let picked = pick(
                &hub,
                || owner::probe(&launch.pipe, Expect::HIDEOUT, owner::TIMEOUT),
                owner::image_of,
                hideout_acl::peer,
            );
            let ended = match picked {
                Pick::Connect(pid) => match connect_router(&launch.pipe, pid) {
                    Ok(conn) => {
                        let (ended, live) =
                            serve(&launch, conn, generation, &tx, &rx, &pending, &facts);
                        if live {
                            hub.pid = pid;
                            grace.lost_live(Instant::now());
                            attempt = 0;
                        }
                        ended
                    }
                    Err(e) => Ended::Lost(e.to_string()),
                },
                Pick::Wait(why) | Pick::Refuse(why) => Ended::Lost(why),
            };
            match ended {
                Ended::Exit => finish("the hub asked the module to exit", 0),
                Ended::Refused(why) => {
                    crate::foxglove::app_log::early(&why);
                    finish("the hub refused the module", 1)
                }
                Ended::Lost(why) => {
                    if grace.expired(Instant::now()) {
                        crate::foxglove::app_log::early(&format!(
                            "Foxglove: no hub for {} s ({why}); handing everything back and exiting",
                            GRACE.as_secs()
                        ));
                        // H5.5: the hub's exe is gone for good (uninstalled, replaced): nothing
                        // will bring the hub back, so the keyboard app starts itself once as a
                        // standalone tray app instead of leaving no keyboard app at all.
                        let already = RESTARTED.load(Ordering::SeqCst);
                        let gone = |h: &HubId| {
                            orphan_after_grace(h, image_present, already)
                                == crate::foxglove::signin_handoff::Orphan::RestartStandalone
                        };
                        // Checked twice, a moment apart: a hub that is mid-update has no exe
                        // for an instant.
                        if gone(&hub) && {
                            std::thread::sleep(Duration::from_secs(2));
                            gone(&hub)
                        } {
                            RESTARTED.store(true, Ordering::SeqCst);
                            restart_standalone();
                        }
                        finish("the hub is gone", 0);
                    }
                    crate::foxglove::app_log::line(&format!(
                        "Foxglove: not connected to the hub ({why}); trying again"
                    ));
                    std::thread::sleep(delay(attempt));
                    attempt += 1;
                }
            }
        }
    }

    /// Makes `off` the set of handed-off features. True when a feature that was stopped is
    /// wanted back: it cannot start again inside this process, so the module ends with a
    /// planned exit (contract section 7.7) and the hub starts it again, with the feature.
    fn apply_handoff(off: &[&'static str]) -> bool {
        let done = crate::foxglove::features::apply(off);
        for f in &done.off {
            crate::foxglove::app_log::line(&format!("Foxglove: {f} is handed to another module"));
        }
        if done.restart {
            crate::foxglove::app_log::early(
                "Foxglove: the module that took a feature over is gone; restarting to bring it back",
            );
            planned_exit("a handed-off feature is wanted back");
        }
        false
    }

    /// The once-per-run marker of the orphan restart (H5.5).
    static RESTARTED: AtomicBool = AtomicBool::new(false);

    /// Hands everything back, lets go of the single-instance guard, starts this exe again as
    /// `--tray` (no `--module`, no hub values: a standalone app) and ends this process. If the
    /// start fails the process still ends as it always did when the hub was gone.
    fn restart_standalone() {
        crate::foxglove::quit::hand_back("the hub's exe is gone; restarting standalone");
        let spawned = std::env::current_exe().and_then(|exe| {
            crate::foxglove::single_instance::release();
            let null = std::process::Stdio::null;
            std::process::Command::new(exe)
                .arg(crate::foxglove::settings_open::TRAY_ARG)
                .stdin(null())
                .stdout(null())
                .stderr(null())
                .spawn()
        });
        match spawned {
            Ok(_) => {
                crate::foxglove::app_log::early(
                    "Foxglove: the hub's exe is gone for good; started again standalone in the tray",
                );
                std::process::exit(0);
            }
            Err(e) => {
                // Everything is already handed back: end as the old exit did, without a
                // second hand-back.
                crate::foxglove::app_log::early(&format!(
                    "Foxglove: the hub's exe is gone and a standalone start failed ({e}); exiting"
                ));
                std::process::exit(0);
            }
        }
    }

    /// Hands the app's devices back and ends the process, as the tray's Quit does.
    fn finish(why: &str, code: i32) -> ! {
        crate::foxglove::quit::hand_back(why);
        std::process::exit(code)
    }

    /// Ends the reader: cancels its blocked read until it has gone, so no thread or handle
    /// outlives the connection (bounded: 40 tries of 50 ms).
    fn stop_reader(conn: &ChannelConn, done: &Receiver<()>, stop: &AtomicBool) {
        // A hub that floods lines can have the reader between two reads when a cancel lands,
        // which then cancels nothing: the flag ends it at the next line instead.
        stop.store(true, Ordering::SeqCst);
        for _ in 0..40 {
            conn.cancel();
            match done.recv_timeout(Duration::from_millis(50)) {
                Err(RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
    }

    /// One connection. The flag says whether it reached ready.
    pub(super) fn serve(
        launch: &Launch,
        conn: ChannelConn,
        generation: u64,
        tx: &Sender<Msg>,
        rx: &Receiver<Msg>,
        pending: &Pending,
        facts: &foxglove_devices::facts::Facts,
    ) -> (Ended, bool) {
        // Changes and lines from before are stale: the snapshot says it all.
        for _ in rx.try_iter() {}
        pending.take();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let reader = conn.clone();
        let canceller = conn.clone();
        let ltx = tx.clone();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let reader_stop = stop.clone();
        READERS.fetch_add(1, Ordering::SeqCst);
        crate::foxglove::services::spawn_named("hub-link-read", move || {
            let _done = done_tx;
            let mut reader = BufReader::new(reader);
            loop {
                let mut line = String::new();
                if reader_stop.load(Ordering::SeqCst) {
                    break;
                }
                match (&mut reader)
                    .take(MAX_MESSAGE as u64 + 2)
                    .read_line(&mut line)
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) if !line.ends_with('\n') => break, // over the wire limit: end it
                    Ok(_) => {
                        if ltx.send(Msg::Line(generation, line)).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = ltx.send(Msg::Closed(generation));
            READERS.fetch_sub(1, Ordering::SeqCst);
            #[cfg(test)]
            {
                let _held = READER_GONE.0.lock();
                READER_GONE.1.notify_all();
            }
        });
        let (ended, live) = converse(launch, conn, generation, tx, rx, pending, facts);
        // The link is gone: no reading survives it (a reconnect reads again).
        crate::foxglove::temperature_feed::publish(
            crate::foxglove::temperature_feed::Status::HubLost,
        );
        stop_reader(&canceller, &done_rx, &stop);
        (ended, live)
    }

    fn converse(
        launch: &Launch,
        conn: ChannelConn,
        generation: u64,
        tx: &Sender<Msg>,
        rx: &Receiver<Msg>,
        pending: &Pending,
        facts: &foxglove_devices::facts::Facts,
    ) -> (Ended, bool) {
        let devices: Arc<dyn foxglove_plugin_host::Devices> =
            Arc::new(crate::foxglove::api::AppDevices);
        let hub_pid = launch.hub_pid;
        let read_tx = tx.clone();
        let mut link = Link::new(conn, launch.clone())
            .with_devices(devices.clone())
            .with_signin(Box::new(move |on| {
                crate::foxglove::signin_flag::on_fact(on, owner::image_of(hub_pid));
            }))
            .with_lights_wake(Arc::new(move || {
                let _ = read_tx.send(Msg::LightsRead(generation));
            }));
        // Routed calls run on one worker of this connection (it ends when the link drops and
        // closes the queue), never on the link thread.
        let queue = link.with_worker();
        for _ in 0..CALL_WORKERS {
            let (queue, devices, wtx) = (queue.clone(), devices.clone(), tx.clone());
            crate::foxglove::services::spawn_named("hub-link-calls", move || {
                // However the worker ends (a panic outside the handler included) the queue
                // closes and the link thread is told, so the connection ends and is rebuilt
                // rather than silently losing its workers.
                let (rtx, ltx) = (wtx.clone(), wtx);
                run_worker(
                    &queue,
                    devices.as_ref(),
                    |r| {
                        let _ = rtx.send(Msg::Reply(generation, r));
                    },
                    || {
                        let _ = ltx.send(Msg::WorkerLost(generation));
                    },
                );
            });
        }
        let mut live = false;
        let lost = |e: SessionError, live| (Ended::Lost(e.to_string()), live);
        if let Err(e) = link.start() {
            return lost(e, live);
        }
        let started = Instant::now();
        loop {
            // Until the hub has the module it has HANDSHAKE to answer; after that, no clock.
            let msg = if link.registered() {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(HANDSHAKE.saturating_sub(started.elapsed()))
            };
            let msg = match msg {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    return (
                        Ended::Lost("the hub did not answer the handshake in time".into()),
                        live,
                    )
                }
                Err(_) => return (Ended::Lost("the link's queue closed".into()), live),
            };
            let step = match msg {
                Msg::Line(g, line) if g == generation => match link.line(&line) {
                    Ok(step) => step,
                    Err(e) => return lost(e, live),
                },
                Msg::Closed(g) if g == generation => {
                    return (Ended::Lost("the hub closed the pipe".into()), live)
                }
                Msg::Reply(g, reply) if g == generation => match link.respond(reply) {
                    Ok(()) => Step::Nothing,
                    Err(e) => return lost(e, live),
                },
                Msg::WorkerLost(g) if g == generation => {
                    return (Ended::Lost("a call worker died".into()), live)
                }
                Msg::Facts => {
                    for change in pending.take() {
                        if let Err(e) = link.change(&change) {
                            return lost(e, live);
                        }
                    }
                    if let Err(e) = link.refresh_panels(
                        &facts.list(FACTS),
                        crate::foxglove::hub_panels::Stopped::now(),
                    ) {
                        return lost(e, live);
                    }
                    Step::Nothing
                }
                Msg::Guard => {
                    if let Err(e) = link.refresh_panels(
                        &facts.list(FACTS),
                        crate::foxglove::hub_panels::Stopped::now(),
                    ) {
                        return lost(e, live);
                    }
                    Step::Nothing
                }
                Msg::LightsChanged => {
                    link.lights_changed();
                    Step::Nothing
                }
                Msg::LightsRead(g) if g == generation => {
                    link.lights_read();
                    Step::Nothing
                }
                _ => Step::Nothing, // a line of an older connection
            };
            // A line or a read changed a page (#1142, #1696): drawn again after any answer.
            if link.take_panels_stale() {
                if let Err(e) = link.refresh_panels(
                    &facts.list(FACTS),
                    crate::foxglove::hub_panels::Stopped::now(),
                ) {
                    return lost(e, live);
                }
            }
            // Temperature's wish and the reading, after every message: subscribes or ends the
            // subscription on a change of the wish, and publishes the reading when it changed.
            let group = crate::foxglove::temperature_feed::source();
            let free = match link.follow_source(&group) {
                Ok(free) => free,
                Err(e) => return lost(e, live),
            };
            if let Err(e) = link.sync_sensors(crate::foxglove::temperature_feed::wanted() && free) {
                return lost(e, live);
            }
            if let Err(e) = link.sync_local_holders(
                &crate::foxglove::wallpaper_sync::local_holders_now(),
                crate::foxglove::wallpaper_sync::owed_shown_now(),
            ) {
                return lost(e, live);
            }
            if let Some(end) = link.take_note_deadline() {
                // One wake-up when the after-line runs out; it ends with the send.
                let wtx = tx.clone();
                crate::foxglove::services::spawn_named("hub-link-after-line", move || {
                    std::thread::sleep(end.saturating_duration_since(Instant::now()));
                    let _ = wtx.send(Msg::Guard);
                });
            }
            if let Some(status) = link.take_sensor_status() {
                crate::foxglove::temperature_feed::publish(status);
            }
            for l in link.take_log() {
                crate::foxglove::app_log::line(&l);
            }
            match step {
                Step::Nothing => {}
                Step::Exit => return (Ended::Exit, live),
                Step::Refused(why) => return (Ended::Refused(why), live),
                Step::Handoff => {
                    if apply_handoff(link.off()) {
                        return (Ended::Exit, live);
                    }
                }
                Step::Ready => {
                    live = true;
                    if apply_handoff(link.off()) {
                        return (Ended::Exit, live);
                    }
                    crate::foxglove::app_log::line("Foxglove: registered with the hub as a module");
                    let all = facts.list(FACTS);
                    if let Err(e) = link.snapshot(all.clone()) {
                        return lost(e, live);
                    }
                    if let Err(e) =
                        link.refresh_panels(&all, crate::foxglove::hub_panels::Stopped::now())
                    {
                        return lost(e, live);
                    }
                }
            }
        }
    }
}
