// SPDX-License-Identifier: MIT
//! The panels the hub holds (§5): registration, patches, facts for bindings, and input out as
//! `ui.event`. Window-free: the renderer draws from it and reports input back.

use crate::assets::Assets;
use crate::secret::{secret_ids, SecretText, Typed};
use crate::tree;
use crate::view::ViewState;
use foxglove_plugin::wipe::WipeString;
use hideout_contract::capability::SecretsAccess;
use hideout_contract::error::{Error, ErrorId};
use hideout_contract::messages::{
    ActivityKind, Badge, PatchOp, UiActivity, UiBadge, UiEvent, UiPatch, UiVisibility, Visibility,
};
use hideout_contract::module::{clean_line, Module, Slot};
use hideout_contract::panel::{
    self, Limits, Node, Panel, Register, Rejected, LIMITS, MAX_SECRET_SUBMIT_BYTES,
    PICK_TITLE_CHARS,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

mod children;
pub use children::{
    ChildActionCall, ChildCall, ChildError, ChildPage, ChildPhase, ChildTab, CHILD_ACT_FAILED,
    CHILD_GONE, CHILD_GONE_TITLE, CHILD_NO_ANSWER, CHILD_OPENING, CHILD_STARTING, CHILD_UNREADABLE,
};

/// Patches applied per panel at most this often (~20 a second, §5.3); the rest are coalesced.
pub const PATCH_INTERVAL: Duration = Duration::from_millis(50);
/// Patches a panel may hold back while it waits for its next slot. Past this the oldest go: a
/// module that floods is only coalesced harder, it is never answered with an error.
pub const MAX_QUEUED_PATCHES: usize = 256;
/// What a refused over-long secret says under the panel. The text is not echoed.
pub const SECRET_TOO_LONG: &str = "That is too long to be a key or a password. Nothing was sent. Copy only the key or the password, then paste it again.";
/// `ui.event` calls in flight at once; past this new input is dropped (with a log line).
pub const MAX_PENDING_EVENTS: usize = 1024;

/// What drawing one panel borrows from the host: the panel, its view state, the facts, the
/// assets and the bound keys.
pub(crate) type Parts<'a> = (
    &'a mut HostedPanel,
    &'a mut ViewState,
    &'a HashMap<String, Value>,
    &'a Assets,
    &'a HashMap<(String, String), String>,
    &'a crate::streams::Streams,
    &'a mut SecretText,
);

/// A panel's name in the hub: its module and its id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PanelKey {
    pub module: String,
    pub panel: String,
}

impl PanelKey {
    pub fn new(module: impl Into<String>, panel: impl Into<String>) -> Self {
        Self {
            module: module.into(),
            panel: panel.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelState {
    Live,
    /// The module went away: the panel greys with its state ("restarting", "stopped",
    /// "crash-looped") and is not removed (§5.6, §7.8).
    Greyed(String),
    /// The module's last `ui.register` rejected this panel, with this error id (§5.5).
    Rejected(String),
    /// Drawing it panicked; greyed until the module registers again (§5.5).
    Broken,
    /// Started quarantined after repeated hub restarts on this module's panel (§5.5).
    Quarantined,
    /// The hub's own page for an app that has not registered one (spec v1.30, §2.4): `line` says
    /// why nothing is drawn yet, and the tree is the app's launch buttons. Drawn from facts
    /// only; the app is sent nothing.
    Cold {
        line: String,
    },
}

/// The cold page's lines (spec v1.30, §2.4), as (before the name, after it). The name is the
/// manifest's, cut so the line stays within [`COLD_LINE_MAX`] bytes. No ids, no hashes, nothing
/// a person can't act on.
pub const COLD_IDLE: (&str, &str) = ("", " isn't running yet.");
pub const COLD_STARTING: (&str, &str) = ("Starting ", "\u{2026}");
pub const COLD_OFF: (&str, &str) = ("", " is off. Turn it on in the Apps page.");
pub const COLD_NEEDS_OK: (&str, &str) = ("", " needs your OK. Review it in the Apps page.");
pub const COLD_FAILED: (&str, &str) = ("", " couldn't start. Try again in the Apps page.");
pub const COLD_CRASHED: (&str, &str) = ("", " stopped after 5 crashes. See the Apps page.");
pub const COLD_RESTARTING: (&str, &str) = ("", " is restarting.");
pub const COLD_REVOKED: &str = "This version was withdrawn. Update the app.";
pub const COLD_NEEDS_HUB: (&str, &str) = ("", " needs a newer Hideout. Update Hideout.");
pub const COLD_WAITING: (&str, &str) = ("", " is waiting for another app.");
/// The result line after a start the hub made.
pub const COLD_STARTED: &str = "Started in the background.";
/// The most bytes in a cold line.
pub const COLD_LINE_MAX: usize = 64;
/// The most characters of an app's name in a cold line or button.
const COLD_NAME_CHARS: usize = 20;
/// The most characters of a launch label drawn on a cold button.
const COLD_LABEL_CHARS: usize = 32;

/// `pre` + the name + `post`, the name cut with an ellipsis until the line is at most
/// [`COLD_LINE_MAX`] bytes.
fn cold_fit((pre, post): (&str, &str), name: &str) -> String {
    let mut keep = COLD_NAME_CHARS;
    loop {
        let name = crate::render::ellipsize(name, keep);
        // A name already cut with an ellipsis stands in for the line's own: one shows.
        let post = if name.ends_with('\u{2026}') {
            post.strip_prefix('\u{2026}').unwrap_or(post)
        } else {
            post
        };
        let line = format!("{pre}{name}{post}");
        if line.len() <= COLD_LINE_MAX || keep <= 1 {
            return line;
        }
        keep -= 1;
    }
}

/// The cold page's line and whether its buttons are disabled, for the module's state (§7.8)
/// and `failed` facts. `None` for a quarantined module (the existing banner speaks). `safe`:
/// safe mode holds the app (`module.<id>.held`, #1517), so nothing may start it, and the
/// shell's own line says why. A state whose card has its own button (the stopped, crashed,
/// restarting, couldn't-start and updating cards) greys these too: one way to start at a time.
fn cold_words(
    state: Option<&str>,
    failed: Option<&str>,
    name: &str,
    safe: bool,
) -> Option<(String, bool)> {
    let (line, off) = match state {
        Some("quarantined") => return None,
        // `running` with no page yet: the app is up and its page is coming. An update state
        // is not starting: the app is not running, the idle line fits.
        Some("starting" | "running") => (cold_fit(COLD_STARTING, name), false),
        Some("off" | "stopped") => (cold_fit(COLD_OFF, name), true),
        Some("install-failed") if failed == Some("ok") => (cold_fit(COLD_NEEDS_OK, name), true),
        Some("install-failed") => (cold_fit(COLD_FAILED, name), true),
        Some("crash-stopped" | "crash-looped") => (cold_fit(COLD_CRASHED, name), true),
        Some("restarting") => (cold_fit(COLD_RESTARTING, name), true),
        Some("revoked") => (COLD_REVOKED.to_string(), true),
        Some("needs-hub") => (cold_fit(COLD_NEEDS_HUB, name), true),
        Some("waiting") => (cold_fit(COLD_WAITING, name), false),
        Some("updating") => (cold_fit(COLD_IDLE, name), true),
        _ => (cold_fit(COLD_IDLE, name), false),
    };
    Some((line, off || safe))
}

/// The words a person reads for a module state id (section 7.8). Unknown ids read "Not running".
pub fn state_words(state: &str) -> &'static str {
    match state {
        "starting" => "Starting",
        "updating" => "Updating",
        // The old version keeps running: the row's and the page's words (hideout-supervisor).
        "update-busy" => "Update ready",
        "update-waiting" => "Update waiting for you",
        "restarting" => "Restarting",
        "crash-stopped" | "crash-looped" => "Stopped after 5 crashes",
        "waiting" => "Waiting for another app",
        "needs-hub" => "Needs a newer Hideout",
        "install-failed" => "Couldn't install or update",
        "revoked" => "Withdrawn",
        "off" => "Off",
        // Not a state id: what an app that is off greys as while its Off isn't saved (#1553),
        // hideout-supervisor's words.
        "stopped" => "Stopped, Off not saved",
        _ => "Not running",
    }
}

impl PanelState {
    /// The line a person reads above a panel that is not live, in plain words. No ids.
    pub fn banner(&self, module_name: &str) -> Option<String> {
        match self {
            PanelState::Live => None,
            PanelState::Greyed(state) => Some(format!("{module_name}: {}.", state_words(state))),
            PanelState::Cold { line } => Some(line.clone()),
            PanelState::Rejected(_) | PanelState::Broken | PanelState::Quarantined => {
                Some(format!("{module_name}'s page couldn't be shown."))
            }
        }
    }

    /// The technical detail for a tooltip or "Copy diagnostics": the state or error id.
    pub fn details(&self) -> Option<String> {
        match self {
            PanelState::Live => None,
            PanelState::Greyed(state) => Some(format!("State: {state}")),
            PanelState::Cold { .. } => None,
            PanelState::Rejected(id) => Some(format!("Error: {id}")),
            PanelState::Broken => Some("Drawing it failed".into()),
            PanelState::Quarantined => Some("Quarantined after repeated hub restarts".into()),
        }
    }
}

#[derive(Debug)]
pub struct HostedPanel {
    pub key: PanelKey,
    /// The module's name for people ("Art"), for "<Module>'s page couldn't be shown".
    pub module_name: String,
    pub instance: String,
    pub slot: Slot,
    pub title: String,
    pub icon: String,
    pub tree: Node,
    pub state: PanelState,
    /// The reason of the last refused `ui.event`, shown until the next input (§5.3).
    pub notice: Option<String>,
    /// The tab badge the module set with `ui.badge` (5.9); `none` until it does.
    pub badge: Badge,
    /// The count with `Badge::Count` (at least 1), else `None`.
    pub badge_count: Option<u32>,
    /// The hub made this panel from the manifest: the app has not registered it (v1.30). It is
    /// `Cold`, or `Quarantined` while the module is.
    pub cold: bool,
    /// A cold page's plain result line ("Started in the background."), until the next press or
    /// the state line changes. A refusal is the `notice`.
    pub cold_note: Option<String>,
    /// Set for a child page (§5.10, v1.33): the hub opened it under a page panel.
    pub child: Option<ChildPage>,
    gate: PatchGate,
}

impl HostedPanel {
    pub fn live(&self) -> bool {
        self.state == PanelState::Live
    }
}

/// The least time between two `ui.activity` for one field (§5.2, v1.46).
pub const ACTIVITY_EVERY: Duration = Duration::from_secs(5);

/// How many fields' last `ui.activity` time the host keeps before it drops the old ones.
const MAX_ACTIVITY_STAMPS: usize = 256;

/// Coalesces patches to one application per [`PATCH_INTERVAL`] (§5.3).
#[derive(Debug, Default)]
struct PatchGate {
    last: Option<Instant>,
    queued: VecDeque<Vec<PatchOp>>,
}

impl PatchGate {
    fn due(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|l| now.duration_since(l) >= PATCH_INTERVAL)
    }

    fn next(&self) -> Option<Instant> {
        if self.queued.is_empty() {
            None
        } else {
            Some(self.last.map_or_else(Instant::now, |l| l + PATCH_INTERVAL))
        }
    }
}

/// One `ui.event` for the owning module (§5.3, §8.8). `seq` comes back with its result.
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing {
    pub seq: u64,
    pub module: String,
    pub event: UiEvent,
}

/// Input the renderer saw, before the host turns it into a `ui.event`.
#[derive(Clone, PartialEq)]
pub struct Interaction {
    pub key: PanelKey,
    pub node: String,
    pub kind: String,
    pub value: Value,
    /// The value drawn at once while the module decides (toggle, slider, choice, colour).
    pub optimistic: bool,
}

/// A `submit` value is what a person typed, perhaps a key, and a `picked` one (v1.34) a path on
/// their disk: never printed.
impl std::fmt::Debug for Interaction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hidden = Value::from("<not shown>");
        let value = if matches!(self.kind.as_str(), "submit" | "picked") {
            &hidden
        } else {
            &self.value
        };
        f.debug_struct("Interaction")
            .field("key", &self.key)
            .field("node", &self.node)
            .field("kind", &self.kind)
            .field("value", value)
            .field("optimistic", &self.optimistic)
            .finish()
    }
}

