//! Registration, UI and channel handshake messages (§8.8), and the JSON-RPC 2.0 envelope (§8.1).

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// JSON-RPC error codes of §8.1 used by the hub.
pub mod code {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
}

/// `initialize` from a module (M → H).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct InitializeModule {
    pub id: String,
    pub version: String,
    pub instance: String,
    pub token: String,
    pub hub: String,
    #[serde(default)]
    pub api: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

/// `initialize` from an outside tool (T → H).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct InitializeTool {
    pub client: ClientInfo,
    #[serde(default)]
    pub hub: Option<String>,
    pub api: serde_json::Value,
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// `module.register` (M → H).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModuleRegister {
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub facts: Vec<String>,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub apis: BTreeMap<String, String>,
}

/// One refused item in a `module.register` result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RejectedItem {
    pub item: String,
    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RegisterResult {
    #[serde(default)]
    pub rejected: Vec<RejectedItem>,
}

/// `module.ready` (M → H, notification).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModuleReady {
    pub instance: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DrainReason {
    Update,
    Rollback,
    Reload,
    Disable,
    Remove,
}

/// `module.drain` (H → M).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModuleDrain {
    pub reason: DrainReason,
}

/// The `module.drain` result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum DrainResult {
    Done,
    Busy {
        #[serde(default)]
        reason: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PatchOpKind {
    Set,
    Insert,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PatchOp {
    pub op: PatchOpKind,
    pub node: String,
    #[serde(default)]
    pub props: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub index: Option<u32>,
    #[serde(default)]
    pub tree: Option<serde_json::Value>,
}

/// `ui.patch` (M → H, notification).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiPatch {
    pub panel: String,
    pub ops: Vec<PatchOp>,
}

/// `ui.event` (H → M).
#[derive(Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiEvent {
    pub panel: String,
    pub node: String,
    pub kind: String,
    #[serde(default)]
    pub value: serde_json::Value,
}

/// A `submit` value is what a person typed, and from a `secret` field it is a password or key
/// (§5.2, v1.31): it is never printed. Nor is a `picked` one (v1.34), a path on the user's disk.
impl std::fmt::Debug for UiEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hidden = serde_json::Value::from("<not shown>");
        let value = if matches!(self.kind.as_str(), "submit" | "picked") {
            &hidden
        } else {
            &self.value
        };
        f.debug_struct("UiEvent")
            .field("panel", &self.panel)
            .field("node", &self.node)
            .field("kind", &self.kind)
            .field("value", value)
            .finish()
    }
}

/// `ui.asset.put` (M → H): base64 `data`, at most 256 KiB decoded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiAssetPut {
    pub hash: String,
    pub mime: String,
    pub data: String,
}

/// The badge a module sets on its page panel's tab (v1.3, §5.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Badge {
    /// No badge.
    None,
    /// Something new wants a look (a dot).
    Attention,
    /// Unsaved work: closing the tab asks first (§2.5).
    Dirty,
    /// `count` new items, 1 or more (the hub shows "99+" above 99).
    Count,
}

/// `ui.badge` (M → H, notification, v1.3). `count` is set with `badge: "count"` only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiBadge {
    pub panel: String,
    pub badge: Badge,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// On screen.
    Visible,
    /// Still open but not on screen: a background tab, a minimised window, a tab of the hub's
    /// main window while it is in the tray. A pop-out on screen stays visible (spec v1.6).
    Hidden,
    /// The user closed the page (its tab, or Close page). Closing a pop-out docks it back
    /// instead and is never `closed` (spec v1.6).
    Closed,
}

/// `ui.visibility` (H → M, notification, v1.3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiVisibility {
    pub panel: String,
    pub state: Visibility,
}

/// What a text field did (`ui.activity`, v1.46).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ActivityKind {
    /// The field gained the keyboard focus.
    Focus,
    /// The field's text changed.
    Typing,
}

/// `ui.activity` (H → M, notification, v1.46): a `text_input` the app marked `activity: true`
/// gained the keyboard focus or its text changed. It never carries the text or its length.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiActivity {
    pub panel: String,
    pub node: String,
    pub kind: ActivityKind,
}

/// The mark of a row in a page's child list (v1.33, §5.10). A mark other than `none` comes with
/// the row's `said`, the words that say it; a row with no mark may carry a `said` of its own, a
/// note, and the hub draws it the same way.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    /// No mark.
    #[default]
    None,
    /// Something is going on (a ring).
    Running,
    /// Something wants a look (a dot).
    Attention,
    /// Done, or well.
    Ok,
}