#[derive(Debug)]
struct Pending {
    key: PanelKey,
    node: String,
    /// The optimistic value; `Null` otherwise, so what was typed isn't kept for the answer.
    value: Value,
    optimistic: bool,
}

/// Wipes the text of a `submit` the host is dropping.
fn wipe_submit(kind: &str, value: &mut Value) {
    if kind == "submit" {
        foxglove_plugin::wipe::wipe_value(value);
    }
}

/// Whether `node` is a field the hub draws a send button for (v1.32).
pub(crate) fn has_send(node: &Node) -> bool {
    node.kind == "text_input" && send_words(&node.props).is_some()
}

/// The words of a field's send button: `send` (v1.32; on a one-line field since v1.35).
pub(crate) fn send_words(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("send")
        .and_then(Value::as_str)
        .filter(|w| !w.trim().is_empty())
}

/// What a field with `send` held, kept until the app answers its `submit`, so that a refusal
/// gives it back (v1.32). Its `Debug` doesn't show the text.
struct Draft {
    key: PanelKey,
    instance: String,
    node: String,
    text: String,
    /// The field has one line: refused text joins newer text with a space.
    one_line: bool,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("key", &self.key)
            .field("node", &self.node)
            .finish_non_exhaustive()
    }
}

/// Every panel in the hub, with its view state and the facts and assets it draws from.
#[derive(Debug)]
pub struct PanelHost {
    panels: Vec<HostedPanel>,
    views: HashMap<PanelKey, ViewState>,
    /// What is typed in `secret` fields (§5.2, v1.31).
    secrets_typed: SecretText,
    facts: HashMap<String, Value>,
    pub assets: Assets,
    limits: Limits,
    outbox: Vec<Outgoing>,
    pending: HashMap<u64, Pending>,
    /// The newest event per node: an older answer must not undo a newer optimistic value.
    latest: HashMap<(PanelKey, String), u64>,
    /// By event `seq`: what each unanswered send took out of its field (v1.32).
    drafts: HashMap<u64, Draft>,
    next_seq: u64,
    quarantined: HashSet<String>,
    /// Quarantined since the last [`PanelHost::take_quarantined`].
    quarantined_out: Vec<String>,
    pub(crate) breadcrumb: Option<PanelKey>,
    /// The last `ui.visibility` queued per page panel (sent on change only, 5.9).
    sent_visibility: HashMap<PanelKey, Visibility>,
    closed: HashSet<PanelKey>,
    visibility_out: Vec<(String, UiVisibility)>,
    /// When each `activity` field last had a `ui.activity` sent (v1.46): a timestamp compare on the
    /// event, never a timer.
    activity_sent: HashMap<(PanelKey, String), Instant>,
    activity_out: Vec<(String, UiActivity)>,
    /// The page panels on screen, from the last [`PanelHost::set_visible`].
    shown: Vec<PanelKey>,
    /// [`PanelHost::set_visible`] was called, so `shown` says what is on screen.
    told_visibility: bool,
    /// The tray panel is open: its tiles are `visible` (5.9, v1.4).
    tray_open: bool,
    /// Tiles the user hid (Edit tiles): `hidden` even while the tray panel is open.
    hidden_tiles: HashSet<PanelKey>,
    /// What each module's manifest declares (§4.7): panels with `when`, actions, settings.
    manifests: BTreeMap<String, Module>,
    /// Bound keys by (module, action), as people read them ("F13").
    keys: HashMap<(String, String), String>,
    /// The Keys row waiting for a key press (Set key or Change, #991).
    capturing: Option<(String, String)>,
    /// A Keys row's line from the capture: why a key wasn't bound.
    key_notes: HashMap<(String, String), String>,
    /// A Keys row's line from the hotkeys: another app holds its key.
    key_conflicts: HashMap<(String, String), String>,
    /// Where the waiting row was drawn (its window and rect), for a click outside it.
    capture_row: Option<(egui::ViewportId, egui::Rect)>,
    /// The waiting row was drawn since the last [`PanelHost::capture_frame_end`].
    capture_drawn: bool,
    /// The Keys row whose first button (Change or Set key) takes the focus at its next draw.
    key_focus: Option<(String, String)>,
    /// The user bound or removed a key since the last [`PanelHost::take_keys_changed`].
    keys_changed: bool,
    /// When each module's panels last went from live to greyed ("Last seen", §7.8).
    gone_at: HashMap<String, Instant>,
    /// When the current `module.<id>.restart` fact arrived (the restart countdown, §7.8).
    restart_since: HashMap<String, Instant>,
    /// Settings values per module for the generated form (§4.7), from `settings.get`.
    settings: HashMap<String, Map<String, Value>>,
    settings_asked: HashSet<String>,
    /// The reason of the last refused setting, per module, shown under the form.
    pub settings_notice: HashMap<String, String>,
    hub_calls: Vec<HubCall>,
    /// Which secrets each module has saved, once asked.
    secrets_saved: HashMap<String, BTreeSet<String>>,
    /// Why a module's saved secrets can't be told, shown above its secret rows.
    secrets_unread: HashMap<String, String>,
    /// The secrets of each module with an earlier saved value the app doesn't use.
    secrets_before: HashMap<String, BTreeSet<String>>,
    /// The modules the hub said are not served their saved secrets, and why.
    secrets_withheld: HashMap<String, SecretsAccess>,
    /// The system file picker, when the hub has one.
    pub picker: Option<Picker>,
    /// The system folder picker, when the hub has one, for a `pick` button (v1.34): given the
    /// button's `pick_title`, the chosen folder.
    pub folder_picker: Option<Picker>,
    /// The live streams of the page panels (§5.4, H2.9).
    pub streams: crate::streams::Streams,
    /// Modules removed since the hub last asked, with their names (#1012.4).
    removed_out: Vec<(String, String)>,
    /// Modules a page of which came on screen since the hub last asked: the `open` activation
    /// event (§4.6, v1.10), registered panels or not (a cold module's tab).
    opened_out: Vec<String>,
    /// Modules that have registered a panel since the hub started: their cold page is gone for
    /// good, whatever the app does next (v1.30).
    registered: HashSet<String>,
    /// The lists under page panels and the child pages' calls (§5.10, v1.33).
    children: children::Children,
}

/// A call the hub makes to a module for its own UI (not a `ui.event`).
#[derive(Clone, Debug, PartialEq)]
pub enum HubCall {
    /// A button with `action`, or a bound key: `action.invoke {action, source}` (§8.8).
    Invoke { module: String, action: String },
    /// The settings form needs the values: `settings.get`.
    SettingsGet { module: String },
    /// The user changed one setting: `settings.set {name, value}`.
    SettingsSet {
        module: String,
        name: String,
        value: Value,
    },
    /// Which of the module's `[[secrets]]` have a value saved (never the values).
    SecretsStatus { module: String },
    /// The user pressed a `launch` button on the module's page (v1.29): the hub checks and
    /// starts the declared program, then tells the module with a `ui.event` for `panel`/`node`.
    /// Only a drawn press makes one: never a method, a key, a tray press or a timer.
    Launch {
        module: String,
        launch: String,
        panel: String,
        node: String,
        /// The press was on the hub-made page: the app drew no such button, so it is told
        /// nothing of the outcome (spec v1.30, §2.4).
        cold: bool,
    },
    /// The user typed a secret: the hub stores it for the module (`None` clears it).
    SetSecret {
        module: String,
        name: String,
        value: Option<WipeString>,
    },
}

impl HubCall {
    /// The module the call is for.
    pub fn module(&self) -> &str {
        match self {
            HubCall::Invoke { module, .. }
            | HubCall::SettingsGet { module }
            | HubCall::SettingsSet { module, .. }
            | HubCall::SecretsStatus { module }
            | HubCall::Launch { module, .. }
            | HubCall::SetSecret { module, .. } => module,
        }
    }
}

/// Opens the system file picker for a `kind = "file"` setting (v1.4): given the manifest's
/// `filter`, the chosen path, or `None` when the user cancelled. The shell installs the
/// Windows one; tests install a fake, and with none the button is not drawn.
pub type FilePicker = Box<dyn FnMut(Option<&str>) -> Option<String>>;

/// [`FilePicker`] in the host (it has no `Debug`).
pub struct Picker(pub FilePicker);

impl std::fmt::Debug for Picker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Picker")
    }
}

/// A `when` clause (§4.6, grammar v1): one fact name, optionally prefixed by `!`; true when the
/// fact is set and is not `false`, `null`, `0` or `""`. No clause is true.
pub fn when_true(when: Option<&str>, facts: &HashMap<String, Value>) -> bool {
    let Some(w) = when.map(str::trim).filter(|w| !w.is_empty()) else {
        return true;
    };
    let (neg, name) = match w.strip_prefix('!') {
        Some(n) => (true, n.trim()),
        None => (false, w),
    };
    let set = match facts.get(name) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    };
    set != neg
}

/// The restart countdown of a restarting module (§7.8): seconds left, which crash of how many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Restart {
    pub in_s: u64,
    pub crash: u64,
    pub of: u64,
}

impl Default for PanelHost {
    fn default() -> Self {
        Self::new(LIMITS)
    }
}

impl PanelHost {
    pub fn new(limits: Limits) -> Self {
        Self {
            panels: Vec::new(),
            views: HashMap::new(),
            facts: HashMap::new(),
            assets: Assets::default(),
            limits,
            outbox: Vec::new(),
            pending: HashMap::new(),
            latest: HashMap::new(),
            drafts: HashMap::new(),
            next_seq: 1,
            quarantined: HashSet::new(),
            quarantined_out: Vec::new(),
            breadcrumb: None,
            sent_visibility: HashMap::new(),
            closed: HashSet::new(),
            visibility_out: Vec::new(),
            activity_sent: HashMap::new(),
            activity_out: Vec::new(),
            shown: Vec::new(),
            told_visibility: false,
            tray_open: false,
            hidden_tiles: HashSet::new(),
            manifests: BTreeMap::new(),
            keys: HashMap::new(),
            capturing: None,
            key_notes: HashMap::new(),
            key_conflicts: HashMap::new(),
            capture_row: None,
            capture_drawn: false,
            key_focus: None,
            keys_changed: false,
            gone_at: HashMap::new(),
            restart_since: HashMap::new(),
            settings: HashMap::new(),
            settings_asked: HashSet::new(),
            settings_notice: HashMap::new(),
            hub_calls: Vec::new(),
            secrets_saved: HashMap::new(),
            secrets_unread: HashMap::new(),
            secrets_before: HashMap::new(),
            secrets_withheld: HashMap::new(),
            secrets_typed: Default::default(),
            picker: None,
            folder_picker: None,
            streams: Default::default(),
            removed_out: Vec::new(),
            opened_out: Vec::new(),
            registered: HashSet::new(),
            children: Default::default(),
        }
    }

    /// Whether the module's secret `name` is saved; the first call for a module asks the hub.
    pub fn secret_saved(&mut self, module: &str, name: &str) -> bool {
        match self.secrets_saved.get(module) {
            Some(s) => s.contains(name),
            None => {
                self.secrets_saved.insert(module.into(), BTreeSet::new());
                self.hub_calls.push(HubCall::SecretsStatus {
                    module: module.into(),
                });
                false
            }
        }
    }

    /// The hub's answer: the module's saved secret names.
    pub fn secrets_result(&mut self, module: &str, saved: BTreeSet<String>) {
        self.secrets_unread.remove(module);
        self.secrets_before.remove(module);
        self.secrets_saved.insert(module.into(), saved);
    }

    /// The hub can't tell which secrets are saved: the form shows why until a later answer
    /// can. Nothing is asked again from here.
    pub fn secrets_unread(&mut self, module: &str, reason: String) {
        self.secrets_before.remove(module);
        self.secrets_saved.insert(module.into(), BTreeSet::new());
        self.secrets_unread.insert(module.into(), reason);
    }

    /// Why the module's saved secrets can't be told, while they can't.
    pub fn secrets_unread_reason(&self, module: &str) -> Option<&str> {
        self.secrets_unread.get(module).map(String::as_str)
    }

    /// The hub's second answer: secrets with an earlier saved value the app doesn't use.
    pub fn secrets_before(&mut self, module: &str, names: BTreeSet<String>) {
        if !self.secrets_unread.contains_key(module) {
            self.secrets_before.insert(module.into(), names);
        }
    }

    /// Whether the form says under `name` that its earlier value isn't used: only while no
    /// value is saved for it.
    pub fn secret_used_before(&self, module: &str, name: &str) -> bool {
        let holds = |all: &HashMap<String, BTreeSet<String>>| {
            all.get(module).is_some_and(|names| names.contains(name))
        };
        holds(&self.secrets_before) && !holds(&self.secrets_saved)
    }

    /// The module's app was added anew: what the form showed as saved may not be its own. It
    /// is forgotten, so the next draw asks the hub again.
    pub fn secrets_stale(&mut self, module: &str) {
        self.secrets_saved.remove(module);
        self.secrets_before.remove(module);
        self.secrets_withheld.remove(module);
    }

    /// The hub's word on whether the app is served its saved secrets.
    pub fn secrets_access(&mut self, module: &str, access: SecretsAccess) {
        if access == SecretsAccess::Allowed {
            self.secrets_withheld.remove(module);
        } else {
            self.secrets_withheld.insert(module.into(), access);
        }
    }

    /// Why the app is not served its saved secrets, as the hub said. `None` when it is, and
    /// while the hub has said nothing: the form then claims neither.
    pub fn secrets_withheld(&self, module: &str) -> Option<SecretsAccess> {
        self.secrets_withheld.get(module).copied()
    }

    /// The user saved a secret in the form. Shown as saved at once; a refusal shows the reason
    /// and asks again. While the saved secrets couldn't be told, saving also asks again.
    pub fn set_secret(&mut self, module: &str, name: &str, value: WipeString) {
        self.settings_notice.remove(module);
        self.secrets_saved
            .entry(module.into())
            .or_default()
            .insert(name.into());
        self.hub_calls.push(HubCall::SetSecret {
            module: module.into(),
            name: name.into(),
            value: Some(value),
        });
        if self.secrets_unread.contains_key(module) {
            self.hub_calls.push(HubCall::SecretsStatus {
                module: module.into(),
            });
        }
    }

    /// Saving a secret failed.
    pub fn secret_refused(&mut self, module: &str, reason: String) {
        self.settings_notice.insert(module.into(), reason);
        self.hub_calls.push(HubCall::SecretsStatus {
            module: module.into(),
        });
    }

    /// Opens the file picker, if the hub has one.
    pub fn pick_file(&mut self, filter: Option<&str>) -> Option<String> {
        self.picker.as_mut().and_then(|p| (p.0)(filter))
    }

    /// The user pressed a `pick` button (v1.34): the folder picker opens, and the folder they
    /// choose goes to the panel that asked, as a `picked` event. Only a drawn press comes here.
    pub(crate) fn pick_press(&mut self, key: &PanelKey, node: &str, title: Option<&str>) {
        let title = title.and_then(|t| clean_line(t, PICK_TITLE_CHARS));
        let picker = self.folder_picker.as_mut();
        let Some(path) = picker.and_then(|p| (p.0)(title.as_deref())) else {
            return;
        };
        self.pick_done(key, node, path);
    }

    /// A folder chosen for the `pick` button `node` of panel `key`: the `picked` event the panel
    /// gets. The one place the picker's answer goes, for the Windows picker and for lab control's
    /// `add-folder` (#1940), so what follows is the same.
    pub(crate) fn pick_done(&mut self, key: &PanelKey, node: &str, path: String) {
        self.emit(Interaction {
            key: key.clone(),
            node: node.to_string(),
            kind: "picked".to_string(),
            value: Value::String(path),
            optimistic: false,
        });
    }

    /// The id of the first `pick` folder button in panel `key`'s tree that can be pressed.
    pub fn pick_button(&self, key: &PanelKey) -> Option<String> {
        fn walk(n: &Node) -> Option<String> {
            let pick = n.kind == "button"
                && n.props.get("pick").and_then(Value::as_str) == Some("folder")
                && n.props.get("disabled").and_then(Value::as_bool) != Some(true);
            if pick {
                return Some(n.id.clone());
            }
            n.children.iter().find_map(walk)
        }
        self.panel(key)
            .filter(|p| p.live())
            .and_then(|p| walk(&p.tree))
    }

    /// Lab control's `add-folder` (#1940): `path` is the answer of the Windows folder picker for
    /// the `pick` button of panel `key`, through [`Self::pick_done`]. Refused when the panel has
    /// no such button now.
    pub fn pick_with(&mut self, key: &PanelKey, path: &str) -> Result<(), String> {
        let node = self.pick_button(key).ok_or_else(|| {
            "this page has no Choose folder button; open the Workbench's New conversation page first"
                .to_string()
        })?;
        self.pick_done(key, &node, path.to_string());
        Ok(())
    }

    /// What `module`'s manifest declares (§4.7). The tray panel and the generated page sections
    /// read it; a module the hub has no manifest for still draws what it registers.
    /// The manifest's `name` is the module's name on every surface drawn from its panels (the
    /// crash bar, the stopped card, banners), also for panels it registered first (#1013).
    pub fn set_manifest(&mut self, manifest: Module) {
        for p in self
            .panels
            .iter_mut()
            .filter(|p| p.key.module == manifest.id)
        {
            p.module_name = manifest.name.clone();
        }
        let id = manifest.id.clone();
        self.manifests.insert(id.clone(), manifest);
        self.sync_cold(&id);
    }

    /// The hub-made page of an app that has not registered its own (spec v1.30, §2.4): one cold
    /// panel for each `page` panel its manifest declares, with the state line and a button for
    /// each `[[launch]]`. Called when the manifest, the module's `state` or `failed` fact, or
    /// its quarantine changes. Once the module has registered its page, none are made again.
    fn sync_cold(&mut self, module: &str) {
        self.sync_children(module);
        let wanted: Vec<(String, String, String)> = match self.manifests.get(module) {
            Some(m) if !self.registered.contains(module) => m
                .panels
                .iter()
                // A page with a `when` clause shows by its own rules: the hub makes none for it.
                .filter(|p| p.slot == Slot::Page && p.when.is_none())
                .map(|p| (p.id.clone(), p.title.clone(), p.icon.clone()))
                .collect(),
            _ => Vec::new(),
        };
        self.panels.retain(|p| {
            !(p.cold && p.key.module == module && !wanted.iter().any(|w| w.0 == p.key.panel))
        });
        let Some(m) = self.manifests.get(module) else {
            return;
        };
        let name = m.name.clone();
        let launches: Vec<(String, Option<String>)> = m
            .launches
            .iter()
            .map(|l| (l.id.clone(), l.label.clone()))
            .collect();
        let state = self.module_state(module).map(String::from);
        let failed = self
            .facts
            .get(&format!("module.{module}.failed"))
            .and_then(Value::as_str)
            .map(String::from);
        let held = self.quarantined.contains(module) || state.as_deref() == Some("quarantined");
        let safe = self
            .facts
            .get(&format!("module.{module}.held"))
            .and_then(Value::as_bool)
            == Some(true);
        let words = cold_words(state.as_deref(), failed.as_deref(), &name, safe);
        for (id, title, icon) in wanted {
            let key = PanelKey::new(module, &id);
            if self.panels.iter().any(|p| p.key == key && !p.cold) {
                continue;
            }
            let (line, disabled) = words.clone().unwrap_or_default();
            let tree = cold_tree(&launches, &name, disabled);
            let state = if held {
                PanelState::Quarantined
            } else {
                PanelState::Cold { line }
            };
            match self.panels.iter_mut().find(|p| p.key == key) {
                Some(p) => {
                    if p.state != state {
                        p.notice = None;
                        p.cold_note = None;
                    }
                    p.state = state;
                    p.title = title;
                    p.icon = icon;
                    p.module_name = name.clone();
                    p.tree = tree;
                }
                None => self.panels.push(HostedPanel {
                    key,
                    module_name: name.clone(),
                    instance: String::new(),
                    slot: Slot::Page,
                    title,
                    icon,
                    tree,
                    state,
                    notice: None,
                    badge: Badge::None,
                    badge_count: None,
                    cold: true,
                    cold_note: None,
                    child: None,
                    gate: PatchGate::default(),
                }),
            }
        }
    }

    /// How a press of a `launch` button ended, for a cold page (v1.30): `None` clears the last
    /// result line (the press was taken), `Some(Ok)` says it started, `Some(Err)` shows the
    /// refusal's own words. Nothing for a panel the app drew itself: the app hears the outcome.
    pub fn launch_outcome(&mut self, key: &PanelKey, result: Option<Result<(), String>>) {
        let Some(p) = self.panels.iter_mut().find(|p| &p.key == key && p.cold) else {
            return;
        };
        p.notice = None;
        p.cold_note = None;
        match result {
            None => {}
            Some(Ok(())) => p.cold_note = Some(COLD_STARTED.to_string()),
            Some(Err(why)) => p.notice = Some(why),
        }
    }