/// One row of a child list (v1.33, §5.10). It opens as the child page `<panel>.<id>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChildRow {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub mark: Mark,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// The row's one action that ends its thing for good, such as Delete (v1.38); absent: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<RowAction>,
}

/// The one action a row of a child list offers (v1.38, §5.10): a button on the row that ends the
/// row's thing for good (delete, remove). The hub asks first, in its own confirm with the app's
/// words, and sends `ui.child.action` only when the user confirms. All three are plain text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RowAction {
    /// The words of the row's button, e.g. "Delete". It is named "<label> <row title>".
    pub label: String,
    /// The confirm's question, e.g. "Delete this conversation and everything in it? This can't
    /// be undone."
    pub ask: String,
    /// The words of the confirm's button that does it, e.g. "Delete forever". The other one is
    /// the hub's Cancel.
    pub confirm: String,
}

/// `ui.child.action` (H → M, call, v1.38, §5.10): the user confirmed the row action of the child
/// `panel` (`<parent>.<child>`). The result `{}` says the thing is gone: the hub closes the
/// child's page and takes its row off the list it shows until the next `ui.children`. An error
/// carries `data.reason`, shown on the parent page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiChildAction {
    pub panel: String,
}

/// `ui.child.gone` (M → H, notification, v1.38, §5.10): the thing of the child `panel`
/// (`<parent>.<child>`) is gone for good, however it went (deleted outside Hideout too). The hub
/// closes its page and every tab of it, shown or not, takes its row off the list it shows and
/// forgets its title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiChildGone {
    pub panel: String,
}

/// A titled group of rows in a child list (v1.33, §5.10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChildGroup {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub rows: Vec<ChildRow>,
    /// The words of a New button on this group's header (v1.34); absent: no button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
}

/// `ui.children` (M → H, notification, v1.33, §5.10): the list under one of the module's `page`
/// panels. It replaces the list before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiChildren {
    pub panel: String,
    /// The words of the hub's own New button; absent: no button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
    pub groups: Vec<ChildGroup>,
    /// The words of a last row that asks for more; absent: no such row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

/// `ui.child.open` (H → M, v1.33, §5.10): the tree of the child page `panel`
/// (`<parent>.<child>`), or with `new: true` a new child of the page `panel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiChildOpen {
    pub panel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<bool>,
    /// The group whose New button was pressed (v1.34), with `new: true` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// (v1.51) The page and button of a page `new` button press, with `new: true` only. Opaque
    /// ids the hub drew itself; the hub never carries a path or a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ChildFrom>,
}

/// Where a page `new` button press came from (v1.51, §5.10): the page and the button.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChildFrom {
    pub panel: String,
    pub node: String,
}

/// The result of [`UiChildOpen`]. `child` names the new child, with `new: true` only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChildOpened {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child: Option<String>,
    pub title: String,
    pub tree: serde_json::Value,
}

/// `ui.child.set` (M → H, notification, v1.33, §5.10): replaces the tree of one open child page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiChildSet {
    pub panel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub tree: serde_json::Value,
}

/// `ui.window.open` (H → M).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UiWindowOpen {
    pub window: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ActionSource {
    Key,
    Tray,
    Palette,
    Panel,
}

/// `action.invoke` (H → M).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ActionInvoke {
    pub action: String,
    pub source: ActionSource,
}

/// `settings.set` (H → M).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SettingsSet {
    pub name: String,
    pub value: serde_json::Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NotifyLevel {
    Info,
    Warn,
    Error,
}

/// `hub.notify` (M → H).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HubNotify {
    pub title: String,
    pub body: String,
    pub level: NotifyLevel,
}

/// The method name of [`ModuleLog`] (v1.52).
pub const MODULE_LOG: &str = "module.log";

/// The longest `line` of a [`ModuleLog`] the hub keeps, in characters (v1.52): a longer one is
/// cut with an ellipsis.
pub const MODULE_LOG_CHARS: usize = 1000;

/// The most `module.log` lines the hub keeps from one module in [`MODULE_LOG_WINDOW_S`]
/// seconds (v1.52); past it, one line says that more were dropped.
pub const MODULE_LOG_LINES: usize = 20;

/// The most `module.log` lines the hub keeps from all modules together in
/// [`MODULE_LOG_WINDOW_S`] seconds (v1.52), so one noisy app can't turn `hideout.log` over and
/// push the hub's own lines out; past it, one line says that more were dropped.
pub const MODULE_LOG_HUB_LINES: usize = 60;

/// The window of [`MODULE_LOG_LINES`] and [`MODULE_LOG_HUB_LINES`], in seconds.
pub const MODULE_LOG_WINDOW_S: u64 = 600;