    pub fn manifest(&self, module: &str) -> Option<&Module> {
        self.manifests.get(module)
    }

    pub fn manifests(&self) -> impl Iterator<Item = &Module> {
        self.manifests.values()
    }

    /// The module's name for people: its manifest's `name`, else what it registered with.
    pub fn module_name(&self, module: &str) -> String {
        self.manifests
            .get(module)
            .map(|m| m.name.clone())
            .or_else(|| {
                self.panels
                    .iter()
                    .find(|p| p.key.module == module)
                    .map(|p| p.module_name.clone())
            })
            .unwrap_or_else(|| module.to_string())
    }

    /// Binds (or with `None` unbinds) a key to one of the module's actions, as people read it.
    pub fn set_key(&mut self, module: &str, action: &str, key: Option<String>) {
        let k = (module.to_string(), action.to_string());
        match key {
            Some(v) => self.keys.insert(k, v),
            None => self.keys.remove(&k),
        };
    }

    pub fn key(&self, module: &str, action: &str) -> Option<&str> {
        self.keys
            .get(&(module.to_string(), action.to_string()))
            .map(String::as_str)
    }

    /// Every bound key as (module, action, key), sorted, for the hub's hotkeys and
    /// `hideout.toml`'s `[keys]`.
    pub fn bound_keys(&self) -> Vec<(String, String, String)> {
        let mut out: Vec<_> = self
            .keys
            .iter()
            .map(|((m, a), k)| (m.clone(), a.clone(), k.clone()))
            .collect();
        out.sort();
        out
    }

    /// Set key or Change on a Keys row: the next key press binds it (Esc or Cancel stops).
    pub fn start_capture(&mut self, module: &str, action: &str) {
        let k = (module.to_string(), action.to_string());
        self.key_notes.remove(&k);
        self.capturing = Some(k);
        self.capture_row = None;
        self.capture_drawn = true;
    }

    /// Esc or Cancel: the capture ends and the focus goes back to the button that started it.
    pub fn cancel_capture(&mut self) {
        self.end_capture(true);
    }

    /// The capture ends with nothing bound (#1087): `refocus` puts the focus back on the row's
    /// Set key or Change (Esc, Cancel), not after a click elsewhere or a focus change.
    pub fn end_capture(&mut self, refocus: bool) {
        if let Some(k) = self.capturing.take() {
            self.key_notes.remove(&k);
            if refocus {
                self.key_focus = Some(k);
            }
        }
        self.capture_row = None;
    }

    /// The waiting row was drawn in `viewport` at `rect` (the Keys section calls it).
    pub fn note_capture_row(&mut self, viewport: egui::ViewportId, rect: egui::Rect) {
        self.capture_row = Some((viewport, rect));
        self.capture_drawn = true;
    }

    /// A pointer press in `viewport` at `pos`: outside the waiting row, the capture ends.
    pub fn capture_click(&mut self, viewport: egui::ViewportId, pos: Option<egui::Pos2>) {
        let inside = self
            .capture_row
            .is_some_and(|(v, r)| v == viewport && pos.is_some_and(|p| r.contains(p)));
        if self.capturing.is_some() && !inside {
            self.end_capture(false);
        }
    }

    /// The window `viewport` lost the focus: a capture in it ends.
    pub fn capture_window_unfocused(&mut self, viewport: egui::ViewportId) {
        if self.capture_row.is_some_and(|(v, _)| v == viewport) {
            self.end_capture(false);
        }
    }

    /// The end of a hub frame: a waiting row that wasn't drawn in it (another tab came up, its
    /// page closed, the window went to the tray) ends its capture.
    pub fn capture_frame_end(&mut self) {
        if self.capturing.is_some() && !self.capture_drawn {
            self.end_capture(false);
        }
        self.capture_drawn = false;
    }

    /// Whether the row's first button (Change or Set key) takes the focus now; asked once.
    pub fn take_key_focus(&mut self, module: &str, action: &str) -> bool {
        let hit = self
            .key_focus
            .as_ref()
            .is_some_and(|(m, a)| m == module && a == action);
        if hit {
            self.key_focus = None;
        }
        hit
    }

    /// The Keys row waiting for a key press, if any.
    pub fn capturing(&self) -> Option<(&str, &str)> {
        self.capturing
            .as_ref()
            .map(|(m, a)| (m.as_str(), a.as_str()))
    }

    /// A key press while capturing. Binds it unless another action has it (the row then says
    /// which), or the key isn't one to bind (the row says why and keeps waiting).
    pub fn capture_press(&mut self, press: crate::keys::Press) {
        use crate::keys::Press;
        let Some(k) = self.capturing.clone() else {
            return;
        };
        match press {
            Press::Wait => {}
            Press::Cancel => self.cancel_capture(),
            Press::Refused(why) => {
                self.key_notes.insert(k, why.to_string());
            }
            Press::Typed(note) => {
                self.key_notes.insert(k, note);
            }
            Press::Bind(chord) => {
                let text = chord.to_string();
                let other = self
                    .keys
                    .iter()
                    .find(|(o, v)| **v == text && **o != k)
                    .map(|((m, a), _)| (m.clone(), a.clone()));
                if let Some((m, a)) = other {
                    let action = self.action_name(&m, &a);
                    let note = crate::keys::taken_here(&text, &action, &self.module_name(&m));
                    self.key_notes.insert(k, note);
                    return;
                }
                self.key_notes.remove(&k);
                self.key_conflicts.remove(&k);
                self.keys.insert(k.clone(), text);
                self.capturing = None;
                self.capture_row = None;
                self.key_focus = Some(k);
                self.keys_changed = true;
            }
        }
    }

    /// Remove on a Keys row: the action has no key any more.
    pub fn unbind_key(&mut self, module: &str, action: &str) {
        let k = (module.to_string(), action.to_string());
        self.key_notes.remove(&k);
        self.key_conflicts.remove(&k);
        self.keys_changed |= self.keys.remove(&k).is_some();
        self.key_focus = Some(k);
    }

    /// The Keys row's line, if it has one.
    pub fn key_note(&self, module: &str, action: &str) -> Option<&str> {
        let k = (module.to_string(), action.to_string());
        self.key_notes
            .get(&k)
            .or_else(|| self.key_conflicts.get(&k))
            .map(String::as_str)
    }

    /// Sets or clears a Keys row's line from the hotkeys (another app holds its key). It
    /// stays through a capture that binds nothing.
    pub fn set_key_note(&mut self, module: &str, action: &str, note: Option<String>) {
        let k = (module.to_string(), action.to_string());
        match note {
            Some(n) => self.key_conflicts.insert(k, n),
            None => self.key_conflicts.remove(&k),
        };
    }

    /// The bound keys when the user changed them since the last call (to save and register).
    pub fn take_keys_changed(&mut self) -> Option<Vec<(String, String, String)>> {
        std::mem::take(&mut self.keys_changed).then(|| self.bound_keys())
    }

    /// An action's `name` from the manifest, else its id.
    fn action_name(&self, module: &str, action: &str) -> String {
        self.manifests
            .get(module)
            .and_then(|m| m.actions.iter().find(|a| a.decl.id == action))
            .map_or_else(|| action.to_string(), |a| a.decl.name.clone())
    }

    /// A `when` clause against the hub's facts (§4.6).
    pub fn when(&self, when: Option<&str>) -> bool {
        when_true(when, &self.facts)
    }

    /// `module.<id>.state` (§7.8), when the supervisor has published one.
    pub fn module_state(&self, module: &str) -> Option<&str> {
        self.facts
            .get(&format!("module.{module}.state"))
            .and_then(Value::as_str)
    }

    /// Why `module`'s Off isn't saved ("busy" or "unsaved"), while `module.<id>.off` is set
    /// (#1553). Such an app is never drawn or worded Off.
    pub fn off_unsaved(&self, module: &str) -> Option<&str> {
        self.facts
            .get(&format!("module.{module}.off"))
            .and_then(Value::as_str)
    }

    /// The restart countdown at `now`, while `module.<id>.restart` is set (§7.8).
    pub fn restart(&self, module: &str, now: Instant) -> Option<Restart> {
        let f = self.facts.get(&format!("module.{module}.restart"))?;
        let delay = f.get("delay_s")?.as_u64()?;
        let since = self.restart_since.get(module).copied().unwrap_or(now);
        let gone = now.saturating_duration_since(since);
        // Rounded up: "in 1 s" until it is due, never "in 0 s" while it still waits.
        let left = Duration::from_secs(delay).saturating_sub(gone);
        let in_s = left.as_secs() + u64::from(left.subsec_nanos() > 0);
        Some(Restart {
            in_s,
            crash: f.get("crash").and_then(Value::as_u64).unwrap_or(1),
            of: f.get("of").and_then(Value::as_u64).unwrap_or(5),
        })
    }

    /// When the restart countdown fact arrived (tests and review renders set it).
    pub fn set_restart_since(&mut self, module: &str, at: Instant) {
        self.restart_since.insert(module.to_string(), at);
    }

    /// How long ago the module's panels were last live, while they are greyed.
    pub fn last_seen(&self, module: &str, now: Instant) -> Option<Duration> {
        self.gone_at
            .get(module)
            .map(|t| now.saturating_duration_since(*t))
    }

    /// A button with `action` was pressed, or a bound key: queues `action.invoke`. Like a key
    /// press it is sent while the module restarts too (UX3).
    pub fn invoke(&mut self, module: &str, action: &str) {
        self.hub_calls.push(HubCall::Invoke {
            module: module.into(),
            action: action.into(),
        });
    }

    /// The user pressed a `launch` button: queues [`HubCall::Launch`]. Only the renderer calls
    /// it.
    pub(crate) fn launch_pressed(&mut self, module: &str, launch: &str, panel: &str, node: &str) {
        let key = PanelKey::new(module, panel);
        let found = self.panel(&key);
        // A greyed button never sends, whoever asks (the renderer draws it hover-only too).
        let greyed = found
            .and_then(|p| tree::find(&p.tree, node))
            .is_some_and(|n| n.props.get("disabled").and_then(Value::as_bool) == Some(true));
        if greyed {
            return;
        }
        let cold = found.is_some_and(|p| p.cold);
        self.hub_calls.push(HubCall::Launch {
            module: module.into(),
            launch: launch.into(),
            panel: panel.into(),
            node: node.into(),
            cold,
        });
    }

    /// The settings form's values: every declared setting with the module's value, else its
    /// default. The first call for a module asks it (`settings.get`).
    pub fn settings_values(&mut self, module: &str) -> Map<String, Value> {
        if self.settings_asked.insert(module.to_string()) {
            self.hub_calls.push(HubCall::SettingsGet {
                module: module.into(),
            });
        }
        let known = self.settings.get(module);
        let mut out = Map::new();
        for d in self
            .manifests
            .get(module)
            .map(|m| &m.settings[..])
            .unwrap_or(&[])
        {
            let v = known
                .and_then(|k| k.get(&d.name))
                .cloned()
                .unwrap_or_else(|| d.default.clone());
            out.insert(d.name.clone(), v);
        }
        out
    }