/// `module.log` (M → H, notification, v1.52, §7.5): one line for the hub's own log
/// (`hideout.log`), for a problem the user sees whose cause the module knows (an engine it
/// couldn't start, and where it looked). The hub writes it as a warning named by the sending
/// module's id (never a name the module gives), cleaned to one line (`module::clean_line`), cut to
/// [`MODULE_LOG_CHARS`] and at most [`MODULE_LOG_LINES`] per [`MODULE_LOG_WINDOW_S`]. It shows
/// nothing to the user. A module MUST NOT put a prompt, chat text, a key or a token in it. A hub
/// older than 1.52 drops it (with a line of its own: a hub-owned name).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleLog {
    pub line: String,
}

/// The method name of [`HubShow`] (v1.19).
pub const HUB_SHOW: &str = "hub.show";

/// `hub.show` (C -> H, v1.19): the hub brings the page of module `id` to the front, as the Open
/// button on a notification does. Carries no secret and no permission: only a verified
/// same-user process on the router pipe may send it (the hub refuses a container, a bridged
/// plugin and an unverified peer), and it changes nothing but which page shows. Answered `{}`;
/// -32602 for an id that is not a module the hub knows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HubShow {
    pub id: String,
}

/// The method name of [`FactsDemand`] (v1.20).
pub const FACTS_DEMAND: &str = "facts.demand";

/// `facts.demand` (H -> M notification, v1.20): whether anyone listens to a fact pattern the
/// module owns. Sent to the owning module only, when the number of live `facts.subscribe`
/// subscriptions overlapping `pattern` (the module's own excluded) goes from 0 to non-zero or back
/// to 0, and once after the module registers if it is already non-zero. `subscribers` is a count:
/// who subscribed is never sent. A module that doesn't know it ignores it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FactsDemand {
    /// A pattern the module registered (`sensor.*`).
    pub pattern: String,
    /// Subscriptions that overlap it now; 0 means the last one left.
    pub subscribers: u32,
}

/// The method name of [`ModuleGrants`] (v1.22).
pub const MODULE_GRANTS: &str = "module.grants";

/// `module.grants` (H -> M notification, v1.22): what the module holds changed while it runs.
/// `added` lists the permissions (as the module's manifest spells them) the user's Allow just
/// gave this connection; a call that was denied for want of one of them, a `facts.subscribe`
/// above all, is worth sending again. `ended` lists the module's own fact subscriptions that
/// a turn-off just ended (then `added` is empty). Sent only to the connections it is about.
/// It grants nothing by itself. A module that doesn't know it ignores it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleGrants {
    /// Permissions the connection holds now and did not before, sorted, each once.
    pub added: Vec<String>,
    /// Subscription ids (`facts.subscribe` results) of this connection that ended because the
    /// grant behind them is gone, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<u64>,
}

/// Crashes in ten minutes that stop a module (§7.7).
pub const CRASH_LIMIT: u32 = 5;

/// The fact `module.<id>.restart` (§7.8, spec v1.4): set by the supervisor while the module waits
/// to be restarted, `null` once the restart starts. `crash` is this crash's number in the
/// ten-minute window, 1 to `of` - 1 (the `of`-th stops it instead).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RestartFact {
    /// Seconds until the restart: one of the §7.7 backoff steps.
    pub delay_s: u64,
    pub crash: u32,
    pub of: u32,
}

/// The fact `module.<id>.recovery` (§7.8, spec v1.4): the step of the recovery ladder a
/// `crash-stopped` module's card offers (its one main button).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Recovery {
    /// **Start again** (the first stop this sign-in).
    StartAgain,
    /// **Start with default settings** (the second stop).
    Defaults,
    /// **Go back to <previous>** (the third stop and later, when a previous version is kept).
    GoBack,
    /// **Copy diagnostics** and **Turn off <Module>** (the third stop and later, with no
    /// previous version; #983).
    Last,
}

/// Where a `hosted` `[[launch]]` entry stands (§7.8, spec v1.37).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchState {
    Starting,
    Running,
    Stopped,
}

/// What started a `hosted` entry: the user's press, or Hideout itself (the user's own switch at
/// hub start, or the start after a rebuild).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchBy {
    You,
    Hideout,
}

/// The fact `module.<id>.launch.<entry>` (§7.8, spec v1.37): published by the hub alone, `null`
/// once there is nothing to say of the entry. Every field is there; `exit` is `null` unless the
/// program is `stopped` and its exit code is known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("required" = ["state", "since", "exit", "by"]))]
pub struct LaunchFact {
    pub state: LaunchState,
    /// The local time of day it entered `state`, as text.
    pub since: String,
    pub exit: Option<u32>,
    pub by: LaunchBy,
}