    /// The module's `settings.get` answer.
    pub fn settings_result(&mut self, module: &str, values: Map<String, Value>) {
        self.settings.insert(module.into(), values);
    }

    /// The user changed one setting in the form: drawn at once, sent with `settings.set`.
    pub fn set_setting(&mut self, module: &str, name: &str, value: Value) {
        self.settings_notice.remove(module);
        self.settings
            .entry(module.into())
            .or_default()
            .insert(name.into(), value.clone());
        self.hub_calls.push(HubCall::SettingsSet {
            module: module.into(),
            name: name.into(),
            value,
        });
    }

    /// The module refused a setting: show why, and read the values back.
    pub fn setting_refused(&mut self, module: &str, reason: String) {
        self.settings_notice.insert(module.into(), reason);
        self.hub_calls.push(HubCall::SettingsGet {
            module: module.into(),
        });
    }

    /// The calls to make for the hub's own UI, oldest first.
    pub fn take_hub_calls(&mut self) -> Vec<HubCall> {
        std::mem::take(&mut self.hub_calls)
    }

    /// `ui.register` from `module` (§5.1, §5.6): validates each panel (§5.5) and replaces all of
    /// the module's panels in one step, in the place the first of them had. View state is kept
    /// by panel and node id. `declared` is the module's `[[ui.panels]]` ids when known.
    pub fn register(
        &mut self,
        module: &str,
        module_name: &str,
        declared: Option<&[String]>,
        params: &Register,
    ) -> Vec<Rejected> {
        self.register_with(module, module_name, declared, None, params)
    }

    /// [`PanelHost::register`], also refusing a button whose `action` names none of the module's
    /// `[[actions]]` ids (`actions`, when known; `ui.action`, spec v1.4).
    pub fn register_with(
        &mut self,
        module: &str,
        module_name: &str,
        declared: Option<&[String]>,
        actions: Option<&[String]>,
        params: &Register,
    ) -> Vec<Rejected> {
        let (ok, mut rejected) = panel::register_with(params, declared, actions, &self.limits);
        // The manifest's name wins over what the registration came with: the hub's feed knows
        // only the module's id (#1013).
        let named = self.manifests.get(module).map(|m| m.name.clone());
        let module_name = named.as_deref().unwrap_or(module_name);
        let mut seen = HashSet::new();
        let mut accepted: Vec<Panel> = Vec::new();
        for p in ok {
            let error = if !seen.insert(p.id.clone()) {
                Some(ErrorId::UiLimits)
            } else if let Some(id) = tree::duplicate_id(&p.tree) {
                log::warn!("{module}: panel {}: node id {id} used twice", p.id);
                Some(ErrorId::UiLimits)
            } else {
                None
            };
            match error {
                Some(e) => rejected.push(Rejected {
                    panel: p.id.clone(),
                    error: e.id().to_string(),
                }),
                None => accepted.push(p),
            }
        }
        let quarantined = self.quarantined.contains(module);
        let at = self
            .panels
            .iter()
            .position(|p| p.key.module == module)
            .unwrap_or(self.panels.len());
        let (old, rest): (Vec<HostedPanel>, Vec<HostedPanel>) = std::mem::take(&mut self.panels)
            .into_iter()
            // Child pages stay: `ui.register` doesn't list them (v1.33).
            .partition(|p| p.key.module == module && p.child.is_none());
        self.panels = rest;
        let mut fresh = Vec::new();
        // A new instance starts with no badge and a fresh `ui.visibility` (5.9).
        self.sent_visibility.retain(|k, _| k.module != module);
        self.activity_sent.retain(|(k, _), _| k.module != module);
        self.closed.retain(|k| k.module != module);
        for p in accepted {
            let key = PanelKey::new(module, &p.id);
            let kept = old
                .iter()
                .find(|o| o.key == key && o.instance == params.instance && o.slot == p.slot);
            let (badge, badge_count) =
                kept.map_or((Badge::None, None), |o| (o.badge, o.badge_count));
            let view = self.views.entry(key.clone()).or_default();
            // A refused registration's panel holds an earlier tree under the new instance.
            let drawn = kept.filter(|o| !matches!(o.state, PanelState::Rejected(_)));
            view.registered(drawn.map(|o| &o.tree), &p.tree);
            view.rebuilt(&p.tree);
            let in_sight = Self::in_sight(
                (
                    self.told_visibility,
                    &self.shown,
                    self.tray_open,
                    &self.hidden_tiles,
                ),
                &key,
                p.slot,
            );
            view.show.tree(&p.tree, in_sight);
            // The hub's page gave way to the app's own: the focus on its button follows to the
            // app's button for the same entry (v1.30).
            if old.iter().any(|o| o.key == key && o.cold) {
                view.handover = view.cold_focus.take();
                view.handover_frame = 0;
            }
            fresh.push(HostedPanel {
                key,
                module_name: module_name.to_string(),
                instance: params.instance.clone(),
                slot: p.slot,
                title: p.title,
                icon: p.icon,
                tree: p.tree,
                state: if quarantined {
                    PanelState::Quarantined
                } else {
                    PanelState::Live
                },
                notice: None,
                badge,
                badge_count,
                cold: false,
                cold_note: None,
                child: None,
                gate: PatchGate::default(),
            });
        }
        // A registered panel wins over a child page of the same id. No manifest can declare
        // one (item ids have no `.`), so this is only a registration the hub has none for.
        self.panels
            .retain(|p| p.child.is_none() || !fresh.iter().any(|f| f.key == p.key));
        // A rejected panel keeps its place (and its old tree, greyed) so the user sees why;
        // not one that names an open child page, which keeps its own.
        for r in &rejected {
            let child = |p: &HostedPanel| {
                p.child.is_some() && p.key.module == module && p.key.panel == r.panel
            };
            if self.panels.iter().any(child) {
                continue;
            }
            let prior = old.iter().find(|o| o.key.panel == r.panel);
            let raw = params
                .panels
                .iter()
                .find(|v| v.get("id").and_then(Value::as_str) == Some(r.panel.as_str()));
            let field = |k: &str| {
                raw.and_then(|v| v.get(k))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let slot = raw
                .and_then(|v| v.get("slot"))
                .and_then(|s| serde_json::from_value(s.clone()).ok())
                .or(prior.map(|o| o.slot))
                .unwrap_or(Slot::Page);
            fresh.push(HostedPanel {
                key: PanelKey::new(module, &r.panel),
                module_name: module_name.to_string(),
                instance: params.instance.clone(),
                slot,
                title: field("title")
                    .or(prior.map(|o| o.title.clone()))
                    .unwrap_or_else(|| r.panel.clone()),
                icon: field("icon").unwrap_or_default(),
                tree: prior.map_or_else(empty_tree, |o| o.tree.clone()),
                state: PanelState::Rejected(r.error.clone()),
                notice: None,
                badge: Badge::None,
                badge_count: None,
                cold: false,
                cold_note: None,
                child: None,
                gate: PatchGate::default(),
            });
        }
        // The app has drawn its page, accepted or refused: the hub's page for it is gone and not
        // made again (v1.30). A registration of a tile or any other panel is not the page.
        let drew_page = |f: &HostedPanel| match self.manifests.get(module) {
            Some(m) => m
                .panels
                .iter()
                .any(|p| p.slot == Slot::Page && p.id == f.key.panel),
            None => f.slot == Slot::Page,
        };
        let drew = fresh.iter().any(drew_page);
        self.panels.splice(at..at, fresh);
        if drew {
            self.registered.insert(module.to_string());
        }
        // Answers still owed for the old instance's events no longer apply.
        self.forget_pending(module);
        // Another instance never answers the old one's sends: their text goes back. The same
        // instance, registering while it handles one, still does.
        self.give_back_where(|d| d.key.module == module && d.instance != params.instance);
        // A panel registered again starts with empty `secret` fields (v1.31).
        self.secrets_typed.drop_module(module);
        // A new instance is asked for its open child pages again (v1.33).
        self.children_registered(module, &params.instance);
        self.sync_cold(module);
        rejected
    }

    /// `ui.patch` from `module` (§5.3). Applied at once when the panel's slot is free, held and
    /// coalesced otherwise (never an error for the rate). A patch that breaks the tree or a cap
    /// is refused whole and the tree stays as it was.
    pub fn patch(&mut self, module: &str, patch: &UiPatch, now: Instant) -> Result<(), Error> {
        let limits = self.limits;
        let i = self
            .index(&PanelKey::new(module, &patch.panel))
            .ok_or_else(|| {
                Error::new(
                    ErrorId::UiUndeclared,
                    format!("{module} has no panel {}", patch.panel),
                )
            })?;
        let closed = self.panels[i]
            .child
            .as_ref()
            .is_some_and(|c| *c.phase() != ChildPhase::Ready);
        if closed {
            return Err(Error::new(
                ErrorId::UiUndeclared,
                format!("{module}'s page {} is not open", patch.panel),
            ));
        }
        self.streams.patch_received(&self.panels[i].key, &patch.ops);
        let p = &mut self.panels[i];
        if p.gate.due(now) && p.gate.queued.is_empty() {
            p.gate.last = Some(now);
            let r = apply_checked(p, &patch.ops, &limits);
            if r.is_ok() {
                if let Some(v) = self.views.get_mut(&p.key) {
                    v.inserted(&patch.ops);
                }
                self.after_patch(i, &patch.ops);
            }
            r
        } else {
            if p.gate.queued.len() >= MAX_QUEUED_PATCHES {
                p.gate.queued.pop_front();
            }
            p.gate.queued.push_back(patch.ops.clone());
            Ok(())
        }
    }

    /// Applies the patches held back whose slot has come. Returns when it next needs a call.
    pub fn flush(&mut self, now: Instant) -> Option<Instant> {
        let limits = self.limits;
        for i in 0..self.panels.len() {
            let p = &mut self.panels[i];
            if p.gate.queued.is_empty() || !p.gate.due(now) {
                continue;
            }
            p.gate.last = Some(now);
            let batch: Vec<Vec<PatchOp>> = p.gate.queued.drain(..).collect();
            let mut all = Vec::new();
            for ops in batch {
                match apply_checked(p, &ops, &limits) {
                    Ok(()) => {
                        if let Some(v) = self.views.get_mut(&p.key) {
                            v.inserted(&ops);
                        }
                    }
                    Err(e) => log::warn!("{}/{}: patch refused: {e}", p.key.module, p.key.panel),
                }
                all.extend(ops);
            }
            self.after_patch(i, &all);
        }
        self.panels.iter().filter_map(|p| p.gate.next()).min()
    }

    fn after_patch(&mut self, i: usize, ops: &[PatchOp]) {
        let key = self.panels[i].key.clone();
        self.streams.patch_landed(&key, ops);
        let secret = secret_ids(&self.panels[i].tree);
        // A field that is gone, or no longer `secret`, keeps nothing typed.
        self.secrets_typed
            .retain(|k, node| k != &key || secret.contains(node));
        let in_sight = Self::in_sight(
            (
                self.told_visibility,
                &self.shown,
                self.tray_open,
                &self.hidden_tiles,
            ),
            &key,
            self.panels[i].slot,
        );
        if let Some(v) = self.views.get_mut(&key) {
            v.show.tree(&self.panels[i].tree, in_sight);
            for node in tree::touched(ops) {
                v.optimistic.remove(node);
            }
            // Text typed in a field before it became `secret` leaves the view state.
            v.text.retain(|node, _| !secret.contains(node.as_str()));
            // A card removed by this patch is new if a later one brings its id back.
            let ids = crate::view::ids(&self.panels[i].tree);
            v.cards.retain(&ids);
            v.forget_born(&ids);
        }
    }

    /// The module was removed (§5.9 "A removed module's tabs close", #1012.4): its panels, view
    /// state, manifest and what was queued for it go, unlike [`PanelHost::module_gone`], which
    /// keeps them for its return. The hub learns it from [`PanelHost::take_removed`], with the
    /// module's name as it was. A module the host never saw is still reported (its tabs may have
    /// been restored from the last run).
    pub fn module_removed(&mut self, module: &str) {
        let name = self.module_name(module);
        self.forget_pending(module);
        self.drafts.retain(|_, d| d.key.module != module);
        self.secrets_typed.remove_module(module);
        self.panels.retain(|p| p.key.module != module);
        self.views.retain(|k, _| k.module != module);
        self.sent_visibility.retain(|k, _| k.module != module);
        self.closed.retain(|k| k.module != module);
        self.hidden_tiles.retain(|k| k.module != module);
        self.shown.retain(|k| k.module != module);
        self.visibility_out.retain(|(m, _)| m != module);
        self.activity_sent.retain(|(k, _), _| k.module != module);
        self.activity_out.retain(|(m, _)| m != module);
        self.hub_calls.retain(|c| c.module() != module);
        let bound = self.keys.len();
        self.keys.retain(|(m, _), _| m != module);
        self.keys_changed |= self.keys.len() != bound;
        self.key_notes.retain(|(m, _), _| m != module);
        self.key_conflicts.retain(|(m, _), _| m != module);
        if self.capturing.as_ref().is_some_and(|(m, _)| m == module) {
            self.end_capture(false);
        }
        self.manifests.remove(module);
        self.registered.remove(module);
        self.children.removed(module);
        self.quarantined.remove(module);
        self.gone_at.remove(module);
        self.restart_since.remove(module);
        self.settings.remove(module);
        self.settings_asked.remove(module);
        self.settings_notice.remove(module);
        self.secrets_saved.remove(module);
        self.secrets_unread.remove(module);
        self.secrets_before.remove(module);
        self.secrets_withheld.remove(module);
        if self.breadcrumb.as_ref().is_some_and(|b| b.module == module) {
            self.breadcrumb = None;
        }
        if !self.removed_out.iter().any(|(m, _)| m == module) {
            self.removed_out.push((module.to_string(), name));
        }
    }

    /// The modules removed since the last call, as (id, name).
    pub fn take_removed(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.removed_out)
    }