/// The names a `module.<id>.<name>` fact this check knows can end in: an entry of that name
/// shares its key with that fact of a module whose id ends in `.launch`.
const CHECKED_MODULE_FACTS: &[&str] = &[
    "restart",
    "recovery",
    "previous",
    "unlisted",
    "unchecked",
    "check",
    "revoked",
    "failed",
];

/// The module facts with no shape to check here, for the same reason.
const OTHER_MODULE_FACTS: &[&str] = &[
    "state",
    "reason",
    "waiting",
    "earlier",
    "relaunched",
    "rebuilt",
    "provides",
    "held",
];

fn check_launch_fact(value: &serde_json::Value) -> Result<(), String> {
    const SHAPE: &str = "module.<id>.launch.<entry> is {state, since, exit, by} or null";
    if value.is_null() {
        return Ok(());
    }
    // All four keys, written out: an absent `exit` is not a `null` one.
    if value.as_object().is_none_or(|o| o.len() != 4) {
        return Err(SHAPE.into());
    }
    let f: LaunchFact =
        serde_json::from_value(value.clone()).map_err(|e| format!("{SHAPE}: {e}"))?;
    if f.since.is_empty() {
        return Err("a launch fact's since is not empty".into());
    }
    if f.exit.is_some() && f.state != LaunchState::Stopped {
        return Err("a launch fact has an exit code only once stopped".into());
    }
    Ok(())
}

/// Checks a value of a fact the hub's supervisor publishes (`module.<id>.restart`,
/// `module.<id>.recovery`, `module.<id>.previous`, `module.<id>.failed`; spec v1.4;
/// `module.<id>.revoked`, v1.6, `module.<id>.check`, v1.9, `module.<id>.unlisted` and
/// `.unchecked`, and `module.<id>.launch.<entry>`, v1.37). Other keys are not this check's:
/// `Ok`. Also the app watch's facts (§4.6): `apps.seen.<name>` is `true`
/// or `null`, `apps.running.<name>` (v1.7) is `true`, `false` or `null`, and `<name>` is one
/// app label.
pub fn check_hub_fact(key: &str, value: &serde_json::Value) -> Result<(), String> {
    if key.starts_with("apps.") {
        let Some(label) = crate::module::app_fact_label(key) else {
            return Err(format!(
                "{key} is not apps.seen.<name> or apps.running.<name>"
            ));
        };
        if crate::module::app_label(label).as_deref() != Some(label) {
            return Err(format!("{label:?} is not an app label"));
        }
        let running = key.starts_with("apps.running.");
        return match value {
            serde_json::Value::Null | serde_json::Value::Bool(true) => Ok(()),
            serde_json::Value::Bool(false) if running => Ok(()),
            _ if running => Err("apps.running.<name> is true, false or null".into()),
            _ => Err("apps.seen.<name> is true or null".into()),
        };
    }
    let Some(rest) = key.strip_prefix("module.") else {
        return Ok(());
    };
    if let Some((id, entry)) = rest
        .rsplit_once('.')
        .and_then(|(head, entry)| Some((head.strip_suffix(".launch")?, entry)))
    {
        if crate::module::id_grammar_ok(id) && crate::module::launch_id_ok(entry) {
            let known = |names: &[&str]| names.contains(&entry);
            if !known(CHECKED_MODULE_FACTS) && !known(OTHER_MODULE_FACTS) {
                return check_launch_fact(value);
            }
            // `<id>.launch.state` is also the `state` fact of a module `<id>.launch`.
            if check_launch_fact(value).is_ok() || known(OTHER_MODULE_FACTS) {
                return Ok(());
            }
        }
    }
    if let Some(id) = rest.strip_suffix(".restart") {
        if id.is_empty() {
            return Err("module.<id>.restart needs an id".into());
        }
        if value.is_null() {
            return Ok(());
        }
        let r: RestartFact = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        if r.of != CRASH_LIMIT || r.crash == 0 || r.crash >= r.of {
            return Err(format!("crash {} of {} is not a restart", r.crash, r.of));
        }
        if !crate::BACKOFF_STEPS_S.contains(&r.delay_s) {
            return Err(format!("delay_s {} is not a backoff step", r.delay_s));
        }
        return Ok(());
    }
    if let Some(id) = rest.strip_suffix(".recovery") {
        if id.is_empty() {
            return Err("module.<id>.recovery needs an id".into());
        }
        if value.is_null() {
            return Ok(());
        }
        return serde_json::from_value::<Recovery>(value.clone())
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    if let Some(id) = rest.strip_suffix(".previous") {
        if id.is_empty() {
            return Err("module.<id>.previous needs an id".into());
        }
        return match value {
            serde_json::Value::Null => Ok(()),
            serde_json::Value::String(v) if !v.is_empty() => Ok(()),
            _ => Err("module.<id>.previous is a version or null".into()),
        };
    }
    if let Some(id) = rest.strip_suffix(".unlisted") {
        if id.is_empty() {
            return Err("module.<id>.unlisted needs an id".into());
        }
        return match value {
            serde_json::Value::Null => Ok(()),
            serde_json::Value::String(v) if !v.is_empty() => Ok(()),
            _ => Err("module.<id>.unlisted is a version or null".into()),
        };
    }
    if let Some(id) = rest.strip_suffix(".unchecked") {
        if id.is_empty() {
            return Err("module.<id>.unchecked needs an id".into());
        }
        return match value {
            serde_json::Value::Null => Ok(()),
            serde_json::Value::String(v) if !v.is_empty() => Ok(()),
            _ => Err("module.<id>.unchecked is a version or null".into()),
        };
    }
    if let Some(id) = rest.strip_suffix(".check") {
        if id.is_empty() {
            return Err("module.<id>.check needs an id".into());
        }
        return match value.as_str() {
            _ if value.is_null() => Ok(()),
            Some("checking" | "none" | "failed") => Ok(()),
            _ => Err("module.<id>.check is \"checking\", \"none\", \"failed\" or null".into()),
        };
    }
    if let Some(id) = rest.strip_suffix(".revoked") {
        if id.is_empty() {
            return Err("module.<id>.revoked needs an id".into());
        }
        if value.is_null() {
            return Ok(());
        }
        let ok = value.as_object().is_some_and(|o| {
            o.len() == 2
                && o.get("version")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.is_empty())
                && o.get("reason").is_some_and(|r| r.is_string())
        });
        return if ok {
            Ok(())
        } else {
            Err("module.<id>.revoked is {version, reason} or null".into())
        };
    }
    if let Some(id) = rest.strip_suffix(".failed") {
        if id.is_empty() {
            return Err("module.<id>.failed needs an id".into());
        }
        return match value.as_str() {
            _ if value.is_null() => Ok(()),
            Some("launch") => Ok(()),
            _ => Err("module.<id>.failed is \"launch\" or null".into()),
        };
    }
    Ok(())
}