    /// A module went away (§5.6, §7.8): its panels grey with `state`, keeping tree and view state.
    pub fn module_gone(&mut self, module: &str, state: &str) {
        self.module_gone_at(module, state, Instant::now());
    }

    /// [`PanelHost::module_gone`] at a given time ("Last seen" counts from it). A greyed panel
    /// takes the newer state.
    pub fn module_gone_at(&mut self, module: &str, state: &str, now: Instant) {
        let state = if state == "off" && self.off_unsaved(module).is_some() {
            "stopped"
        } else {
            state
        };
        let mut was_live = self.children_gone(module, state);
        for p in self
            .panels
            .iter_mut()
            .filter(|p| p.key.module == module && p.child.is_none())
        {
            match &p.state {
                PanelState::Live => {
                    was_live = true;
                    p.state = PanelState::Greyed(state.to_string());
                }
                PanelState::Greyed(_) => p.state = PanelState::Greyed(state.to_string()),
                _ => {}
            }
            p.gate.queued.clear();
        }
        if was_live {
            self.gone_at.insert(module.to_string(), now);
        }
        self.forget_pending(module);
        // A send the app never answered keeps its text.
        self.give_back_where(|d| d.key.module == module);
        self.secrets_typed.drop_module(module);
    }

    /// `ui.badge` from `module` (5.9). A badge for a panel the module didn't register, or for a
    /// slot other than `page`, is ignored and logged.
    pub fn set_badge(&mut self, module: &str, b: &UiBadge) {
        let Some(p) = self
            .panels
            .iter_mut()
            .find(|p| p.key.module == module && p.key.panel == b.panel && p.slot == Slot::Page)
        else {
            log::warn!(
                "{module}: ui.badge for {} ignored: not a page panel",
                b.panel
            );
            return;
        };
        match (b.badge, b.count) {
            (Badge::Count, Some(n)) if n >= 1 => {
                p.badge = Badge::Count;
                p.badge_count = Some(n);
            }
            (Badge::Count, _) => log::warn!("{module}: ui.badge count without a count ignored"),
            (other, _) => {
                p.badge = other;
                p.badge_count = None;
            }
        }
    }

    /// Whether the panel is on screen, for what appears in it (`focus_on_show`). A host that was
    /// never told what is shown takes every panel to be.
    fn in_sight(
        (told, shown, tray_open, hidden_tiles): (bool, &[PanelKey], bool, &HashSet<PanelKey>),
        key: &PanelKey,
        slot: Slot,
    ) -> bool {
        match slot {
            _ if !told => true,
            Slot::Tile => tray_open && !hidden_tiles.contains(key),
            _ => shown.contains(key),
        }
    }

    /// The content area changed: `shown` is the page panel on screen, if any. Every other page
    /// panel is `hidden` (5.9). Queues a `ui.visibility` for each panel whose state changed.
    pub fn set_shown(&mut self, shown: Option<&PanelKey>) {
        self.set_visible(shown.map(std::slice::from_ref).unwrap_or_default());
    }

    /// Like [`PanelHost::set_shown`] for a hub with tabs and pop-outs: every panel in `shown` is
    /// on screen (the active tab, pop-outs that aren't minimised); every other open page panel is
    /// `hidden`, and closed ones `closed`. An empty slice is the hub minimised or in the tray.
    pub fn set_visible(&mut self, shown: &[PanelKey]) {
        for k in shown {
            let was = self.shown.iter().any(|s| s.module == k.module);
            if !was && !self.opened_out.contains(&k.module) {
                self.opened_out.push(k.module.clone());
            }
        }
        // A panel that leaves the screen drops what was typed in its `secret` fields (v1.31).
        for gone in self.shown.iter().filter(|k| !shown.contains(k)) {
            self.secrets_typed.drop_panel(gone);
            if let Some(v) = self.views.get_mut(gone) {
                v.show.hidden();
            }
        }
        self.told_visibility = true;
        self.shown = shown.to_vec();
        self.children_shown(shown);
        self.sync_visibility();
    }

    /// The modules a page of which came on screen since the last call (the `open` activation
    /// event, §4.6 v1.10), each once per time it comes on screen.
    pub fn take_opened(&mut self) -> Vec<String> {
        std::mem::take(&mut self.opened_out)
    }

    /// The tray panel opened or closed: its tiles turn `visible` or `hidden` (5.9, v1.4).
    pub fn set_tray_open(&mut self, open: bool) {
        self.tray_open = open;
        if !open {
            let panels = &self.panels;
            self.secrets_typed
                .retain(|k, _| !panels.iter().any(|p| &p.key == k && p.slot == Slot::Tile));
        }
        self.sync_visibility();
    }

    /// The user hid or showed a tile (Edit tiles). A hidden tile stays `hidden`.
    pub fn set_tile_hidden(&mut self, key: &PanelKey, hidden: bool) {
        if hidden {
            self.secrets_typed.drop_panel(key);
            self.hidden_tiles.insert(key.clone());
        } else {
            self.hidden_tiles.remove(key);
        }
        self.sync_visibility();
    }

    /// Whether the user hid the tile (or the tray panel shows it not).
    pub fn tile_hidden(&self, key: &PanelKey) -> bool {
        self.hidden_tiles.contains(key)
    }

    /// A button's `opens` (v1.4) or a tile click: the module's first `page` panel to open, with
    /// the node to bring into view (`page#<node>`; `settings` is the generated Settings
    /// section). `panel:<id>` (v1.31) is that `page` panel of the same module instead of the
    /// first, and `panel:<id>#<node>` (v1.32) a node in it. The next draw selects the tabs and
    /// opens the sections that hold the node. `None` when there is no such page, and for `apps`,
    /// which is the hub's own page and the window's to open.
    pub fn navigate(&mut self, module: &str, target: &str) -> Option<PanelKey> {
        if target == "apps" {
            return None;
        }
        let (wanted, node) = match target.strip_prefix("panel:") {
            Some(t) => match t.split_once('#') {
                Some((panel, node)) => (Some(panel), Some(node)),
                None => (Some(t), None),
            },
            None => (None, target.strip_prefix("page#")),
        };
        let is = |id: &str| wanted.is_none_or(|w| w == id);
        let page = self
            .manifests
            .get(module)
            .and_then(|m| m.panels.iter().find(|p| p.slot == Slot::Page && is(&p.id)))
            .map(|p| PanelKey::new(module, &p.id))
            .or_else(|| {
                self.panels
                    .iter()
                    .find(|p| {
                        p.key.module == module
                            && p.slot == Slot::Page
                            && (p.child.is_none() || wanted.is_some())
                            && is(&p.key.panel)
                    })
                    .map(|p| p.key.clone())
            })?;
        let focus = match target {
            "settings" => Some(crate::sections::SETTINGS_ID),
            _ => node,
        };
        let view = self.view_mut(&page);
        view.focus = focus.map(String::from);
        view.reveal = focus.is_some();
        Some(page)
    }

    /// Queues a `ui.visibility` for each page or tile panel whose state changed. A tile is never
    /// `closed`.
    fn sync_visibility(&mut self) {
        let mut out = Vec::new();
        // What each panel that changed is now: in sight or not (`tabs` with `report`, v1.34).
        let mut sight = Vec::new();
        let shown = &self.shown;
        // Nor a child page the app has not sent yet: its first word follows the answer (v1.33).
        let built = |p: &&HostedPanel| {
            !p.cold
                && p.child
                    .as_ref()
                    .is_none_or(|c| *c.phase() == ChildPhase::Ready)
        };
        for p in self.panels.iter().filter(built) {
            let want = match p.slot {
                Slot::Page if self.closed.contains(&p.key) => Visibility::Closed,
                Slot::Page if shown.contains(&p.key) => Visibility::Visible,
                Slot::Tile if self.tray_open && !self.hidden_tiles.contains(&p.key) => {
                    Visibility::Visible
                }
                // A tile's first word is `visible`, when the tray panel first opens (the
                // ui/visibility transcript); until then the module hears nothing.
                Slot::Tile if !self.sent_visibility.contains_key(&p.key) => continue,
                Slot::Page | Slot::Tile => Visibility::Hidden,
                _ => continue,
            };
            if self.sent_visibility.get(&p.key) != Some(&want) {
                self.sent_visibility.insert(p.key.clone(), want);
                sight.push((p.key.clone(), want == Visibility::Visible));
                out.push((
                    p.key.module.clone(),
                    UiVisibility {
                        panel: p.key.panel.clone(),
                        state: want,
                    },
                ));
            }
        }
        self.visibility_out.extend(out);
        for (key, visible) in sight {
            let view = self.view_mut(&key);
            view.on_screen = visible;
            view.appeared += u64::from(visible);
        }
    }

    /// The user closed the panel's tab: it reads `closed` until it is opened again.
    /// A child page goes with its tree (v1.33); [`PanelHost::open_child`] opens it again.
    pub fn close_panel(&mut self, key: &PanelKey) {
        if let Some(i) = self.index(key).filter(|i| self.panels[*i].child.is_some()) {
            self.close_child(i);
            return;
        }
        self.closed.insert(key.clone());
        self.secrets_typed.drop_panel(key);
    }

    /// Opening a panel again (from the sidebar) clears `closed`.
    pub fn reopen_panel(&mut self, key: &PanelKey) {
        self.closed.remove(key);
    }

    /// A field the app marked `activity: true` gained the keyboard focus or had its text changed
    /// (§5.2, v1.46); `now` is the time of the event. Queues one `ui.activity` for the owning
    /// module, never any text or its length. Nothing is queued unless the panel is live and on
    /// screen (the app was last told `visible`), the node is a plain `text_input` with `activity: true`
    /// now, and the field has not had one in the last [`ACTIVITY_EVERY`]. A call inside that
    /// window is dropped, not kept for later: the next event after it is the next report.
    pub fn note_activity(&mut self, key: &PanelKey, node: &str, kind: ActivityKind, now: Instant) {
        let Some(idx) = self.index(key) else {
            return;
        };
        if !self.panels[idx].live() || self.closed.contains(key) {
            return;
        }
        // Only a panel the app was told is `visible`: none sent yet is not on screen.
        if self.sent_visibility.get(key) != Some(&Visibility::Visible) {
            return;
        }
        let marked = tree::find(&self.panels[idx].tree, node).is_some_and(|n| {
            n.kind == "text_input"
                && n.props.get("activity") == Some(&Value::Bool(true))
                && n.props.get("secret") != Some(&Value::Bool(true))
        });
        if !marked {
            return;
        }
        let field = (key.clone(), node.to_string());
        if self
            .activity_sent
            .get(&field)
            .is_some_and(|last| now.saturating_duration_since(*last) < ACTIVITY_EVERY)
        {
            return;
        }
        // Bounded: a field that is gone leaves its stamp; over the bound, the old ones go.
        if self.activity_sent.len() >= MAX_ACTIVITY_STAMPS {
            self.activity_sent
                .retain(|_, last| now.saturating_duration_since(*last) < ACTIVITY_EVERY);
        }
        self.activity_sent.insert(field, now);
        self.activity_out.push((
            key.module.clone(),
            UiActivity {
                panel: key.panel.clone(),
                node: node.to_string(),
                kind,
            },
        ));
    }

    /// The `ui.activity` notifications to send: the owning module and the message.
    pub fn take_activity(&mut self) -> Vec<(String, UiActivity)> {
        std::mem::take(&mut self.activity_out)
    }

    /// The `ui.visibility` notifications to send: the owning module and the message.
    pub fn take_visibility(&mut self) -> Vec<(String, UiVisibility)> {
        std::mem::take(&mut self.visibility_out)
    }

    /// Opens and closes the page panels' streams to match what is on screen (§5.4). Call after
    /// sending [`PanelHost::take_visibility`]: `visible` goes out before a panel's opens.
    pub fn sync_streams(&mut self, now: std::time::Instant) {
        self.streams.sync(&self.panels, &self.shown, now);
    }

    /// Starts `module`'s panels quarantined (§5.5) until [`PanelHost::release`]. The hub hears of
    /// it from [`PanelHost::take_quarantined`], so the supervisor stops the module (v1.10).
    pub fn quarantine(&mut self, module: &str) {
        if self.quarantined.insert(module.to_string()) {
            self.quarantined_out.push(module.to_string());
        }
        for p in self.panels.iter_mut().filter(|p| p.key.module == module) {
            p.state = PanelState::Quarantined;
        }
        self.secrets_typed.drop_module(module);
        self.sync_cold(module);
    }

    /// The modules quarantined since the last call, for the supervisor's `quarantine`.
    pub fn take_quarantined(&mut self) -> Vec<String> {
        std::mem::take(&mut self.quarantined_out)
    }

    /// "Start again" on a quarantined module.
    pub fn release(&mut self, module: &str) {
        self.quarantined.remove(module);
        for p in self.panels.iter_mut().filter(|p| p.key.module == module) {
            if p.state == PanelState::Quarantined && !p.cold && p.child.is_none() {
                p.state = PanelState::Live;
            }
        }
        self.sync_cold(module);
    }

    /// The panel being drawn right now, if any (§5.5). The hub persists it to tell a restart
    /// loop caused by one panel.
    pub fn breadcrumb(&self) -> Option<&PanelKey> {
        self.breadcrumb.as_ref()
    }

    /// A fact for bindings changed. Returns whether a panel binds it (and needs a redraw).
    pub fn set_fact(&mut self, name: &str, value: Value) -> bool {
        if self.facts.get(name) == Some(&value)
            || (value.is_null() && !self.facts.contains_key(name))
        {
            return false;
        }
        let module_fact = name
            .strip_prefix("module.")
            .and_then(|r| r.rsplit_once('.'))
            .map(|(m, k)| (m.to_string(), k.to_string()));
        let was = self
            .facts
            .get(name)
            .and_then(|v| v.as_str())
            .map(String::from);
        if value.is_null() {
            self.facts.remove(name);
        } else {
            self.facts.insert(name.to_string(), value.clone());
        }
        match module_fact.as_ref().map(|(m, k)| (m.as_str(), k.as_str())) {
            // A module that isn't running greys its panels (§7.8); `running` and `starting`
            // wait for its `ui.register`, which makes them live again.
            Some((m, "state")) => {
                // Leaving `quarantined` (Start again or Go back, from any surface): the panels
                // are released, so the next instance's draw live again (§5.5).
                if was.as_deref() == Some("quarantined") && value.as_str() != Some("quarantined") {
                    self.release(m);
                    // Greyed with the new state until its next `ui.register`.
                    if let Some(s) = value.as_str().filter(|s| *s != "running") {
                        // A child page the hub words itself keeps its own state.
                        for p in self.panels.iter_mut().filter(|p| {
                            p.key.module == m && p.child.as_ref().is_none_or(|c| !c.bare())
                        }) {
                            if p.state == PanelState::Live {
                                p.state = PanelState::Greyed(s.to_string());
                            }
                        }
                    }
                }
                match value.as_str() {
                    // Still running (§7.8, v1.10): waiting for another module, or an update
                    // that waits (busy, or for Review). Its page stays live.
                    Some("running" | "waiting" | "update-busy" | "update-waiting") | None => {}
                    Some("starting") => {
                        for p in self.panels.iter_mut().filter(|p| p.key.module == m) {
                            if matches!(p.state, PanelState::Greyed(_)) {
                                p.state = PanelState::Greyed("starting".into());
                            }
                        }
                    }
                    Some(s) => {
                        let s = s.to_string();
                        self.module_gone(m, &s);
                    }
                }
                self.sync_cold(m);
                true
            }
            // Why an install failed: "ok" is the app waiting for the user's OK (v1.30). `held`:
            // safe mode holds the app, so the cold page's Start is greyed (#1517).
            Some((m, "failed" | "held")) => {
                self.sync_cold(m);
                true
            }
            // Panels already greyed as off take the other word when this changes (#1553).
            Some((m, "off")) => {
                if self.module_state(m) == Some("off") {
                    let as_ = if self.off_unsaved(m).is_some() {
                        "stopped"
                    } else {
                        "off"
                    };
                    for p in self.panels.iter_mut().filter(|p| p.key.module == m) {
                        if matches!(&p.state, PanelState::Greyed(s) if s == "off" || s == "stopped")
                        {
                            p.state = PanelState::Greyed(as_.into());
                        }
                    }
                }
                true
            }
            Some((m, "restart")) => {
                if value.is_null() {
                    self.restart_since.remove(m);
                } else {
                    self.restart_since.insert(m.to_string(), Instant::now());
                }
                true
            }
            Some(_) => true,
            // `when` clauses (`apps.seen.<name>` and others) decide which tiles show.
            None => {
                self.bound_facts().contains(name)
                    || self.manifests.values().any(|m| {
                        m.panels.iter().any(|p| {
                            p.when
                                .as_deref()
                                .is_some_and(|w| w.trim_start_matches('!') == name)
                        })
                    })
            }
        }
    }

    pub fn fact(&self, name: &str) -> Option<&Value> {
        self.facts.get(name)
    }

    /// The facts the panels bind (`fact:<name>`), for the hub to subscribe to.
    pub fn bound_facts(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for p in &self.panels {
            let mut stack = vec![&p.tree];
            while let Some(n) = stack.pop() {
                if let Some(f) = binding(n) {
                    out.insert(f.to_string());
                }
                stack.extend(n.children.iter());
            }
        }
        out
    }