/// `channel.open` (C → H): the channel handshake's first half.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChannelOpen {
    pub module: String,
    pub channel: String,
}

/// The `channel.open` result: the pipe to connect to and the nonce to present.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChannelOpened {
    pub pipe: String,
    pub nonce: String,
    /// (v1.10, #1092) The provider's process id, when the hub knows it: the consumer checks
    /// that the pipe's server is that process (`GetNamedPipeServerProcessId`) before it sends
    /// the nonce, as a module checks `HIDEOUT_HUB_PID` (§7.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

/// `channel.create` (H → M): the provider makes the pipe for `consumer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChannelCreate {
    pub channel: String,
    pub consumer: String,
    pub nonce: String,
    /// (v1.10, #1092) The consumer's process id, when the hub knows it: the provider admits
    /// only that process (`GetNamedPipeClientProcessId`) before it reads the nonce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer_pid: Option<u32>,
    /// (v1.10, #1092) The consumer's AppContainer SID, when it runs in one (§7.7): the pipe
    /// lets that SID in with client rights and carries a Low label, and nothing else changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer_sid: Option<String>,
    /// (v1.33) The panel whose stream node asks, when the hub's panel host is the consumer. A
    /// provider may ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<String>,
    /// (v1.33) The id of that node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
}

/// The method name of [`ChannelClosed`] (v1.24).
pub const CHANNEL_CLOSED: &str = "channel.closed";

/// `channel.closed` (H -> M notification, section 8.4, v1.24): the consumer a `channel.create`
/// named may no longer hold `channel`. The provider closes every pipe of that channel it made
/// for that consumer, connected or still waiting, and makes no new one from the same
/// `channel.create`. Frames never pass through the hub, so only the provider can end the
/// stream. Sent when a handed-out channel may no longer be held: the consumer may no longer
/// open it, or (v1.25) the provider may no longer offer it. A provider with no such pipe
/// ignores it. It grants nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChannelClosed {
    pub channel: String,
    /// The consumer's process id, as `channel.create` gave it; absent when that had none
    /// (then: the pipes made without one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer_pid: Option<u32>,
    /// Why: `"revoked"` (the user took the permission away). A reason the provider doesn't
    /// know is treated the same.
    pub reason: String,
}