    /// Input from the renderer becomes a `ui.event` for the owning module only (§5.3). An
    /// optimistic value draws at once and is reverted if the module refuses.
    pub fn emit(&mut self, mut i: Interaction) {
        // An event dropped here may hold a typed secret: its text is wiped (#1835).
        let Some(idx) = self.index(&i.key).filter(|idx| self.panels[*idx].live()) else {
            wipe_submit(&i.kind, &mut i.value);
            return;
        };
        // (#1806) A secret too long to be a key or password is refused here, so the app never has
        // to read a line it cannot. Nothing is sent; the field was emptied as it was submitted.
        if i.kind == "submit"
            && matches!(&i.value, Value::String(s) if s.len() > MAX_SECRET_SUBMIT_BYTES)
            && tree::find(&self.panels[idx].tree, &i.node).is_some_and(crate::secret::is_secret)
        {
            self.panels[idx].notice = Some(SECRET_TOO_LONG.to_string());
            wipe_submit(&i.kind, &mut i.value);
            return;
        }
        let send =
            i.kind == "submit" && tree::find(&self.panels[idx].tree, &i.node).is_some_and(has_send);
        if self.pending.len() >= MAX_PENDING_EVENTS
            || (send && self.drafts.len() >= MAX_PENDING_EVENTS)
        {
            log::warn!(
                "{}: too many ui.event calls in flight; input dropped",
                i.key.module
            );
            wipe_submit(&i.kind, &mut i.value);
            return;
        }
        self.panels[idx].notice = None;
        let seq = self.next_seq;
        self.next_seq += 1;
        if i.optimistic {
            self.views
                .entry(i.key.clone())
                .or_default()
                .optimistic
                .insert(i.node.clone(), i.value.clone());
        }
        self.latest.insert((i.key.clone(), i.node.clone()), seq);
        let one_line = send
            && tree::find(&self.panels[idx].tree, &i.node)
                .is_some_and(|n| n.props.get("multiline") != Some(&Value::Bool(true)));
        // A `send` field empties only now that its event is on the way: input dropped above
        // stays where it was typed (v1.32).
        if let (true, Value::String(text)) = (send, &i.value) {
            if let Some(typed) = self
                .views
                .get_mut(&i.key)
                .and_then(|v| v.text.get_mut(&i.node))
            {
                typed.clear();
            }
            self.drafts.insert(
                seq,
                Draft {
                    key: i.key.clone(),
                    instance: self.panels[idx].instance.clone(),
                    node: i.node.clone(),
                    text: text.clone(),
                    one_line,
                },
            );
        }
        let kept = if i.optimistic {
            i.value.clone()
        } else {
            Value::Null
        };
        self.outbox.push(Outgoing {
            seq,
            module: i.key.module.clone(),
            event: UiEvent {
                panel: i.key.panel.clone(),
                node: i.node.clone(),
                kind: i.kind,
                value: i.value,
            },
        });
        self.pending.insert(
            seq,
            Pending {
                key: i.key,
                node: i.node,
                value: kept,
                optimistic: i.optimistic,
            },
        );
    }

    /// The `ui.event` calls to send, oldest first.
    pub fn take_events(&mut self) -> Vec<Outgoing> {
        std::mem::take(&mut self.outbox)
    }

    /// The module's answer to event `seq`: `Err(reason)` means refused, and the hub reverts the
    /// optimistic value and shows the reason (§5.3).
    pub fn event_result(&mut self, seq: u64, result: Result<(), String>) {
        if let Some(d) = self.drafts.remove(&seq) {
            if let Err(reason) = &result {
                if let Some(idx) = self.index(&d.key) {
                    self.panels[idx].notice = Some(reason.clone());
                }
                self.give_back(d);
            }
        }
        let Some(p) = self.pending.remove(&seq) else {
            return;
        };
        let slot = (p.key.clone(), p.node.clone());
        let newest = self.latest.get(&slot) == Some(&seq);
        if newest {
            self.latest.remove(&slot);
        }
        let idx = self.index(&p.key);
        match result {
            Ok(()) if p.optimistic && newest => {
                // Accepted: the value stands until the module patches it.
                if let Some(idx) = idx {
                    if let Some(n) = tree::find_mut(&mut self.panels[idx].tree, &p.node) {
                        n.props.insert("value".into(), p.value);
                    }
                }
                if let Some(v) = self.views.get_mut(&p.key) {
                    v.optimistic.remove(&p.node);
                }
            }
            Ok(()) => {}
            Err(reason) => {
                if newest {
                    if let Some(v) = self.views.get_mut(&p.key) {
                        v.optimistic.remove(&p.node);
                    }
                }
                if let Some(idx) = idx {
                    self.panels[idx].notice = Some(reason);
                }
            }
        }
    }

    /// Puts what a send took back into its field, ahead of anything typed there since.
    fn give_back(&mut self, d: Draft) {
        let view = self.views.entry(d.key).or_default();
        let typed = view.text.entry(d.node.clone()).or_default();
        *typed = if typed.is_empty() {
            d.text
        } else {
            let between = if d.one_line { ' ' } else { '\n' };
            format!("{}{between}{typed}", d.text)
        };
        view.caret_end.insert(d.node);
    }

    /// [`PanelHost::give_back`] for every unanswered send `gone` accepts, oldest last so that
    /// it ends up first.
    fn give_back_where(&mut self, gone: impl Fn(&Draft) -> bool) {
        let mut seqs: Vec<u64> = self
            .drafts
            .iter()
            .filter(|(_, d)| gone(d))
            .map(|(seq, _)| *seq)
            .collect();
        seqs.sort_unstable_by(|a, b| b.cmp(a));
        for seq in seqs {
            if let Some(d) = self.drafts.remove(&seq) {
                self.give_back(d);
            }
        }
    }

    fn forget_pending(&mut self, module: &str) {
        let keys: Vec<PanelKey> = self
            .pending
            .values()
            .filter(|p| p.key.module == module)
            .map(|p| p.key.clone())
            .collect();
        self.pending.retain(|_, p| p.key.module != module);
        self.latest.retain(|(k, _), _| k.module != module);
        self.drop_events(|o| o.module == module);
        self.activity_out.retain(|(m, _)| m != module);
        for k in keys {
            if let Some(v) = self.views.get_mut(&k) {
                v.optimistic.clear();
            }
        }
    }

    /// Drops the queued events `gone` accepts, wiping what a `submit` among them holds.
    fn drop_events(&mut self, gone: impl Fn(&Outgoing) -> bool) {
        self.outbox.retain_mut(|o| {
            let gone = gone(o);
            if gone {
                wipe_submit(&o.event.kind, &mut o.event.value);
            }
            !gone
        });
    }

    fn index(&self, key: &PanelKey) -> Option<usize> {
        self.panels.iter().position(|p| &p.key == key)
    }

    pub fn panel(&self, key: &PanelKey) -> Option<&HostedPanel> {
        self.panels.iter().find(|p| &p.key == key)
    }

    pub fn panels(&self) -> &[HostedPanel] {
        &self.panels
    }

    /// The panels in one slot, in registration order (`page` for the sidebar). Child pages are
    /// not among them: they are listed under their parent (v1.33).
    pub fn in_slot(&self, slot: Slot) -> impl Iterator<Item = &HostedPanel> {
        self.panels
            .iter()
            .filter(move |p| p.slot == slot && p.child.is_none())
    }

    pub fn view(&self, key: &PanelKey) -> Option<&ViewState> {
        self.views.get(key)
    }

    pub fn view_mut(&mut self, key: &PanelKey) -> &mut ViewState {
        self.views.entry(key.clone()).or_default()
    }

    /// Split borrows for the renderer.
    pub(crate) fn parts(&mut self, key: &PanelKey) -> Option<Parts<'_>> {
        let i = self.index(key)?;
        let view = self.views.entry(key.clone()).or_default();
        Some((
            &mut self.panels[i],
            view,
            &self.facts,
            &self.assets,
            &self.keys,
            &self.streams,
            &mut self.secrets_typed,
        ))
    }

    /// Whether something is typed in the `secret` field `node` of a panel (never what).
    pub fn holds_secret(&self, key: &PanelKey, node: &str) -> bool {
        self.secrets_typed.holds(key, node)
    }

    /// What is typed in the settings form's row for the secret `name` on the page `key`.
    pub(crate) fn typed_setting(&self, key: &PanelKey, name: &str) -> Typed {
        self.secrets_typed.setting(key, name)
    }

    pub(crate) fn keep_typed_setting(&mut self, key: &PanelKey, name: &str, text: Typed) {
        self.secrets_typed.set_setting(key, name, text);
    }

    /// The hub's facts (for `when` clauses).
    pub fn facts(&self) -> &HashMap<String, Value> {
        &self.facts
    }
}

/// A cold page's tree: one `launch` button for each `[[launch]]` entry, "Start <name>" unless
/// the entry has a label (§4.11). `disabled`: drawn but never sends.
fn cold_tree(launches: &[(String, Option<String>)], name: &str, disabled: bool) -> Node {
    let button = |(id, label): &(String, Option<String>)| {
        let label = match label {
            // The contract caps it at 32 characters; cut again here, it is untrusted.
            Some(l) => crate::render::ellipsize(l, COLD_LABEL_CHARS),
            None => format!("Start {}", crate::render::ellipsize(name, COLD_NAME_CHARS)),
        };
        let mut props = Map::new();
        props.insert("label".into(), Value::from(label));
        props.insert("launch".into(), Value::from(id.as_str()));
        if disabled {
            props.insert("disabled".into(), Value::from(true));
        }
        Node {
            kind: "button".into(),
            id: format!("cold-launch-{id}"),
            props,
            bind: None,
            stream: None,
            children: Vec::new(),
        }
    };
    Node {
        kind: "column".into(),
        id: "cold-root".into(),
        props: Map::new(),
        bind: None,
        stream: None,
        children: launches.iter().map(button).collect(),
    }
}

fn empty_tree() -> Node {
    Node {
        kind: "column".into(),
        id: "root".into(),
        props: Default::default(),
        bind: None,
        stream: None,
        children: Vec::new(),
    }
}

/// Applies `ops` to a copy of the panel's tree, checks the caps and ids, and keeps it on success.
fn apply_checked(p: &mut HostedPanel, ops: &[PatchOp], limits: &Limits) -> Result<(), Error> {
    let mut next = p.tree.clone();
    tree::apply(&mut next, ops)?;
    let candidate = Panel {
        id: p.key.panel.clone(),
        slot: p.slot,
        title: p.title.clone(),
        icon: p.icon.clone(),
        tree: next,
    };
    panel::validate(&candidate, limits)?;
    p.tree = candidate.tree;
    Ok(())
}

/// The fact a node binds (`fact:<name>`), from its `bind` field or a `bind` prop (§5.2).
pub fn binding(n: &Node) -> Option<&str> {
    n.bind
        .as_deref()
        .or_else(|| n.props.get("bind").and_then(Value::as_str))
        .and_then(|b| b.strip_prefix("fact:"))
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    /// A greyed button never queues a start, whoever calls `launch_pressed` (the renderer
    /// draws it hover-only too, but the refusal does not live there alone).
    #[test]
    fn a_greyed_launch_button_queues_nothing() {
        let mut host = PanelHost::default();
        let tree = |off: bool| {
            let mut props = Map::new();
            props.insert("label".into(), Value::from("Start"));
            props.insert("launch".into(), Value::from("web-ui"));
            if off {
                props.insert("disabled".into(), Value::from(true));
            }
            Node {
                kind: "column".into(),
                id: "root".into(),
                props: Map::new(),
                bind: None,
                stream: None,
                children: vec![Node {
                    kind: "button".into(),
                    id: "go".into(),
                    props,
                    bind: None,
                    stream: None,
                    children: Vec::new(),
                }],
            }
        };
        for (off, queued) in [(true, 0), (false, 1)] {
            let params: Register = serde_json::from_value(serde_json::json!({
                "instance": "i1",
                "panels": [{"id": "page", "slot": "page", "title": "T", "icon": "x",
                            "tree": serde_json::to_value(tree(off)).unwrap()}]}))
            .unwrap();
            assert!(host.register("m", "M", None, &params).is_empty());
            host.launch_pressed("m", "web-ui", "page", "go");
            let calls = host
                .take_hub_calls()
                .into_iter()
                .filter(|c| matches!(c, HubCall::Launch { .. }))
                .count();
            assert_eq!(calls, queued, "disabled: {off}");
        }
    }
}