/// `modules.enable`, `modules.disable`, `modules.reload`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModuleIdParams {
    pub id: String,
}

fn typed<T: DeserializeOwned>(params: &serde_json::Value) -> Result<(), String> {
    T::deserialize(params)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Checks a request's or notification's params against §8.8. Methods not in §8.8 (provider
/// methods, Foxglove API v1 methods) pass.
pub fn check_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    match method {
        "initialize" if params.get("client").is_some() => typed::<InitializeTool>(params),
        "initialize" => typed::<InitializeModule>(params),
        "module.register" => typed::<ModuleRegister>(params),
        "module.ready" => typed::<ModuleReady>(params),
        "module.drain" => typed::<ModuleDrain>(params),
        "ui.register" => typed::<crate::panel::Register>(params),
        "ui.patch" => typed::<UiPatch>(params),
        "ui.event" => typed::<UiEvent>(params),
        "ui.asset.put" => typed::<UiAssetPut>(params),
        "ui.window.open" => typed::<UiWindowOpen>(params),
        "ui.badge" => {
            let b = UiBadge::deserialize(params).map_err(|e| e.to_string())?;
            match (b.badge, b.count) {
                (Badge::Count, Some(n)) if n >= 1 => Ok(()),
                (Badge::Count, _) => Err("badge count needs count >= 1".into()),
                (_, None) => Ok(()),
                (_, Some(_)) => Err("count goes with badge \"count\" only".into()),
            }
        }
        "ui.visibility" => typed::<UiVisibility>(params),
        "ui.activity" => typed::<UiActivity>(params),
        // Child pages (§5.10, v1.33). A list's ids, marks and caps are checked too.
        "ui.children" => {
            let list = UiChildren::deserialize(params).map_err(|e| e.to_string())?;
            crate::children::accept(list)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        "ui.child.open" => typed::<UiChildOpen>(params),
        "ui.child.set" => typed::<UiChildSet>(params),
        // A row's action, confirmed (§5.10, v1.38).
        "ui.child.action" => typed::<UiChildAction>(params),
        "ui.child.gone" => typed::<UiChildGone>(params),
        "action.invoke" => typed::<ActionInvoke>(params),
        "settings.set" => typed::<SettingsSet>(params),
        "hub.notify" => typed::<HubNotify>(params),
        MODULE_LOG => typed::<ModuleLog>(params),
        "channel.open" => typed::<ChannelOpen>(params),
        "channel.create" => typed::<ChannelCreate>(params),
        // A consumer lost a channel it was handed (section 8.4, v1.24).
        CHANNEL_CLOSED => typed::<ChannelClosed>(params),
        "modules.enable" | "modules.disable" | "modules.reload" => typed::<ModuleIdParams>(params),
        // The host services (§8.10, §8.11, v1.12).
        "net.open" => typed::<crate::services::NetOpen>(params),
        "net.send" => typed::<crate::services::NetSend>(params),
        "net.close" => typed::<crate::services::NetStream>(params),
        "net.data" => typed::<crate::services::NetData>(params),
        "net.accepted" => typed::<crate::services::NetAccepted>(params),
        "net.closed" => typed::<crate::services::NetClosed>(params),
        "audio.inputs.set_mute" => typed::<crate::services::SetMute>(params),
        // The app watch (§8.12, v1.13).
        "apps.watch" => typed::<crate::services::AppsWatch>(params),
        "app.window.appeared" | "app.window.closed" => typed::<crate::services::AppWindows>(params),
        // Lease end (§8.5, v1.3; the id rule v1.14).
        "lease.closed" => typed::<crate::lease::LeaseClosed>(params),
        // A provider's own Resume (§8.5, v1.17).
        crate::lease::LEASE_END => typed::<crate::lease::LeaseEnd>(params),
        // A provider's own callers' names (§8.8, v1.21).
        crate::lease::LEASE_HOLDERS => typed::<crate::lease::LeaseHolders>(params),
        // An Allow widened a running module's grants (section 8.8, v1.22).
        MODULE_GRANTS => typed::<ModuleGrants>(params),
        // Demand for a module's facts (section 8.8, v1.20).
        FACTS_DEMAND => typed::<FactsDemand>(params),
        // Bring a module's page to the front (section 8.8, v1.19).
        HUB_SHOW => typed::<HubShow>(params),
        _ => Ok(()),
    }
}

/// What a JSON-RPC 2.0 message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Request,
    Notification,
    Result,
    Error,
}

/// Checks the JSON-RPC 2.0 envelope (§8.1) and, for calls, the §8.8 params.
pub fn check_message(msg: &serde_json::Value) -> Result<Shape, String> {
    let obj = msg.as_object().ok_or("a message is an object")?;
    if obj.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        return Err("jsonrpc must be \"2.0\"".into());
    }
    let id_ok = obj
        .get("id")
        .is_some_and(|i| i.is_number() || i.is_string() || i.is_null());
    if let Some(method) = obj.get("method") {
        let method = method.as_str().ok_or("method is a string")?;
        let empty = serde_json::Value::Object(Default::default());
        check_params(method, obj.get("params").unwrap_or(&empty))
            .map_err(|e| format!("{method}: {e}"))?;
        return Ok(if obj.contains_key("id") {
            if !id_ok {
                return Err("bad id".into());
            }
            Shape::Request
        } else {
            Shape::Notification
        });
    }
    if !id_ok {
        return Err("a response has an id".into());
    }
    match (obj.get("result"), obj.get("error")) {
        (Some(_), None) => Ok(Shape::Result),
        (None, Some(e)) if e.get("code").is_some_and(|c| c.is_i64()) => Ok(Shape::Error),
        _ => Err("a response has exactly one of result and error (with an integer code)".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_launch_fact_has_four_keys_and_an_exit_only_once_stopped() {
        let key = "module.org.example.web.launch.web";
        for ok in [
            json!(null),
            json!({"state": "starting", "since": "14:02", "exit": null, "by": "you"}),
            json!({"state": "running", "since": "14:02", "exit": null, "by": "hideout"}),
            json!({"state": "stopped", "since": "14:02", "exit": 3, "by": "you"}),
            json!({"state": "stopped", "since": "14:02", "exit": null, "by": "hideout"}),
        ] {
            assert!(check_hub_fact(key, &ok).is_ok(), "{ok}");
        }
        for bad in [
            json!("running"),
            json!({"state": "running", "since": "14:02", "by": "you"}),
            json!({"state": "running", "since": "14:02", "exit": null, "by": "you", "pid": 4}),
            json!({"state": "running", "since": "", "exit": null, "by": "you"}),
            json!({"state": "running", "since": "14:02", "exit": 0, "by": "you"}),
            json!({"state": "gone", "since": "14:02", "exit": null, "by": "you"}),
            json!({"state": "stopped", "since": "14:02", "exit": -1, "by": "you"}),
            json!({"state": "stopped", "since": "14:02", "exit": null, "by": "app"}),
        ] {
            assert!(check_hub_fact(key, &bad).is_err(), "{bad}");
            // An entry named like a fact of the module is held to one of the two shapes.
            assert!(
                check_hub_fact("module.org.example.web.launch.restart", &bad).is_err(),
                "{bad}"
            );
        }
        let restart = json!({"delay_s": 4, "crash": 3, "of": 5});
        assert!(check_hub_fact("module.org.example.launch.restart", &restart).is_ok());
        let kept = json!({"state": "running", "since": "14:02", "exit": null, "by": "you"});
        assert!(check_hub_fact("module.org.example.web.launch.restart", &kept).is_ok());
    }

    #[test]
    fn badge_and_visibility_params() {
        for ok in [
            json!({"panel": "p", "badge": "none"}),
            json!({"panel": "p", "badge": "attention"}),
            json!({"panel": "p", "badge": "dirty"}),
            json!({"panel": "p", "badge": "count", "count": 3}),
        ] {
            assert!(check_params("ui.badge", &ok).is_ok(), "{ok}");
        }
        for bad in [
            json!({"panel": "p", "badge": "count"}),
            json!({"panel": "p", "badge": "count", "count": 0}),
            json!({"panel": "p", "badge": "red"}),
            json!({"badge": "dirty"}),
            json!({"panel": "p", "badge": "dirty", "count": 2}),
        ] {
            assert!(check_params("ui.badge", &bad).is_err(), "{bad}");
        }
        for state in ["visible", "hidden", "closed"] {
            assert!(check_params("ui.visibility", &json!({"panel": "p", "state": state})).is_ok());
        }
        assert!(check_params("ui.visibility", &json!({"panel": "p", "state": "gone"})).is_err());
        // `ui.activity` (v1.46): a kind of focus or typing, and nothing else (no text, no length).
        for kind in ["focus", "typing"] {
            let ok = json!({"panel": "p", "node": "n", "kind": kind});
            assert!(check_params("ui.activity", &ok).is_ok(), "{kind}");
        }
        for bad in [
            json!({"panel": "p", "node": "n", "kind": "key"}),
            json!({"panel": "p", "node": "n"}),
            json!({"panel": "p", "kind": "focus"}),
            json!({"panel": "p", "node": "n", "kind": "typing", "text": "hi"}),
            json!({"panel": "p", "node": "n", "kind": "typing", "length": 2}),
        ] {
            assert!(check_params("ui.activity", &bad).is_err(), "{bad}");
        }
    }

    /// (v1.51) `from` round-trips, is left off the wire when absent, and carries nothing but the
    /// two ids.
    #[test]
    fn ui_child_open_from_round_trips() {
        let open = UiChildOpen {
            panel: "chat".into(),
            new: Some(true),
            group: Some("fox-den".into()),
            from: Some(ChildFrom {
                panel: "chat.c1".into(),
                node: "go".into(),
            }),
        };
        let wire = serde_json::to_value(&open).unwrap();
        assert_eq!(
            wire,
            json!({"panel": "chat", "new": true, "group": "fox-den",
                   "from": {"panel": "chat.c1", "node": "go"}})
        );
        assert_eq!(
            serde_json::from_value::<UiChildOpen>(wire.clone()).unwrap(),
            open
        );
        assert!(check_params("ui.child.open", &wire).is_ok());
        let plain = UiChildOpen { from: None, ..open };
        assert!(serde_json::to_value(&plain).unwrap().get("from").is_none());
        // A 1.50 message (no `from`) still parses.
        let old: UiChildOpen =
            serde_json::from_value(json!({"panel": "chat", "new": true})).unwrap();
        assert_eq!(old.from, None);
    }

    /// Old-module compatibility (§8.1, unknown fields in messages are ignored): a reader written
    /// for 1.50, whose `ui.child.open` has only `{panel, new?, group?}`, takes a 1.51 call with
    /// `from` (and an unknown key inside it) and reads the same call.
    #[test]
    fn an_app_that_ignores_from_still_reads_the_call() {
        #[derive(Debug, PartialEq, serde::Deserialize)]
        struct Open150 {
            panel: String,
            #[serde(default)]
            new: Option<bool>,
            #[serde(default)]
            group: Option<String>,
        }
        let call = json!({"panel": "chat", "new": true, "group": "fox-den",
            "from": {"panel": "chat.c1", "node": "go", "later": 1}});
        let old: Open150 = serde_json::from_value(call.clone()).unwrap();
        assert_eq!(
            old,
            Open150 {
                panel: "chat".into(),
                new: Some(true),
                group: Some("fox-den".into())
            }
        );
        // This crate's own type drops the unknown key inside `from` as well.
        let new: UiChildOpen = serde_json::from_value(call).unwrap();
        let from = new.from.unwrap();
        assert_eq!((from.panel.as_str(), from.node.as_str()), ("chat.c1", "go"));
    }

    /// `from` is two opaque strings: a hostile value is only text to the contract. What may be
    /// sent as `from.node` is decided by [`crate::children::from_node_ok`], which no path rule
    /// feeds.
    #[test]
    fn a_hostile_from_is_only_text() {
        let hostile = [
            r"\?\C:\Windows".to_string(),
            r"\server\share\..\x".to_string(),
            "a\u{7}b".to_string(),
            "x".repeat(300_000),
        ];
        for text in hostile {
            let call = json!({"panel": "chat", "new": true,
                "from": {"panel": text.clone(), "node": text.clone()}});
            let open: UiChildOpen = serde_json::from_value(call).unwrap();
            let from = open.from.unwrap();
            assert_eq!((from.panel, from.node), (text.clone(), text));
        }
        // `from` is an object of strings: a path or a number in its place is refused.
        for bad in [
            json!(r"C:\x"),
            json!(7),
            json!({"panel": "a"}),
            json!({"panel": 1, "node": "b"}),
        ] {
            let call = json!({"panel": "chat", "new": true, "from": bad});
            assert!(check_params("ui.child.open", &call).is_err(), "{call}");
        }
        use crate::children::from_node_ok;
        assert!(from_node_ok("go") && from_node_ok(&"x".repeat(128)));
        for bad in [
            "",
            "a\u{7}",
            "a\nb",
            "\u{85}",
            "a\u{202e}b",
            "a\u{200b}",
            "a\u{2066}",
            &"x".repeat(129),
        ] {
            assert!(!from_node_ok(bad), "{bad:?}");
        }
        // Odd printable text is an id and nothing more: no path is read from it.
        assert!(from_node_ok(r"\?\C:\x"));
    }

    #[test]
    fn module_log_params() {
        assert!(check_params(MODULE_LOG, &json!({"line": "engine: x"})).is_ok());
        for bad in [
            json!({}),
            json!({"line": 3}),
            json!({"line": "x", "level": "error"}),
        ] {
            assert!(check_params(MODULE_LOG, &bad).is_err(), "{bad}");
        }
    }
}
