// SPDX-License-Identifier: MIT
//! The supervisor's decisions with no I/O (contract §7.5, §7.7 to §7.9): events in, [`Cmd`]s out,
//! the clock passed in. The driver ([`crate::driver`]) carries the commands out with Job Objects,
//! the registry and the router.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use hideout_registry::Kept;
use serde_json::{json, Value};

use crate::instances::Left;
use crate::words;

/// Fixed backoff steps (§7.7, v1.1) for the 1st to 7th restart in a run; 60 s after that.
pub const BACKOFF: [u64; 7] = [1, 2, 4, 8, 16, 32, 60];
/// Crashes in [`WINDOW`] that stop a module (§7.7).
pub const CRASH_LIMIT: usize = 5;
/// The crash window (§7.7) and the automatic-rollback window after an update (§7.8).
pub const WINDOW: Duration = Duration::from_secs(600);
/// A module that doesn't send `module.ready` within this long of its start crashed (§7.5).
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a module keeps running without a hub (§7.9): the hub waits as long for a module it
/// takes back before it starts it fresh.
pub const GRACE: Duration = Duration::from_secs(30);
/// After the pipe closes, how long the process has to exit by itself before it counts as a
/// crash and is ended (a clean exit closes the pipe first). Fallback only: the exit event ends
/// the wait.
pub const EXIT_AFTER_PIPE: Duration = Duration::from_secs(5);
/// The exit code of a planned exit (§7.7, #1143 P7), from the contract crate.
pub use hideout_contract::PLANNED_EXIT_CODE;
/// The wait before a planned exit's restart.
pub const PLANNED_DELAY: Duration = Duration::from_secs(2);
/// How long a planned exit's restart waits for the processes the module left in its job (the
/// update installer's helper, #1159) before it restarts anyway.
pub const HELPER_WAIT_CAP: Duration = Duration::from_secs(60);
/// Planned exits in [`WINDOW`] the supervisor accepts without counting them. A module's own
/// budget (3 in 10 minutes for the GPU reset) is under this, so an honest module never reaches
/// it; one that exits with the code in a loop is counted as crashing from the next exit on.
pub const PLANNED_LIMIT: usize = 6;
/// Rebuild restarts (an enrolled dev app's new build, R3) in [`WINDOW`] the supervisor takes
/// up. Past it the new build waits for the next start: a file rewritten in a loop cannot spin
/// restarts.
pub const REBUILD_LIMIT: usize = 20;
/// Lines of history kept per module for Copy diagnostics (oldest dropped first).
pub const HISTORY: usize = 32;

/// The delay before restart number `n` (1-based) in a run.
pub fn backoff(n: u32) -> Duration {
    let i = (n.max(1) as usize - 1).min(BACKOFF.len() - 1);
    Duration::from_secs(BACKOFF[i])
}

/// A module's state (§7.8). The ids are what the fact `module.<id>.state` carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Disabled.
    Off,
    /// Enabled, not running, waiting for an activation event (§4.6), or stopped by its own
    /// clean exit. No fact: nothing is wrong.
    Idle,
    Starting,
    Running,
    Restarting,
    CrashStopped,
    InstallFailed,
    /// Its publisher withdrew the installed version (a catalog revoked it, §12.4): stopped, not
    /// started again until another version is installed or gone back to (§7.8 v1.9, #1026).
    Revoked,
    /// Running, but a module it needs (`requires` or a `channel.open:` provider, §4.4) is
    /// down: "Waiting for <root>" (§7.8). Nothing is restarted or stopped for it.
    Waiting,
    /// Its manifest's `hub` isn't served by this hub (§7.8): not started until Hideout is
    /// updated or the previous version is gone back to.
    NeedsHub,
    /// The panel guard's breadcrumb rule (§5.5): two hub restarts while drawing its panel.
    /// Not started until Start again or Go back.
    Quarantined,
    /// A planned swap (§7.6): drain answered done; the new instance is starting.
    Updating,
    /// An update waits because drain answered busy (§7.6): Force or Not now.
    UpdateBusy,
    /// An update that adds permissions waits for Review (§6.4); the old version keeps running.
    UpdateWaiting,
}

fn s_idle_now(p: &Policy, id: &str) -> bool {
    p.slots.get(id).is_some_and(|s| s.state == State::Idle)
}

impl State {
    pub fn id(self) -> Option<&'static str> {
        Some(match self {
            State::Off => "off",
            State::Idle => return None,
            State::Starting => "starting",
            State::Running => "running",
            State::Restarting => "restarting",
            State::CrashStopped => "crash-stopped",
            State::InstallFailed => "install-failed",
            State::Revoked => "revoked",
            State::Waiting => "waiting",
            State::NeedsHub => "needs-hub",
            State::Quarantined => "quarantined",
            State::Updating => "updating",
            State::UpdateBusy => "update-busy",
            State::UpdateWaiting => "update-waiting",
        })
    }

    /// Down for its dependents (§4.4 "provider gone"): they read Waiting for it. A module
    /// starting, updating or waiting for a call (idle) is not down.
    pub fn down(self) -> bool {
        matches!(
            self,
            State::Off
                | State::Restarting
                | State::CrashStopped
                | State::InstallFailed
                | State::Revoked
                | State::NeedsHub
                | State::Quarantined
        )
    }
}

/// What happened, as the driver saw it.
#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    /// A module the hub knows: its display name and whether it starts at enable / hub start.
    Known {
        id: String,
        name: String,
        enabled: bool,
        at_enable: bool,
        previous: Option<String>,
    },
    /// The driver started instance `instance` (after [`Cmd::Launch`]).
    Started {
        id: String,
        instance: u64,
    },
    /// Processes the exited instance left in its job (an update installer's helper) still run:
    /// a planned exit's restart waits for [`Ev::HelperDone`], at most [`HELPER_WAIT_CAP`].
    HelperRunning {
        id: String,
        instance: u64,
    },
    /// The job of instance `instance` is empty now: the held restart goes ahead.
    HelperDone {
        id: String,
        instance: u64,
    },
    /// The launch failed before a process ran (the file check, the exe missing).
    LaunchFailed {
        id: String,
        reason: String,
    },
    /// The program the registration points to isn't there (an adopted install that moved or was
    /// uninstalled): "<Name> isn't installed on this PC — it was registered from <path>".
    NotInstalled {
        id: String,
        path: String,
    },
    /// An adopted module's `initialize` said another version than its registration (follows
    /// [`Ev::Refused`]): "<Name> is version X but was registered as Y — register it again".
    VersionMismatch {
        id: String,
        said: Option<String>,
        registered: String,
    },
    /// After a hub restart: a recorded instance still runs and passed the pid and exe-hash
    /// check (§7.9). It has [`GRACE`] to reconnect.
    Adopted {
        id: String,
        instance: u64,
    },
    /// A look at the copy of `id` left from before a hub restart (#1534): why it stays on
    /// record, or `None` when nothing of it runs. A hub restart says so before [`Ev::Known`];
    /// later it answers [`Cmd::CheckEarlier`].
    Earlier {
        id: String,
        why: Option<Left>,
    },
    /// After a hub restart: an app that should run couldn't be taken back and was ended
    /// (#1534). Comes before [`Ev::Known`]; the row of its next start says so.
    Relaunched {
        id: String,
    },
    /// After a hub restart: an app the driver is taking back (#1748). Comes before
    /// [`Ev::Known`], which then starts no second instance and says nothing of the row; the
    /// [`Ev::Adopted`] that follows gives it its state. The app keeps its own start rule, so an
    /// exit later is restarted as one this hub started.
    Taking {
        id: String,
    },
    /// A turn-off whose save failed (#1553): stopped as by [`Ev::Disable`], and
    /// `module.<id>.off` says why before the state reads off.
    DisableUnsaved {
        id: String,
        why: words::OffUnsaved,
    },
    /// What the driver found of an app's saved Off. `Some`: it isn't saved (a failed hand-over
    /// or removal). `None`: it is saved, or the app left the list.
    SavedBack {
        id: String,
        failed: Option<words::OffUnsaved>,
    },
    /// `module.ready` (§7.5).
    Ready {
        id: String,
    },
    /// The process of `instance` ended with `code`.
    Exited {
        id: String,
        instance: u64,
        code: i64,
    },
    /// The module's router connection ended.
    PipeGone {
        id: String,
    },
    /// The router closed its connection for a wire fault (`rpc.frame-too-large`, §8.1 v1.2).
    Fault {
        id: String,
    },
    /// The router refused its `initialize`: the pid or exe hash didn't match (§7.5).
    Refused {
        id: String,
    },
    /// An activation event for it (§4.6): a call, a shown panel, a fact.
    Activate {
        id: String,
    },
    /// "Start again" (the count starts fresh).
    StartAgain {
        id: String,
    },
    /// "Start with default settings" (§7.8).
    StartDefaults {
        id: String,
    },
    /// "Go back to <previous>" (the ladder's third step): roll back, then start.
    GoBack {
        id: String,
    },
    /// What the registry says of the version kept of `id` ([`Kept`], §7.8), read at an event.
    Kept {
        id: String,
        kept: Option<Kept>,
    },
    /// The answer to [`Cmd::RollBack`]: the version was gone back to, or it was refused.
    RolledBack {
        id: String,
        ok: bool,
    },
    /// An update from `previous` to `version` finished.
    Updated {
        id: String,
        version: String,
        previous: String,
    },
    /// The module is on (Turn on, or the user's Allow that turns it on). From `off` it starts as
    /// before; from `install-failed` / `crash-stopped` it starts as Start again does (UX cut 2:
    /// an Allow means running, so the user does not press Start again).
    Enable {
        id: String,
    },
    /// A launch was refused only because the user's OK is missing (the app file is new or moved
    /// since it was allowed): `install-failed`, worded "Waits for your OK", not a crash.
    NeedsOk {
        id: String,
    },
    Disable {
        id: String,
    },
    /// **Start normally** (§7.10): safe mode ends and every enabled module that starts at
    /// enable starts now, without a hub restart.
    StartNormally,
    /// An accepted catalog revoked the installed `version` (§12.4; found at a launch, at hub
    /// start or when a catalog is accepted). `go_back` is the kept previous version that isn't
    /// withdrawn itself, for "Go back to <version>". The router has already ended its leases.
    Revoked {
        id: String,
        version: String,
        go_back: Option<String>,
    },
    /// The installed version is no longer withdrawn: another one was installed, or the catalog
    /// no longer revokes it. It starts as an enabled module does.
    Cleared {
        id: String,
    },
    /// **Check for updates** on the withdrawn card: the check starts ([`Cmd::CheckUpdates`]).
    Check {
        id: String,
    },
    /// The check ended: `reached` the source or not. A newer version that isn't withdrawn comes
    /// as [`Ev::Cleared`] (the update path), not here.
    Checked {
        id: String,
        reached: bool,
    },
    /// A round of finding the module that breaks Hideout (§7.10, #1033): in safe mode only
    /// these modules start (`None`: none, the search is over). The ones running that aren't in
    /// it stop for the session; nothing saved changes.
    Round {
        on: Option<BTreeSet<String>>,
    },
    /// The modules `id` needs (§4.4): its `requires` ids and the modules its `channel.open:`
    /// permissions name. The root-cause graph for Waiting (§7.8).
    Depends {
        id: String,
        on: BTreeSet<String>,
    },
    /// The launch found that its manifest's `hub` isn't served (`manifest.hub`, §7.8).
    NeedsHub {
        id: String,
    },
    /// The panel host started its panels quarantined (§5.5 breadcrumb rule).
    Quarantine {
        id: String,
    },
    /// The update step installed `version` beside the running `previous` (§7.4). `asks`: the
    /// permissions it adds, in plain words (`None`: it adds none).
    UpdateStaged {
        id: String,
        version: String,
        previous: String,
        asks: Option<String>,
    },
    /// **Review** on Update waiting for you, approved (the grants are already recorded).
    Review {
        id: String,
    },
    /// **Not now** on Update waiting for you or Update ready: the old version keeps running.
    NotNow {
        id: String,
    },
    /// **Force** on Update ready.
    Force {
        id: String,
    },
    /// The answer to [`Cmd::Drain`]: `busy` with its reason, or done (`None`). An error answer
    /// (no drain handler, disconnected, timed out) counts as done.
    Drained {
        id: String,
        busy: Option<String>,
    },
    /// `module.idle` (§7.6): the work a busy drain waited for has ended.
    Idle {
        id: String,
    },
    /// An enrolled dev app's new build settled and the driver's gate passed (enrolment, dev
    /// mode, the carry would hold). The running copy is stopped by a planned exit and the new
    /// build starts; the launch check still runs before it does (R3).
    Rebuilt {
        id: String,
    },
    /// **Restart** on the row of a running app whose rebuilds are kept. The driver already ran
    /// the whole start check and pinned the program. The running copy is stopped by a planned
    /// exit and the program starts again; nothing counts as a crash.
    RestartByHand {
        id: String,
    },
    /// A **Restart** press whose start check failed: `line` shows under the row while the app
    /// keeps running (`module.<id>.restart_refused`). `None` takes the line away.
    RestartRefused {
        id: String,
        line: Option<String>,
    },
    /// A turn-off changed how the app is contained (#1451). What runs of it was started as it
    /// was allowed before: it is ended and started again as it is allowed now, at once (never
    /// held for a game). `instance: Some` is the driver's check right after a start and counts
    /// for that instance only; `None` is the turn-off itself, answered with [`Cmd::Applied`].
    Reapply {
        id: String,
        instance: Option<u64>,
    },
    /// A turn-off that changes how the app is contained could not be recorded (#1451): what
    /// runs of it is ended and nothing starts it again. It never keeps running as it was
    /// allowed before; the row says it is stopped, with Start again.
    StopUnapplied {
        id: String,
    },
}

/// How a turn-off that changes an app's containment came to apply ([`Cmd::Applied`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// Nothing of the app ran: it starts as it is allowed now at its next start.
    NotRunning,
    /// The app was ended and a new instance of it runs.
    Restarted,
    /// The app was ended and could not be started again: it is stopped.
    Stopped,
}

/// What a running app's waiting update restarts it on ([`Policy::staged_update`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staged {
    /// The user's **Review**: nothing restarts the app before it.
    OnReview,
    /// Nothing more of the user: the swap restarts it, now or once it is idle.
    OnItsOwn,
}

/// Where a waiting update is (§7.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Update waiting for you: Review or Not now.
    Review,
    /// Not now: the old version keeps running; the next start runs the new one.
    Deferred,
    /// `module.drain` sent.
    Draining,
    /// `module.drain` sent again by Force: the swap goes on whatever it answers.
    Forced,
    /// Drain answered busy: waits for `module.idle` or Force (never a timer, UX6).
    Busy,
    /// The old instance was asked to exit; the new one starts on its exit.
    Swapping,
}

#[derive(Clone, Debug)]
struct Update {
    asks: Option<String>,
    phase: Phase,
    /// The version that runs staged again (`version == previous`: the lab's stand-in update,
    /// #1096): nothing to go back to, so no `previous`, update time or automatic rollback.
    restage: bool,
}

/// What the driver must do.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// Check the files, then start the module in a new Job Object; answer with
    /// [`Ev::Started`] or [`Ev::LaunchFailed`].
    Launch { id: String },
    /// End everything the module started: its instance's Job Object (all its processes) and
    /// what its ended instances left running. Safe to send when nothing of it runs.
    Kill { id: String },
    /// End one instance of the module, and only if it is the one still live: an instance that
    /// arrived for a module that may not run, or one that ends without the module being
    /// stopped (a fault, a timeout, Start again). A later instance, and what an earlier one
    /// left running, are left alone.
    KillInstance { id: String, instance: u64 },
    /// Publish a hub fact (`null` removes it).
    Publish { key: String, value: Value },
    /// Show a notification (§7.7: once per module per sign-in).
    Notify {
        id: String,
        title: String,
        body: String,
        actions: Vec<String>,
    },
    /// Rename the settings folder to `settings.bad-<time>` (§7.8); comes right before its
    /// [`Cmd::Launch`], once no instance runs.
    ResetSettings { id: String },
    /// Go back to the previous version (§7.8); answer with [`Ev::RolledBack`]. Nothing starts
    /// before the answer.
    RollBack { id: String },
    /// Fetch the module's source's catalog now (one fetch, no retry loop) and answer with
    /// [`Ev::Cleared`] or [`Ev::Checked`] (#1026).
    CheckUpdates { id: String },
    /// Remember that the withdrawal of `id@version` was notified, in the hub's own state, so
    /// no later sign-in notifies it again (decision 3, 11/10).
    RememberNotified { id: String, version: String },
    /// Send `module.drain {reason}` (§7.6): `"update"`, or `"force"` after Force. Answer with
    /// [`Ev::Drained`].
    Drain { id: String, force: bool },
    /// Send `module.exit` (§7.6): the old instance finishes and exits; its exit starts the new
    /// one. Ended through its job after [`EXIT_AFTER_PIPE`] if it doesn't.
    Exit { id: String },
    /// The answer to [`Ev::Reapply`], once per restart: [`Applied::NotRunning`] with the event
    /// itself, the other two when the restart's outcome is known.
    Applied { id: String, how: Applied },
    /// A copy from before may still run, so nothing starts (#1534): look at it once, end it if
    /// it is the recorded process, and answer with [`Ev::Earlier`].
    CheckEarlier { id: String },
}

#[derive(Debug)]
struct Slot {
    name: String,
    state: State,
    enabled: bool,
    at_enable: bool,
    previous: Option<String>,
    /// Whether the kept version can be gone back to, as last read (§7.8).
    kept: Option<Kept>,
    /// A rollback asked for and not answered yet.
    rolling: Option<Rolling>,
    instance: u64,
    /// The current instance's end was already handled (crash counted or clean stop).
    ended: bool,
    crashes: VecDeque<Instant>,
    /// Planned exits (§7.7, #1143 P7) in the window; not crashes, but bounded by [`PLANNED_LIMIT`].
    planned: VecDeque<Instant>,
    /// Rebuild restarts in the window, bounded by [`REBUILD_LIMIT`].
    rebuilds: VecDeque<Instant>,
    /// The "held: too many" line is written once per full window, not at every build.
    rebuild_held_noted: bool,
    /// A rebuild restart is under way: the next Running says so (`module.<id>.rebuilt`).
    rebuilt_restart: bool,
    /// `module.<id>.rebuilt` is published now; the next state other than Running clears it.
    rebuilt_shown: bool,
    /// The instance was ended to apply a turn-off (#1451) and the next one has not started yet.
    applying: bool,
    /// The instance that runs was started to apply a turn-off: the next Running says so
    /// (`module.<id>.restarted`). Never set together with `rebuilt_restart`: the later cause
    /// is the one the row names.
    applied_restart: bool,
    /// `module.<id>.restarted` is published now; the next state other than Running clears it.
    applied_shown: bool,
    /// The app was ended because it couldn't be taken back (#1534) and its next start has not
    /// run yet: that Running says so (`module.<id>.relaunched`). A later cause replaces it.
    relaunch: bool,
    /// `module.<id>.relaunched` is published now; the next state other than Running clears it.
    relaunch_shown: bool,
    /// A **Restart** press is under way: the next Running says so
    /// (`module.<id>.hand_restarted`). A later cause replaces it.
    hand_restart: bool,
    /// `module.<id>.hand_restarted` is published now; the next state other than Running clears it.
    hand_shown: bool,
    /// `module.<id>.restart_refused` is published now; any change of state clears it.
    refused_shown: bool,
    /// A look at the earlier copy is under way (#1534): whether the app starts when the copy
    /// turns out to be gone.
    checking: Option<bool>,
    /// Restarts in this run, for the backoff step.
    run_restarts: u32,
    restart_at: Option<Instant>,
    /// `restart_at` is a planned exit's hold for the module's leftover processes (its cap),
    /// not the usual delay.
    held: bool,
    /// The pending restart follows a planned exit (a crash restart is never held).
    planned_restart: bool,
    ready_by: Option<Instant>,
    /// Taken back after a hub restart: no crash bar, fresh start past this.
    adopt_by: Option<Instant>,
    /// The pipe closed; the process has until then to exit by itself.
    exit_by: Option<Instant>,
    updated_at: Option<Instant>,
    /// The version the update brought, for the rollback note.
    updated_to: String,
    /// Crash stops this sign-in, for the recovery ladder.
    stops: u32,
    /// The last automatic rollback was refused; ends with the next start.
    back_refused: bool,
    /// The launch to run once the current instance is gone.
    then_launch: bool,
    /// Rename the settings folder before the next launch (Start with default settings).
    reset_first: bool,
    /// The installed version its publisher withdrew: it doesn't start (#1026).
    withdrawn: Option<String>,
    /// The version the withdrawn card's Go back names (kept, not withdrawn itself).
    go_back: Option<String>,
    /// The modules it needs (§4.4): `requires` and `channel.open:` providers.
    deps: BTreeSet<String>,
    /// The root module its Waiting names (`module.<id>.waiting`).
    waiting_for: Option<String>,
    /// Its panels are quarantined (§5.5): it doesn't start until Start again or Go back.
    quarantined: bool,
    /// Its manifest needs a newer hub (§7.8): it doesn't start until Go back.
    needs_hub: bool,
    /// An update waiting to be swapped in (§7.6).
    update: Option<Update>,
    /// The last start was asked for (an open, a call, a Turn on) and refused only because the
    /// user's OK was missing ([`Ev::NeedsOk`]). Any other state ends it. For an app that starts
    /// on demand, the start the user asked for then goes ahead once the OK is given (the Turn
    /// on that follows the Allow, or the next open): the launch checks the OK again.
    waits_ok: bool,
}

/// Why a rollback was asked for.
#[derive(Clone, Debug)]
enum Rolling {
    /// By itself, after crashes that followed an update: the version it goes back to.
    Auto(String),
    /// Go back on a stopped, needs-hub or quarantined card.
    Card,
    /// Go back on the withdrawn card.
    Withdrawn,
}

impl Slot {
    /// The kept version Go back may name: not one the last read found unusable.
    fn offered(&self) -> Option<String> {
        self.previous.clone().filter(|p| {
            !matches!(&self.kept,
                Some(Kept::Unlisted(v) | Kept::Unchecked(v) | Kept::Unusable(v)) if v == p)
        })
    }

    /// The kept version that can't be checked now: its source's list isn't loaded.
    fn unchecked(&self) -> Option<String> {
        match &self.kept {
            Some(Kept::Unchecked(v)) if self.previous.as_ref() == Some(v) => Some(v.clone()),
            _ => None,
        }
    }

    /// The recovery ladder's step. After a refused automatic rollback it is at least the Go
    /// back step: the last step without a version to offer, Go back once there is one.
    fn step(&self, has_previous: bool) -> words::Recovery {
        let stops = if self.back_refused {
            self.stops.max(3)
        } else {
            self.stops
        };
        words::Recovery::for_stops(stops, has_previous)
    }

    /// The kept version the app's own source no longer lists.
    fn unlisted(&self) -> Option<String> {
        match &self.kept {
            Some(Kept::Unlisted(v)) if self.previous.as_ref() == Some(v) => Some(v.clone()),
            _ => None,
        }
    }
}

/// The supervisor's state for every module.
#[derive(Debug, Default)]
pub struct Policy {
    slots: BTreeMap<String, Slot>,
    /// Modules already notified this sign-in (§7.7).
    notified: BTreeSet<String>,
    /// Withdrawn versions already notified, `(id, version)`: once per version, ever (seeded
    /// from the hub's state with [`Policy::already_notified`]).
    notified_withdrawn: BTreeSet<(String, String)>,
    /// Safe mode (§7.10): nothing starts by itself.
    pub safe_mode: bool,
    /// The round of a search (§7.10, #1033): in safe mode these modules start anyway.
    pub round: Option<BTreeSet<String>>,
    /// What happened to each module, for Copy diagnostics only (exit codes, crashes, the
    /// ladder steps tried). Never drawn: it holds ids and codes ("Never shown").
    history: BTreeMap<String, VecDeque<(Instant, String)>>,
    /// Apps with a copy from before a hub restart on record (#1534): nothing starts beside it.
    /// Apart from the slots, as the record outlives a removal.
    earlier: BTreeMap<String, Left>,
    /// Apps ended because they couldn't be taken back, until their [`Ev::Known`].
    relaunched: BTreeSet<String>,
    /// Apps being taken back after a hub restart, until their [`Ev::Adopted`] (#1748).
    taking: BTreeSet<String>,
    /// Apps whose `module.<id>.off` is set (#1553): held off whatever a list read says. Apart
    /// from the slots, as an app may have none.
    off_unsaved: BTreeMap<String, words::OffUnsaved>,
}

fn publish(out: &mut Vec<Cmd>, key: String, value: Value) {
    out.push(Cmd::Publish { key, value });
}

impl Policy {
    pub fn new() -> Policy {
        Policy::default()
    }

    /// Safe mode holds `id` back: safe mode is on and `id` is not in the search's round. A
    /// held module starts nothing, also by hand (#1517).
    pub fn held(&self, id: &str) -> bool {
        self.safe_mode && !self.round.as_ref().is_some_and(|r| r.contains(id))
    }

    /// How an update of the running `id` waits to be swapped in (§7.6); `None`: none does.
    /// The state fact reads "running" for some of these, so it can't be asked instead.
    pub fn staged_update(&self, id: &str) -> Option<Staged> {
        let s = self.slots.get(id)?;
        match s.update.as_ref()?.phase {
            // As [`Policy::waiting_update`]: **Review** does nothing once the instance ended.
            Phase::Review | Phase::Deferred => (!s.ended).then_some(Staged::OnReview),
            Phase::Draining | Phase::Forced | Phase::Busy | Phase::Swapping => {
                Some(Staged::OnItsOwn)
            }
        }
    }

    /// `module.<id>.held` (#1517): `true` while held, else null, so a surface hides a button
    /// that would start nothing. Not [`Slot::held`] (a restart held for an installer).
    fn publish_held(&self, id: &str, out: &mut Vec<Cmd>) {
        let held = if self.held(id) {
            json!(true)
        } else {
            Value::Null
        };
        publish(out, format!("module.{id}.held"), held);
    }

    /// The modules **Start normally** would start (enabled, starting at enable, idle): the
    /// search's candidates (#1033). Id and name.
    pub fn startable(&self) -> Vec<(String, String)> {
        self.slots
            .iter()
            .filter(|(_, s)| s.enabled && s.at_enable && s.state == State::Idle)
            .map(|(id, s)| (id.clone(), s.name.clone()))
            .collect()
    }

    /// One line of a module's history (known modules only), [`HISTORY`] kept.
    fn note(&mut self, id: &str, now: Instant, line: String) {
        if !self.slots.contains_key(id) {
            return;
        }
        let h = self.history.entry(id.into()).or_default();
        if h.len() == HISTORY {
            h.pop_front();
        }
        h.push_back((now, line));
    }

    /// The module's history, oldest first: when, and what (state ids, exit codes, steps).
    pub fn history(&self, id: &str) -> Vec<(Instant, String)> {
        self.history
            .get(id)
            .map(|h| h.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// A withdrawal notified before (by an earlier hub): it isn't notified again.
    pub fn already_notified(&mut self, id: &str, version: &str) {
        self.notified_withdrawn.insert((id.into(), version.into()));
    }

    /// The withdrawn version of `id`, while it is withdrawn.
    pub fn withdrawn(&self, id: &str) -> Option<&str> {
        self.slots.get(id).and_then(|s| s.withdrawn.as_deref())
    }

    /// `id` left the inventory (#1054): its slot (state, crashes, a waiting restart) and its
    /// history go, as if the hub had started without it. Answers whether it was known. The
    /// withdrawn versions already notified stay, so a reinstall isn't notified again.
    pub fn forget(&mut self, id: &str) -> bool {
        self.notified.remove(id);
        self.relaunched.remove(id);
        self.taking.remove(id);
        self.off_unsaved.remove(id);
        self.history.remove(id);
        if let Some(r) = self.round.as_mut() {
            r.remove(id);
        }
        self.slots.remove(id).is_some()
    }

    /// The apps whose Off isn't saved (#1553).
    pub fn off_unsaved(&self) -> Vec<String> {
        self.off_unsaved.keys().cloned().collect()
    }

    /// Whether `id`'s Off isn't saved, so a file that still says on doesn't turn it on
    /// (#1553).
    pub fn off_is_unsaved(&self, id: &str) -> bool {
        self.off_unsaved.contains_key(id)
    }

    /// Why `id`'s Off isn't saved, while it isn't.
    pub fn off_unsaved_why(&self, id: &str) -> Option<words::OffUnsaved> {
        self.off_unsaved.get(id).copied()
    }

    fn say_off_unsaved(&mut self, id: &str, why: words::OffUnsaved, out: &mut Vec<Cmd>) {
        self.off_unsaved.insert(id.into(), why);
        publish(out, format!("module.{id}.off"), json!(why.id()));
    }

    fn clear_off_unsaved(&mut self, id: &str, out: &mut Vec<Cmd>) {
        if self.off_unsaved.remove(id).is_some() {
            publish(out, format!("module.{id}.off"), Value::Null);
        }
    }

    /// Off in the policy, with nothing of it left to run or to come.
    fn disable(&mut self, id: &str, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.enabled = false;
        s.restart_at = None;
        s.ready_by = None;
        s.adopt_by = None;
        s.exit_by = None;
        s.then_launch = false;
        s.update = None;
        s.held = false;
        // Sent whether or not an instance is known to run: off leaves nothing of it running,
        // also what an ended instance left behind (#1450).
        s.ended = true;
        out.push(Cmd::Kill { id: id.into() });
        self.set_state(id, State::Off, None, out);
        // A crash restart's countdown ends with it.
        publish(out, format!("module.{id}.restart"), Value::Null);
    }

    /// The ids of every module the policy knows.
    pub fn known(&self) -> Vec<String> {
        self.slots.keys().cloned().collect()
    }

    /// Crash stops this sign-in (the recovery ladder's count).
    pub fn stops(&self, id: &str) -> u32 {
        self.slots.get(id).map_or(0, |s| s.stops)
    }

    pub fn state(&self, id: &str) -> Option<State> {
        self.slots.get(id).map(|s| s.state)
    }

    /// Whether the `Ev::Rebuilt` handled at `now` was taken as a restart of `id`.
    pub fn took_rebuild(&self, id: &str, now: Instant) -> bool {
        self.slots
            .get(id)
            .is_some_and(|s| s.rebuilds.back() == Some(&now))
    }

    /// Whether the policy holds `id` as on (`None`: not known).
    pub fn enabled(&self, id: &str) -> Option<bool> {
        self.slots.get(id).map(|s| s.enabled)
    }

    /// The app's name from its file, as last learnt (`None`: not known).
    pub fn name(&self, id: &str) -> Option<&str> {
        self.slots.get(id).map(|s| s.name.as_str())
    }

    /// Crashes in the window ending at `now`.
    pub fn crashes(&self, id: &str, now: Instant) -> usize {
        self.slots
            .get(id)
            .map(|s| s.crashes.iter().filter(|t| now - **t < WINDOW).count())
            .unwrap_or(0)
    }

    /// When a restarting module starts again.
    pub fn restart_at(&self, id: &str) -> Option<Instant> {
        self.slots.get(id).and_then(|s| s.restart_at)
    }

    /// Whether the restart after `instance`'s planned exit is held for what it left running
    /// (#1159). Only then may those processes run on after the instance ended (#1450).
    pub fn helper_held(&self, id: &str, instance: u64) -> bool {
        self.slots
            .get(id)
            .is_some_and(|s| s.instance == instance && s.held && s.restart_at.is_some())
    }

    /// Whether `id` may have a running instance at all: on, its version not withdrawn, its
    /// panels not quarantined, its hub need met. Safe mode is the caller's to check.
    fn may_run(&self, id: &str) -> bool {
        self.slots
            .get(id)
            .is_some_and(|s| s.enabled && s.withdrawn.is_none() && !s.quarantined && !s.needs_hub)
    }

    /// An instance arrived for a module that may not run (#1450): it is recorded as ended and
    /// stopped, and a row still reading as starting says what holds it instead.
    fn turn_away(&mut self, id: &str, instance: u64, now: Instant, out: &mut Vec<Cmd>) {
        out.push(Cmd::KillInstance {
            id: id.into(),
            instance,
        });
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.instance = instance;
        s.ended = true;
        s.ready_by = None;
        s.adopt_by = None;
        s.exit_by = None;
        let (enabled, withdrawn, blocked) = (
            s.enabled,
            s.withdrawn.is_some(),
            s.quarantined || s.needs_hub,
        );
        // A restart to apply a turn-off (#1451) that is turned away never reads as restarting.
        let unsettled = s.applying
            || matches!(
                s.state,
                State::Starting | State::Updating | State::Running | State::Waiting
            );
        self.note(
            id,
            now,
            format!("instance {instance} stopped: it may not run"),
        );
        if !unsettled {
            self.applied(id, Applied::Stopped, out);
            return;
        }
        if !enabled {
            self.set_state(id, State::Off, None, out);
        } else if withdrawn {
            self.show_withdrawn(id, out);
        } else if blocked {
            self.show_blocked(id, out);
        } else {
            self.set_state(id, State::Idle, None, out);
        }
    }

    /// The current instance number of `id` (0 before its first start).
    pub fn instance(&self, id: &str) -> u64 {
        self.slots.get(id).map(|s| s.instance).unwrap_or(0)
    }

    /// The earliest timer: a restart, a ready deadline, an adoption grace, a pipe-close wait.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.slots
            .values()
            .flat_map(|s| [s.restart_at, s.ready_by, s.adopt_by, s.exit_by])
            .flatten()
            .min()
    }

    fn set_state(&mut self, id: &str, state: State, reason: Option<String>, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.state = state;
        // Set again by `Ev::NeedsOk` after its own state change; any other state ends it.
        s.waits_ok = false;
        // A look at an earlier copy belongs to the "Checking" row: any other state ends it.
        if state != State::InstallFailed {
            s.checking = None;
        }
        if state != State::Waiting && s.waiting_for.take().is_some() {
            publish(out, format!("module.{id}.waiting"), Value::Null);
        }
        publish(
            out,
            format!("module.{id}.state"),
            state.id().map_or(Value::Null, |v| json!(v)),
        );
        publish(
            out,
            format!("module.{id}.reason"),
            reason.map_or(Value::Null, Value::String),
        );
        // After the state, so a stopped app never reads as plain Off in between (#1553).
        if state != State::Off {
            self.clear_off_unsaved(id, out);
        }
        // R4: the row's "Rebuilt and restarted" line shows from the Running after a rebuild
        // restart until the next state change. The driver puts the clock time in.
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        // #1451: the "Restarted to apply your change" line follows the same rule. The two
        // flags are never set together, so the two lines never show together.
        let on_the_way = matches!(state, State::Starting | State::Restarting | State::Updating);
        if std::mem::take(&mut s.refused_shown) {
            publish(out, format!("module.{id}.restart_refused"), Value::Null);
        }
        if state == State::Running && s.hand_restart {
            s.hand_restart = false;
            s.hand_shown = true;
            publish(out, format!("module.{id}.hand_restarted"), json!(true));
        } else if state == State::Running && s.rebuilt_restart {
            s.rebuilt_restart = false;
            s.rebuilt_shown = true;
            publish(out, format!("module.{id}.rebuilt"), json!(true));
        } else if state == State::Running && s.applied_restart {
            s.applied_restart = false;
            s.applied_shown = true;
            publish(out, format!("module.{id}.restarted"), json!(true));
        } else if state == State::Running && s.relaunch {
            s.relaunch = false;
            s.relaunch_shown = true;
            publish(out, format!("module.{id}.relaunched"), json!(true));
        } else if state != State::Running {
            if state != State::Starting && state != State::Restarting {
                s.rebuilt_restart = false;
                s.hand_restart = false;
            }
            if !on_the_way {
                s.applied_restart = false;
            }
            // Idle: an app that starts at its first use hasn't had its next start yet.
            if !on_the_way && state != State::Idle {
                s.relaunch = false;
            }
            if s.hand_shown {
                s.hand_shown = false;
                publish(out, format!("module.{id}.hand_restarted"), Value::Null);
            }
            if s.relaunch_shown {
                s.relaunch_shown = false;
                publish(out, format!("module.{id}.relaunched"), Value::Null);
            }
            if s.rebuilt_shown {
                s.rebuilt_shown = false;
                publish(out, format!("module.{id}.rebuilt"), Value::Null);
            }
            if s.applied_shown {
                s.applied_shown = false;
                publish(out, format!("module.{id}.restarted"), Value::Null);
            }
        }
        if !on_the_way {
            // A restart to apply a turn-off that ends anywhere but in a new instance: the app
            // is stopped, and the turn-off is answered so.
            self.applied(id, Applied::Stopped, out);
        }
    }

    /// Answers the restart that applies a turn-off, once (#1451). Nothing when none is under way.
    fn applied(&mut self, id: &str, how: Applied, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        if !std::mem::take(&mut s.applying) {
            return;
        }
        if how == Applied::Restarted {
            s.applied_restart = true;
            s.rebuilt_restart = false;
            s.hand_restart = false;
            s.relaunch = false;
        }
        out.push(Cmd::Applied { id: id.into(), how });
    }

    /// A turn-off changed how `id` is contained (#1451). A running instance was started as it
    /// was allowed before, so everything the app started is ended now and its exit starts the
    /// next instance, which the launch contains as it is allowed now. It is not asked to exit
    /// first and nothing waits (not for a game either): until it has ended, the app still runs
    /// as it did. An app that cannot be started again stays stopped. Nothing running: what an
    /// ended instance left behind is ended, and the next start applies the change.
    fn reapply(&mut self, id: &str, only: Option<u64>, now: Instant, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            if only.is_none() {
                out.push(Cmd::Applied {
                    id: id.into(),
                    how: Applied::NotRunning,
                });
            }
            return;
        };
        if only.is_some_and(|i| i != s.instance || s.ended) {
            return;
        }
        if s.applying {
            // Already being restarted for an earlier turn-off: that restart's answer is this
            // one's too, and the driver's check after its start covers a launch that read the
            // permissions before this one.
            return;
        }
        if !s.ended && !s.enabled {
            // Being turned off: it is ended now, and nothing starts it again.
            out.push(Cmd::Kill { id: id.into() });
            if only.is_none() {
                out.push(Cmd::Applied {
                    id: id.into(),
                    how: Applied::NotRunning,
                });
            }
            return;
        }
        if !s.ended {
            s.applying = true;
            s.then_launch = true;
            s.ready_by = None;
            // Its end is reported within the wait any stop gets, or it counts as stopped
            // (`tick`): whoever waits for this restart's answer always gets one.
            s.exit_by = Some(now + EXIT_AFTER_PIPE);
            s.adopt_by = None;
            // The later cause is the one the row names.
            s.rebuilt_restart = false;
            s.hand_restart = false;
            s.applied_restart = false;
            let swapping = s
                .update
                .as_ref()
                .is_some_and(|u| u.phase == Phase::Swapping);
            self.note(id, now, "turned off: restarting to apply".into());
            if !swapping {
                self.set_state(id, State::Restarting, None, out);
            }
            out.push(Cmd::Kill { id: id.into() });
            return;
        }
        // A launch that is under way is the driver's to check once it has started
        // (`instance: Some`); ending anything here could end the instance it is starting.
        let launching =
            s.restart_at.is_none() && matches!(s.state, State::Starting | State::Updating);
        if !launching {
            if s.held && s.restart_at.is_some() {
                // What the ended instance left running (an installer's helper) was started as
                // the app was allowed before: it ends too, and the held restart goes ahead.
                s.held = false;
                s.restart_at = Some(now);
                self.note(id, now, "turned off: the held restart goes ahead".into());
            }
            out.push(Cmd::Kill { id: id.into() });
        }
        if only.is_none() {
            out.push(Cmd::Applied {
                id: id.into(),
                how: Applied::NotRunning,
            });
        }
    }

    /// [`Ev::StopUnapplied`]: the running instance is ended and stays ended. So does one
    /// that has ended already: nothing that waits to start it again (a restart after a crash,
    /// a held helper, a start after its end) brings it back as it was allowed before.
    fn stop_unapplied(&mut self, id: &str, now: Instant, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        let comes_back = s.restart_at.is_some() || s.then_launch || s.held;
        if s.ended && !comes_back {
            // Nothing runs and nothing is due: ended once more all the same.
            out.push(Cmd::Kill { id: id.into() });
            return;
        }
        s.then_launch = false;
        s.restart_at = None;
        s.ready_by = None;
        s.adopt_by = None;
        s.exit_by = None;
        s.held = false;
        s.ended = true;
        let enabled = s.enabled;
        self.note(id, now, "turned off but not recorded: stopped".into());
        out.push(Cmd::Kill { id: id.into() });
        if enabled {
            // No restart was tried: the row says what happened, not "couldn't restart".
            let reason = words::STOPPED_UNSAVED.to_string();
            self.set_state(id, State::InstallFailed, Some(reason), out);
            publish(out, format!("module.{id}.failed"), json!("unsaved"));
        }
    }

    /// The row of an app stopped because a turn-off could not be applied to it by a restart;
    /// a restart that waits for its answer hears Stopped (`set_state`).
    fn stopped_to_apply(&mut self, id: &str, out: &mut Vec<Cmd>) {
        let reason = words::COULDNT_RESTART_TO_APPLY.to_string();
        self.set_state(id, State::InstallFailed, Some(reason), out);
        publish(out, format!("module.{id}.failed"), json!("apply"));
    }

    fn launch(&mut self, id: &str, out: &mut Vec<Cmd>) {
        let earlier = self.earlier.contains_key(id);
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        if s.withdrawn.is_some() {
            // A withdrawn version never starts: whatever asked (Turn on from a file, an
            // activation, a restart timer), it stays Withdrawn (#1026).
            s.restart_at = None;
            s.then_launch = false;
            if s.enabled {
                self.show_withdrawn(id, out);
            }
            self.applied(id, Applied::Stopped, out);
            return;
        }
        if s.quarantined || s.needs_hub {
            // Only Start again (quarantined) or Go back starts it (§5.5, §7.8).
            s.restart_at = None;
            s.then_launch = false;
            if s.enabled {
                self.show_blocked(id, out);
            }
            self.applied(id, Applied::Stopped, out);
            return;
        }
        if earlier {
            // Never a second copy beside one that may still run (#1534).
            self.check_earlier(id, true, out);
            return;
        }
        s.restart_at = None;
        if std::mem::take(&mut s.held) {
            // A start while a restart is held for a helper: the hold is over, and what the
            // ended instance left running ends before the next one starts (#1450).
            out.push(Cmd::Kill { id: id.into() });
        }
        s.exit_by = None;
        s.adopt_by = None;
        s.then_launch = false;
        let reset = std::mem::take(&mut s.reset_first);
        let swapping = s
            .update
            .as_ref()
            .is_some_and(|u| u.phase == Phase::Swapping);
        if !swapping {
            // A planned swap keeps "Updating…" until the new instance is ready (§7.6).
            self.set_state(id, State::Starting, None, out);
        }
        if let Some(s) = self.slots.get_mut(id) {
            s.back_refused = false;
        }
        // The stopped card's and the launch failure's facts end with the stop.
        // And a crash restart's countdown, so a later planned restart doesn't read as one.
        for k in [
            "restart",
            "recovery",
            "previous",
            "unlisted",
            "unchecked",
            "failed",
        ] {
            publish(out, format!("module.{id}.{k}"), Value::Null);
        }
        if reset {
            out.push(Cmd::ResetSettings { id: id.into() });
        }
        out.push(Cmd::Launch { id: id.into() });
    }

    /// A copy from before is on record (#1534), so nothing starts yet: it is looked at once
    /// more, and the row says so. `start`: whether the app starts if it turns out to be gone.
    /// One look at a time.
    fn check_earlier(&mut self, id: &str, start: bool, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.restart_at = None;
        s.then_launch = false;
        s.held = false;
        s.ready_by = None;
        s.adopt_by = None;
        s.exit_by = None;
        if let Some(wanted) = s.checking {
            s.checking = Some(wanted || start);
            return;
        }
        let line = words::CHECKING_EARLIER.to_string();
        self.set_state(id, State::InstallFailed, Some(line), out);
        for k in ["restart", "recovery", "previous", "unlisted", "unchecked"] {
            publish(out, format!("module.{id}.{k}"), Value::Null);
        }
        publish(out, format!("module.{id}.earlier"), json!("checking"));
        publish(out, format!("module.{id}.failed"), json!("earlier"));
        if let Some(s) = self.slots.get_mut(id) {
            s.checking = Some(start);
        }
        out.push(Cmd::CheckEarlier { id: id.into() });
    }

    /// The row of an app that is on and not started because of an earlier copy: Try again.
    fn show_earlier(&mut self, id: &str, why: Left, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.checking = None;
        let line = words::earlier_row(why);
        self.set_state(id, State::InstallFailed, Some(line), out);
        for k in ["restart", "recovery", "previous", "unlisted", "unchecked"] {
            publish(out, format!("module.{id}.{k}"), Value::Null);
        }
        publish(out, format!("module.{id}.earlier"), json!(why.id()));
        publish(out, format!("module.{id}.failed"), json!("earlier"));
    }

    /// [`Ev::Earlier`]: what a look at the copy from before found. Only a start that waits for
    /// it goes on.
    fn earlier_found(&mut self, id: &str, why: Option<Left>, out: &mut Vec<Cmd>) {
        match why {
            Some(why) => self.earlier.insert(id.into(), why),
            None => self.earlier.remove(id),
        };
        let fact = why.map_or(Value::Null, |w| json!(w.id()));
        publish(out, format!("module.{id}.earlier"), fact);
        let held = self.held(id);
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        let Some(start) = s.checking.take() else {
            return;
        };
        let start = start && s.enabled && !held;
        match why {
            Some(why) => self.show_earlier(id, why, out),
            None if start => self.launch(id, out),
            None => {
                self.set_state(id, State::Idle, None, out);
                publish(out, format!("module.{id}.failed"), Value::Null);
            }
        }
    }

    /// One event; returns what to do.
    pub fn handle(&mut self, ev: Ev, now: Instant) -> Vec<Cmd> {
        let mut out = self.handle_one(ev, now);
        self.refresh_waiting(&mut out);
        out
    }

    /// The first module down on the way from `id` through what it needs (§4.4), and below that
    /// the deepest one down: the root cause, named once (§7.8). `None`: nothing it needs is
    /// down.
    fn root(&self, id: &str, seen: &mut BTreeSet<String>) -> Option<String> {
        if !seen.insert(id.to_string()) {
            return None; // cycles are refused at enable; never loop on one anyway
        }
        let deps = &self.slots.get(id)?.deps;
        let down = deps
            .iter()
            .find(|d| self.slots.get(*d).is_some_and(|s| s.state.down()));
        if let Some(d) = down {
            return Some(self.root(d, seen).unwrap_or_else(|| d.clone()));
        }
        deps.iter().find_map(|d| self.root(d, seen))
    }

    /// Running modules with something they need down read Waiting for its root; once it is
    /// back they read running again. Nothing is started, stopped or counted (§4.4).
    fn refresh_waiting(&mut self, out: &mut Vec<Cmd>) {
        let ids: Vec<String> = self
            .slots
            .iter()
            .filter(|(_, s)| !s.deps.is_empty())
            .filter(|(_, s)| matches!(s.state, State::Running | State::Waiting))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let root = self.root(&id, &mut BTreeSet::new());
            let s = &self.slots[&id];
            match root {
                Some(r) if s.state != State::Waiting || s.waiting_for.as_ref() != Some(&r) => {
                    let name = self.slots[&r].name.clone();
                    self.set_state(&id, State::Waiting, Some(words::waiting_reason(&name)), out);
                    self.slots.get_mut(&id).unwrap().waiting_for = Some(r.clone());
                    publish(out, format!("module.{id}.waiting"), json!(r));
                }
                None if s.state == State::Waiting => {
                    self.set_state(&id, State::Running, None, out);
                }
                _ => {}
            }
        }
    }

    fn handle_one(&mut self, ev: Ev, now: Instant) -> Vec<Cmd> {
        let mut out = Vec::new();
        if let Some((id, line)) = history_line(&ev, self) {
            self.note(&id, now, line);
        }
        match ev {
            Ev::Known {
                id,
                name,
                enabled,
                at_enable,
                previous,
            } => {
                // A list read that still says on doesn't undo an unsaved Off: only a start, a
                // saved Off or a removal settles it (#1553).
                let enabled = enabled && !self.off_is_unsaved(&id);
                let relaunched = self.relaunched.remove(&id);
                // Being taken back: its instance runs already, and the Adopted that follows
                // gives the row its state (#1748).
                let taking = self.taking.contains(&id);
                let earlier = self.earlier.get(&id).copied();
                let s = self.slots.entry(id.clone()).or_insert_with(|| Slot {
                    name: name.clone(),
                    state: State::Idle,
                    enabled,
                    at_enable,
                    previous: None,
                    instance: 0,
                    ended: true,
                    crashes: VecDeque::new(),
                    planned: VecDeque::new(),
                    rebuilds: VecDeque::new(),
                    rebuild_held_noted: false,
                    rebuilt_restart: false,
                    rebuilt_shown: false,
                    applying: false,
                    applied_restart: false,
                    applied_shown: false,
                    relaunch: false,
                    relaunch_shown: false,
                    hand_restart: false,
                    hand_shown: false,
                    refused_shown: false,
                    checking: None,
                    run_restarts: 0,
                    restart_at: None,
                    held: false,
                    planned_restart: false,
                    ready_by: None,
                    adopt_by: None,
                    exit_by: None,
                    updated_at: None,
                    kept: None,
                    rolling: None,
                    updated_to: String::new(),
                    stops: 0,
                    back_refused: false,
                    then_launch: false,
                    reset_first: false,
                    withdrawn: None,
                    go_back: None,
                    deps: BTreeSet::new(),
                    waiting_for: None,
                    quarantined: false,
                    needs_hub: false,
                    update: None,
                    waits_ok: false,
                });
                s.name = name;
                s.enabled = enabled;
                s.at_enable = at_enable;
                s.previous = previous;
                s.relaunch |= relaunched;
                let idle = s.state == State::Idle || s.state == State::Off;
                // Before the state: a card never draws a button the hold takes away.
                self.publish_held(&id, &mut out);
                if let Some(why) = earlier {
                    publish(&mut out, format!("module.{id}.earlier"), json!(why.id()));
                }
                if taking && enabled {
                    // Neither a second instance nor a passing idle that a waiter on this row
                    // (the sign-in copy) would read as "not started".
                } else if !enabled && idle {
                    self.set_state(&id, State::Off, None, &mut out);
                } else if let Some(why) = earlier.filter(|_| enabled && idle) {
                    // The hub has just looked: the row says why, and Try again looks again.
                    self.show_earlier(&id, why, &mut out);
                } else if enabled && idle && at_enable && !self.held(&id) {
                    self.launch(&id, &mut out);
                } else if enabled && s_idle_now(self, &id) {
                    // Enabled but resting (not starting at enable, or held): say so once, so a
                    // waiter on this row (the sign-in copy) is not left to time out.
                    self.set_state(&id, State::Idle, None, &mut out);
                }
            }
            Ev::Started { id, instance } => {
                // The launch ran without the policy's lock: the module may have been turned
                // off, withdrawn, quarantined, held back or removed meanwhile (#1450). Only a
                // module that may still run takes the instance.
                let older = self
                    .slots
                    .get(&id)
                    .is_some_and(|s| instance < s.instance && !s.ended);
                if older {
                    // A later instance already runs (instance numbers only grow): this one is
                    // ended and the slot keeps the later one.
                    out.push(Cmd::KillInstance {
                        id: id.clone(),
                        instance,
                    });
                } else if !self.may_run(&id) || self.held(&id) {
                    self.turn_away(&id, instance, now, &mut out);
                } else if let Some(s) = self.slots.get_mut(&id) {
                    s.instance = instance;
                    s.ended = false;
                    s.ready_by = Some(now + READY_TIMEOUT);
                    // The instance that applies a turn-off runs (#1451).
                    self.applied(&id, Applied::Restarted, &mut out);
                }
            }
            // What a launch asked for earlier says late doesn't end an unsaved Off: the app
            // stays stopped and said so (#1561).
            Ev::LaunchFailed { ref id, .. }
            | Ev::NeedsOk { ref id }
            | Ev::NotInstalled { ref id, .. }
            | Ev::VersionMismatch { ref id, .. }
                if self.off_is_unsaved(id) => {}
            Ev::Refused { ref id } if self.off_is_unsaved(id) => {
                // The refused instance ends all the same.
                if let Some(s) = self.slots.get_mut(id) {
                    s.ended = true;
                    s.ready_by = None;
                    s.adopt_by = None;
                    s.exit_by = None;
                    let (id, instance) = (id.clone(), s.instance);
                    out.push(Cmd::KillInstance { id, instance });
                }
            }
            Ev::LaunchFailed { id, reason } => {
                let mut applying = false;
                if let Some(s) = self.slots.get_mut(&id) {
                    s.ready_by = None;
                    applying = s.applying;
                }
                // The restart that applies a turn-off didn't start (#1451): the row says the
                // app is stopped and why, with Start again. The log has the launch's reason.
                let (reason, failed) = if applying {
                    (words::COULDNT_RESTART_TO_APPLY.to_string(), "apply")
                } else {
                    // It came from launching: "Couldn't start <Module>" (UX plan, #983).
                    (reason, "launch")
                };
                self.set_state(&id, State::InstallFailed, Some(reason), &mut out);
                publish(&mut out, format!("module.{id}.failed"), json!(failed));
            }
            Ev::NeedsOk { id } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    s.ready_by = None;
                    let line = words::WAITS_FOR_OK.to_string();
                    self.set_state(&id, State::InstallFailed, Some(line), &mut out);
                    publish(&mut out, format!("module.{id}.failed"), json!("ok"));
                    // A refusal that lands after a quarantine, a withdrawal or a needs-hub (the
                    // launch runs outside the lock) marks nothing: only Start again or Go back
                    // clears those, never the OK's follow-up start.
                    let may = self.may_run(&id);
                    if let Some(s) = self.slots.get_mut(&id) {
                        s.waits_ok = may;
                    }
                }
            }
            Ev::NotInstalled { id, path } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    s.ready_by = None;
                    let line = words::not_installed(&s.name, &path);
                    self.set_state(&id, State::InstallFailed, Some(line), &mut out);
                    publish(&mut out, format!("module.{id}.failed"), json!("missing"));
                }
            }
            Ev::VersionMismatch {
                id,
                said,
                registered,
            } => {
                let name = self.slots.get(&id).map(|s| s.name.clone());
                if let Some(name) = name {
                    // After Refused: the same install-failed, with the sentence for its reason.
                    let line = words::version_differs(&name, said.as_deref(), &registered);
                    self.set_state(&id, State::InstallFailed, Some(line), &mut out);
                    publish(&mut out, format!("module.{id}.failed"), json!("version"));
                }
            }
            Ev::Adopted { id, instance } => {
                self.taking.remove(&id);
                // Taken back only while it may run (#1450): on, not withdrawn, quarantined or
                // waiting for a newer hub, and not held back by safe mode.
                if !self.may_run(&id) || self.held(&id) {
                    self.turn_away(&id, instance, now, &mut out);
                } else if let Some(s) = self.slots.get_mut(&id) {
                    s.instance = instance;
                    s.ended = false;
                    s.adopt_by = Some(now + GRACE);
                    // "Starting…" until it answers; no crash bar (UX plan, hub restart).
                    self.set_state(&id, State::Starting, None, &mut out);
                }
            }
            Ev::Earlier { id, why } => self.earlier_found(&id, why, &mut out),
            Ev::Relaunched { id } => {
                self.relaunched.insert(id);
            }
            Ev::Taking { id } => {
                self.taking.insert(id);
            }
            Ev::Ready { id } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    if s.ended {
                        return out;
                    }
                    s.ready_by = None;
                    s.adopt_by = None;
                    match s.update.take() {
                        // Restarted (a crash) before Review: the new version runs on the old
                        // grants; Update waiting for you again, and Review swaps it once more
                        // so it connects with the new ones.
                        Some(u) if u.asks.is_some() && u.phase != Phase::Swapping => {
                            let asks = u.asks.clone();
                            s.update = Some(Update {
                                phase: Phase::Review,
                                ..u
                            });
                            self.set_state(&id, State::UpdateWaiting, asks, &mut out);
                        }
                        u => {
                            if u.is_some_and(|u| u.phase != Phase::Swapping && !u.restage) {
                                // A restart ran the new version: the update happened now.
                                s.updated_at = Some(now);
                            }
                            self.set_state(&id, State::Running, None, &mut out);
                        }
                    }
                }
            }
            Ev::Exited { id, instance, code } => {
                let Some(s) = self.slots.get_mut(&id) else {
                    return out;
                };
                if instance != s.instance {
                    return out;
                }
                let was_ended = std::mem::replace(&mut s.ended, true);
                s.exit_by = None;
                s.ready_by = None;
                let adopting = s.adopt_by.take().is_some();
                if s.then_launch {
                    self.launch(&id, &mut out);
                } else if was_ended {
                    // Its end was already counted (a fault, a ready timeout, a pipe close).
                } else if code == 0 {
                    // A stop, not a crash (§7.7). A module taken back that gave up waiting for
                    // the hub starts fresh (§7.9), whatever its activation (#1748, and the
                    // Workbench, which starts on `open`): it was running because the hub or a
                    // page wanted it, and nothing would ask for it again, so its page would sit
                    // on "Starting…". Its own start rule decides only a start from rest.
                    let s = &self.slots[&id];
                    if adopting && s.enabled && !self.held(&id) {
                        self.note(
                            &id,
                            now,
                            "taken back, exited with code 0 before it was back; started again"
                                .into(),
                        );
                        self.launch(&id, &mut out);
                    } else if s.state != State::Off {
                        self.set_state(&id, State::Idle, None, &mut out);
                    }
                } else if code == i64::from(PLANNED_EXIT_CODE) {
                    self.planned_exit(&id, now, &mut out);
                } else {
                    self.crash(&id, now, &mut out);
                }
            }
            Ev::HelperRunning { id, instance } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    if instance == s.instance && s.ended && s.planned_restart {
                        if let Some(at) = s.restart_at.as_mut() {
                            *at = now + HELPER_WAIT_CAP;
                            s.held = true;
                        }
                    }
                }
            }
            Ev::HelperDone { id, instance } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    if instance == s.instance && s.held && s.restart_at.is_some() {
                        s.held = false;
                        s.restart_at = Some(now + PLANNED_DELAY);
                    }
                }
            }
            Ev::PipeGone { id } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    if !s.ended && s.exit_by.is_none() && !s.then_launch {
                        s.exit_by = Some(now + EXIT_AFTER_PIPE);
                    }
                }
            }
            Ev::Fault { id } => {
                // One crash (§7.7); the router already closed the connection.
                if self.slots.get(&id).is_some_and(|s| !s.ended) {
                    let s = self.slots.get_mut(&id).unwrap();
                    s.ended = true;
                    // Not a stop: only the instance that faulted ends (#1450).
                    let instance = s.instance;
                    out.push(Cmd::KillInstance {
                        id: id.clone(),
                        instance,
                    });
                    self.crash(&id, now, &mut out);
                }
            }
            Ev::Refused { id } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    s.ended = true;
                    s.ready_by = None;
                    s.adopt_by = None;
                    s.exit_by = None;
                    // Not a stop: only the refused instance ends (#1450).
                    let instance = s.instance;
                    out.push(Cmd::KillInstance {
                        id: id.clone(),
                        instance,
                    });
                    self.set_state(
                        &id,
                        State::InstallFailed,
                        Some(words::FILES_DONT_MATCH.into()),
                        &mut out,
                    );
                    publish(&mut out, format!("module.{id}.failed"), json!("launch"));
                }
            }
            Ev::Activate { id } => {
                if self.held(&id) {
                    return out;
                }
                if let Some(s) = self.slots.get(&id) {
                    if s.enabled && s.state == State::Idle {
                        self.launch(&id, &mut out);
                    } else if s.waits_ok && self.may_run(&id) {
                        // A start that waited only for the user's OK is tried again by the next
                        // activation (an open, a call, a key or a fact: the event does not say
                        // which, and a call needs it as much as an open). The OK may have come
                        // from Change... or the command line, which turn nothing on. The launch
                        // checks the OK again: still missing, it only reads "Waits for your OK"
                        // once more (one log line; no loop, as a refusal sends nothing).
                        self.start_after_ok(&id, "activated", now, &mut out);
                    }
                }
            }
            Ev::StartAgain { id } | Ev::StartDefaults { id } if self.held(&id) => {
                // Safe mode starts no module (§7.10), by hand either: Start normally first.
                self.note(&id, now, "not started: safe mode holds it".into());
            }
            Ev::StartAgain { id } => self.start_by_hand(&id, false, &mut out),
            Ev::StartDefaults { id } => self.start_by_hand(&id, true, &mut out),
            // Safe mode starts no module (§7.10): Go back waits for Start normally too.
            Ev::GoBack { id } if self.held(&id) => {
                self.note(&id, now, "not started: safe mode holds it".into());
            }
            Ev::GoBack { id } if self.state(&id) == Some(State::Revoked) => {
                // The withdrawn card's Go back: the user's click, never automatic. The
                // registry refuses a revoked version, and the launch checks it again.
                let s = self.slots.get_mut(&id).unwrap();
                if s.ended && s.rolling.is_none() && s.go_back.is_some() {
                    s.rolling = Some(Rolling::Withdrawn);
                    out.push(Cmd::RollBack { id });
                }
            }
            Ev::GoBack { id } => {
                let Some(s) = self.slots.get_mut(&id) else {
                    return out;
                };
                let stopped = matches!(
                    s.state,
                    State::CrashStopped | State::NeedsHub | State::Quarantined
                ) && s.ended;
                if stopped && s.rolling.is_none() && s.offered().is_some() {
                    s.rolling = Some(Rolling::Card);
                    out.push(Cmd::RollBack { id });
                }
            }
            Ev::Kept { id, kept } => self.kept(&id, kept, &mut out),
            Ev::RolledBack { id, ok: true } => self.rolled_back(&id, now, &mut out),
            Ev::RolledBack { id, ok: false } => self.rollback_refused(&id, &mut out),
            Ev::Depends { id, on } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    s.deps = on;
                    s.deps.remove(&id);
                }
            }
            Ev::NeedsHub { id } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    s.needs_hub = true;
                    s.restart_at = None;
                    s.ready_by = None;
                    s.then_launch = false;
                    s.update = None;
                    // Said by Start again instead, while the Off isn't saved.
                    if !self.off_unsaved.contains_key(&id) {
                        self.show_blocked(&id, &mut out);
                    }
                }
            }
            Ev::Quarantine { id } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    s.quarantined = true;
                    s.restart_at = None;
                    s.ready_by = None;
                    s.adopt_by = None;
                    s.exit_by = None;
                    s.then_launch = false;
                    s.update = None;
                    s.held = false;
                    // Its panels come with its instance: it doesn't run while they are
                    // quarantined (not a crash). Sent whether or not an instance is known to
                    // run, so what an ended one left behind stops too (#1450).
                    s.ended = true;
                    out.push(Cmd::Kill { id: id.clone() });
                    if s.enabled {
                        self.show_blocked(&id, &mut out);
                    }
                }
            }
            Ev::UpdateStaged {
                id,
                version,
                previous,
                asks,
            } => self.update_staged(&id, version, previous, asks, now, &mut out),
            Ev::Review { id } => {
                if let Some(u) = self.waiting_update(&id, &[Phase::Review, Phase::Deferred]) {
                    u.asks = None;
                    u.phase = Phase::Draining;
                    out.push(Cmd::Drain { id, force: false });
                }
            }
            Ev::NotNow { id } => {
                if let Some(u) = self.waiting_update(&id, &[Phase::Review, Phase::Busy]) {
                    u.phase = Phase::Deferred;
                    self.set_state(&id, State::Running, None, &mut out);
                }
            }
            Ev::Force { id } => {
                if let Some(u) = self.waiting_update(&id, &[Phase::Busy]) {
                    u.phase = Phase::Forced;
                    out.push(Cmd::Drain { id, force: true });
                }
            }
            Ev::Idle { id } => {
                if let Some(u) = self.waiting_update(&id, &[Phase::Busy]) {
                    u.phase = Phase::Draining;
                    out.push(Cmd::Drain { id, force: false });
                }
            }
            Ev::Drained { id, busy } => {
                let Some(u) = self.waiting_update(&id, &[Phase::Draining, Phase::Forced]) else {
                    return out;
                };
                match busy {
                    Some(reason) if u.phase == Phase::Draining => {
                        u.phase = Phase::Busy;
                        self.set_state(
                            &id,
                            State::UpdateBusy,
                            Some(words::update_busy(&reason)),
                            &mut out,
                        );
                    }
                    _ => self.swap(&id, now, &mut out),
                }
            }
            Ev::Updated {
                id,
                version,
                previous,
            } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    s.updated_at = Some(now);
                    s.updated_to = version;
                    s.previous = Some(previous);
                }
            }
            Ev::Enable { id } => {
                let held = self.held(&id);
                let earlier = self.earlier.get(&id).copied();
                if let Some(s) = self.slots.get_mut(&id) {
                    s.enabled = true;
                    if s.state == State::Off {
                        let start = s.at_enable && !held;
                        if start {
                            self.launch(&id, &mut out);
                        } else if let Some(why) = earlier {
                            // Turned on, so the row says why it can't start (#1534).
                            if held {
                                self.show_earlier(&id, why, &mut out);
                            } else {
                                self.check_earlier(&id, false, &mut out);
                            }
                        } else {
                            self.set_state(&id, State::Idle, None, &mut out);
                        }
                    } else if !held
                        && s.at_enable
                        && matches!(s.state, State::InstallFailed | State::CrashStopped)
                    {
                        // The user's OK was given and the module turned on: it starts as Start
                        // again does. Safe mode, a withdrawn or blocked module start nothing.
                        self.start_by_hand(&id, false, &mut out);
                    } else if !held && s.waits_ok && self.may_run(&id) {
                        // A module that starts on demand starts here only when the start it was
                        // asked for (an open, a call) waited for this OK; otherwise it waits to
                        // be needed, as before. Never one that is quarantined, needs a newer hub
                        // or was withdrawn: only Start again or Go back clears those.
                        self.start_after_ok(&id, "turned on", now, &mut out);
                    }
                }
                self.clear_off_unsaved(&id, &mut out);
            }
            Ev::Disable { id } => {
                self.clear_off_unsaved(&id, &mut out);
                self.disable(&id, &mut out);
            }
            Ev::DisableUnsaved { id, why } => {
                self.say_off_unsaved(&id, why, &mut out);
                self.disable(&id, &mut out);
            }
            // Only an app that reads off, or one with no slot, can be drawn as Off.
            Ev::SavedBack { id, failed } => match failed {
                Some(why) if self.state(&id).is_none_or(|s| s == State::Off) => {
                    self.say_off_unsaved(&id, why, &mut out);
                }
                Some(_) => {}
                None => self.clear_off_unsaved(&id, &mut out),
            },
            Ev::Revoked {
                id,
                version,
                go_back,
            } => self.revoked(&id, version, go_back, &mut out),
            Ev::Cleared { id } => {
                let Some(s) = self.slots.get_mut(&id) else {
                    return out;
                };
                if s.withdrawn.take().is_none() {
                    return out;
                }
                s.go_back = None;
                s.crashes.clear();
                s.run_restarts = 0;
                let start = s.enabled && s.at_enable && !self.safe_mode;
                let was = s.state;
                publish(&mut out, format!("module.{id}.check"), Value::Null);
                // The router's notice ends too (also when the same version is no longer
                // revoked, which no new connection would clear).
                publish(&mut out, format!("module.{id}.revoked"), Value::Null);
                if was == State::Revoked {
                    publish(&mut out, format!("module.{id}.previous"), Value::Null);
                    publish(&mut out, format!("module.{id}.unlisted"), Value::Null);
                    publish(&mut out, format!("module.{id}.unchecked"), Value::Null);
                    if start {
                        self.launch(&id, &mut out);
                    } else {
                        self.set_state(&id, State::Idle, None, &mut out);
                    }
                }
            }
            Ev::Check { id } => {
                if self.slots.get(&id).is_some_and(|s| s.withdrawn.is_some()) {
                    publish(&mut out, format!("module.{id}.check"), json!("checking"));
                    out.push(Cmd::CheckUpdates { id });
                }
            }
            Ev::Checked { id, reached } => {
                if self.slots.get(&id).is_some_and(|s| s.withdrawn.is_some()) {
                    let v = if reached { "none" } else { "failed" };
                    publish(&mut out, format!("module.{id}.check"), json!(v));
                }
            }
            Ev::Round { on } => self.round(on, now, &mut out),
            Ev::Rebuilt { id } => self.rebuilt(&id, now, &mut out),
            Ev::RestartByHand { id } => self.restart_by_hand(&id, now, &mut out),
            Ev::RestartRefused { id, line } => self.restart_refused(&id, line, &mut out),
            Ev::Reapply { id, instance } => self.reapply(&id, instance, now, &mut out),
            Ev::StopUnapplied { id } => self.stop_unapplied(&id, now, &mut out),
            Ev::StartNormally => {
                self.safe_mode = false;
                self.round = None;
                for id in self.slots.keys() {
                    self.publish_held(id, &mut out);
                }
                let waiting: Vec<String> = self
                    .slots
                    .iter()
                    .filter(|(_, s)| s.enabled && s.at_enable && s.state == State::Idle)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in waiting {
                    self.note(&id, now, "safe mode ended: started normally".into());
                    self.launch(&id, &mut out);
                }
            }
        }
        out
    }

    /// The installed version was withdrawn (§12.4, #1026): the module stops (the router ended
    /// its leases; the Job Object ends the process), its timers end, and it reads Withdrawn
    /// until another version is installed or gone back to. Files, data, settings and grants
    /// are kept, and it stays enabled, so a fixed version starts by itself. Turned off, it
    /// stays Off (the row says the version was withdrawn). One notification per withdrawn
    /// version, ever.
    fn revoked(&mut self, id: &str, version: String, go_back: Option<String>, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        let again = s.withdrawn.as_deref() == Some(version.as_str());
        s.withdrawn = Some(version.clone());
        s.go_back = go_back;
        s.restart_at = None;
        s.ready_by = None;
        s.adopt_by = None;
        s.exit_by = None;
        s.then_launch = false;
        s.reset_first = false;
        s.update = None;
        s.held = false;
        // Sent whether or not an instance is known to run (#1450).
        s.ended = true;
        out.push(Cmd::Kill { id: id.into() });
        if !s.enabled {
            return;
        }
        let name = s.name.clone();
        if again && s.state == State::Revoked {
            // Seen again (another catalog, a second look): Go back's version may have changed.
            self.publish_back(id, out);
        }
        self.show_withdrawn(id, out);
        if self.notified_withdrawn.insert((id.into(), version.clone())) {
            let (title, body, actions) = words::withdrawn_notification(&name, &version);
            out.push(Cmd::Notify {
                id: id.into(),
                title,
                body,
                actions,
            });
            out.push(Cmd::RememberNotified {
                id: id.into(),
                version,
            });
        }
    }

    /// The state `revoked` with its facts: the reason line, Go back's version, and the crash
    /// bar's, ladder's and launch failure's facts cleared.
    fn show_withdrawn(&mut self, id: &str, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get(id) else {
            return;
        };
        if s.state == State::Revoked {
            return;
        }
        self.set_state(id, State::Revoked, Some(words::WITHDRAWN_LINE.into()), out);
        for k in ["restart", "recovery", "failed"] {
            publish(out, format!("module.{id}.{k}"), Value::Null);
        }
        self.publish_back(id, out);
    }

    /// What a card says of going back: `module.<id>.previous` (the version Go back names),
    /// `module.<id>.unlisted` (the kept one its source no longer lists),
    /// `module.<id>.unchecked` (the kept one that can't be checked now; on a stopped card
    /// only from the Go back step) and, on a stopped card, the recovery step.
    fn publish_back(&self, id: &str, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get(id) else {
            return;
        };
        let previous = if s.state == State::Revoked {
            s.go_back.clone()
        } else {
            s.offered()
        };
        let unlisted = s.unlisted().filter(|u| previous.as_ref() != Some(u));
        let mut unchecked = s.unchecked().filter(|u| previous.as_ref() != Some(u));
        if s.state == State::CrashStopped {
            let step = s.step(previous.is_some());
            publish(out, format!("module.{id}.recovery"), json!(step.id()));
            // An earlier step has no Go back to wait for.
            if s.step(true) != words::Recovery::GoBack {
                unchecked = None;
            }
        }
        for (k, v) in [
            ("previous", previous),
            ("unlisted", unlisted),
            ("unchecked", unchecked),
        ] {
            let v = v.map_or(Value::Null, Value::String);
            publish(out, format!("module.{id}.{k}"), v);
        }
    }

    /// [`Ev::Kept`]: a card that is showing says it again.
    fn kept(&mut self, id: &str, kept: Option<Kept>, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        if s.kept == kept {
            return;
        }
        s.kept = kept;
        if s.state == State::Revoked {
            match &s.kept {
                Some(Kept::Usable(v)) => s.go_back = Some(v.clone()),
                Some(_) => s.go_back = None,
                None => {}
            }
        }
        // A rollback's own answer draws the card.
        if s.rolling.is_none()
            && matches!(
                s.state,
                State::CrashStopped | State::NeedsHub | State::Quarantined | State::Revoked
            )
        {
            self.publish_back(id, out);
        }
    }

    /// The rollback asked for was done: what waited for it goes on.
    fn rolled_back(&mut self, id: &str, now: Instant, out: &mut Vec<Cmd>) {
        let held = self.held(id);
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        // Nothing waits: the safe-mode search asked.
        let Some(rolling) = s.rolling.take() else {
            return;
        };
        let start = s.enabled && !held;
        match rolling {
            Rolling::Auto(to) => {
                // §7.8: back to the previous version by itself, and say so.
                s.previous = None;
                s.crashes.clear();
                s.run_restarts = 0;
                let (title, body) = words::rollback(&s.name, &to, &s.updated_to);
                let line = format!("rolled back to {to} by itself (crashed after the update)");
                self.note(id, now, line);
                if start {
                    out.push(Cmd::Notify {
                        id: id.into(),
                        title,
                        body,
                        actions: vec![words::OK.into(), words::OPEN_LOG.into()],
                    });
                    self.launch(id, out);
                }
            }
            Rolling::Card => {
                // The rolled-back-from version isn't offered again: the ladder ends at its
                // last step if this one stops too.
                s.previous = None;
                s.needs_hub = false;
                s.quarantined = false;
                if start {
                    self.fresh_start(id, false, out);
                }
            }
            Rolling::Withdrawn => {
                // Cleared meanwhile: it started as an enabled app does.
                if s.withdrawn.take().is_none() {
                    return;
                }
                s.go_back = None;
                s.previous = None;
                s.crashes.clear();
                s.run_restarts = 0;
                publish(out, format!("module.{id}.check"), Value::Null);
                if start {
                    self.launch(id, out);
                }
            }
        }
    }

    /// The rollback was refused: nothing starts. The card stays, without Go back.
    fn rollback_refused(&mut self, id: &str, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        let rolling = s.rolling.take();
        // A version its source no longer lists, or that can't be checked now, stays known:
        // the card says so, and a later check can offer it. One refused for another reason is
        // not offered again.
        if s.unlisted().is_none() && s.unchecked().is_none() {
            s.previous = None;
        }
        s.go_back = None;
        if !s.enabled {
            return;
        }
        match (rolling, s.state) {
            // The normal stopped card, with no notification.
            (Some(Rolling::Auto(_)), _) => {
                s.back_refused = true;
                self.show_stopped(id, out)
            }
            (_, State::CrashStopped | State::NeedsHub | State::Quarantined | State::Revoked) => {
                self.publish_back(id, out)
            }
            // A card's own click that finds another state by now changes nothing.
            (Some(_), _) => {}
            // The search's Go back: the app says why, so Start normally leaves it.
            (None, _) => {
                let reason = match (s.unlisted(), s.unchecked()) {
                    (Some(v), _) => words::cant_go_back_try(&v),
                    (None, Some(v)) => words::cant_check_back_try(&v),
                    (None, None) => words::DIDNT_START.into(),
                };
                self.set_state(id, State::InstallFailed, Some(reason), out);
                for k in ["restart", "recovery", "previous", "unlisted", "unchecked"] {
                    publish(out, format!("module.{id}.{k}"), Value::Null);
                }
                publish(out, format!("module.{id}.failed"), json!("launch"));
            }
        }
    }

    /// The state `crash-stopped` with its facts.
    fn show_stopped(&mut self, id: &str, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get(id) else {
            return;
        };
        let body = words::stopped_body(&s.name);
        self.set_state(id, State::CrashStopped, Some(body), out);
        self.publish_back(id, out);
    }

    /// A search's round (#1033): the modules out of it stop (not a crash, not saved), the
    /// enabled ones in it that start at enable start.
    fn round(&mut self, on: Option<BTreeSet<String>>, now: Instant, out: &mut Vec<Cmd>) {
        self.round = on;
        let ids: Vec<String> = self.slots.keys().cloned().collect();
        for id in ids {
            self.publish_held(&id, out);
            let held = self.held(&id);
            let in_round = self.round.as_ref().is_some_and(|r| r.contains(&id));
            let s = self.slots.get_mut(&id).unwrap();
            if held && s.enabled && !matches!(s.state, State::Off | State::InstallFailed) {
                // A start under way (asked for, not yet answered) counts: its instance is
                // turned away when it arrives.
                let starting = matches!(s.state, State::Starting | State::Updating);
                let live = !s.ended || s.restart_at.is_some() || starting;
                s.restart_at = None;
                s.ready_by = None;
                s.adopt_by = None;
                s.exit_by = None;
                s.then_launch = false;
                s.held = false;
                // Sent whether or not an instance is known to run (#1450).
                s.ended = true;
                out.push(Cmd::Kill { id: id.clone() });
                if live {
                    publish(out, format!("module.{id}.restart"), Value::Null);
                    self.set_state(&id, State::Idle, None, out);
                    self.note(&id, now, "stopped: off for this round".into());
                }
            } else if in_round && s.enabled && s.at_enable && s.state == State::Idle {
                self.note(&id, now, "started: on in this round".into());
                self.launch(&id, out);
            }
        }
    }

    /// The update of a running module that hasn't been swapped in yet, in one of `phases`.
    fn waiting_update(&mut self, id: &str, phases: &[Phase]) -> Option<&mut Update> {
        let s = self.slots.get_mut(id)?;
        if s.ended {
            return None;
        }
        s.update.as_mut().filter(|u| phases.contains(&u.phase))
    }

    /// The update step installed a new version beside the running one (§7.4): it waits for
    /// Review if it adds permissions (§6.4, never a modal), else drains and swaps (§7.6). A
    /// module that isn't running runs the new version at its next start.
    fn update_staged(
        &mut self,
        id: &str,
        version: String,
        previous: String,
        asks: Option<String>,
        now: Instant,
        out: &mut Vec<Cmd>,
    ) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        // The same version again (the lab's stand-in, #1096): what was kept and when the last
        // real update ran stay as they were, so no "Go back to <same>" and no false rollback.
        let restage = version == previous;
        if !restage {
            s.previous = Some(previous);
            s.updated_to = version;
        }
        let live = !s.ended && matches!(s.state, State::Running | State::Waiting);
        if !live {
            s.update = None;
            if !restage {
                s.updated_at = Some(now);
            }
            return;
        }
        match asks {
            Some(a) => {
                s.update = Some(Update {
                    asks: Some(a.clone()),
                    phase: Phase::Review,
                    restage,
                });
                self.set_state(id, State::UpdateWaiting, Some(a), out);
            }
            None => {
                s.update = Some(Update {
                    asks: None,
                    phase: Phase::Draining,
                    restage,
                });
                out.push(Cmd::Drain {
                    id: id.into(),
                    force: false,
                });
            }
        }
    }

    /// Drain said done (or Force): "Updating…", the old instance exits, its exit starts the
    /// new version (stop then start, for both `swap` modes; see §7.6 v1.10).
    fn swap(&mut self, id: &str, now: Instant, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        let mut restage = false;
        if let Some(u) = s.update.as_mut() {
            u.phase = Phase::Swapping;
            restage = u.restage;
        }
        if !restage {
            s.updated_at = Some(now);
        }
        s.then_launch = true;
        s.exit_by = Some(now + EXIT_AFTER_PIPE);
        self.set_state(id, State::Updating, Some(words::PLACE_KEPT.into()), out);
        out.push(Cmd::Exit { id: id.into() });
    }

    /// NeedsHub or Quarantined with their facts: the card's Go back version, and the crash
    /// bar's, ladder's and launch failure's facts cleared.
    fn show_blocked(&mut self, id: &str, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get(id) else {
            return;
        };
        let (state, reason) = if s.needs_hub {
            (State::NeedsHub, None)
        } else {
            (
                State::Quarantined,
                Some(words::QUARANTINED_LINE.to_string()),
            )
        };
        if s.state == state {
            return;
        }
        self.set_state(id, state, reason, out);
        for k in ["restart", "recovery", "failed"] {
            publish(out, format!("module.{id}.{k}"), Value::Null);
        }
        self.publish_back(id, out);
    }

    /// "Start again" / "Start with default settings": the count starts fresh (§7.8, UX ladder).
    fn start_by_hand(&mut self, id: &str, defaults: bool, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        if !matches!(
            s.state,
            State::CrashStopped
                | State::InstallFailed
                | State::Idle
                | State::Restarting
                | State::Quarantined
        ) {
            return;
        }
        s.quarantined = false;
        self.fresh_start(id, defaults, out);
    }

    /// The start that waited for the user's OK goes ahead (`how`: what asked for it now). Its own
    /// line in the history and the hub log, so a reader can tell it from an ordinary start.
    fn start_after_ok(&mut self, id: &str, how: &str, now: Instant, out: &mut Vec<Cmd>) {
        log::info!("supervisor: {id}: starting after the OK it waited for ({how})");
        self.note(id, now, format!("start after the OK it waited for ({how})"));
        self.start_by_hand(id, false, out);
    }

    /// Starts `id` with a fresh count, after its instance is gone.
    fn fresh_start(&mut self, id: &str, defaults: bool, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.update = None;
        s.crashes.clear();
        s.run_restarts = 0;
        s.reset_first = defaults;
        if s.ended {
            self.launch(id, out);
        } else {
            s.then_launch = true;
            // Only the running instance ends; its exit starts the next one (#1450).
            let instance = s.instance;
            out.push(Cmd::KillInstance {
                id: id.into(),
                instance,
            });
        }
    }

    /// A planned exit (§7.7, #1143 P7): the process the supervisor launched ended with
    /// [`PLANNED_EXIT_CODE`]. It restarts after [`PLANNED_DELAY`] as `restarting`, with no crash
    /// counted, no backoff step used and no crash bar. More than [`PLANNED_LIMIT`] in the
    /// window is a module stuck in a loop and counts as a crash.
    fn planned_exit(&mut self, id: &str, now: Instant, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.planned.retain(|t| now - *t < WINDOW);
        if s.planned.len() >= PLANNED_LIMIT {
            self.note(id, now, "too many planned exits in 10 min".into());
            self.crash(id, now, out);
            return;
        }
        s.planned.push_back(now);
        s.ended = true;
        s.ready_by = None;
        s.exit_by = None;
        if s.update
            .as_ref()
            .is_some_and(|u| u.phase == Phase::Swapping)
        {
            s.update = None;
        }
        s.restart_at = Some(now + PLANNED_DELAY);
        s.held = false;
        s.planned_restart = true;
        self.note(id, now, "planned exit; restarting".into());
        self.set_state(id, State::Restarting, None, out);
    }

    /// A new build of an enrolled dev app (R3; the driver already checked enrolment, dev mode
    /// and that the carry holds). What runs is stopped by a planned exit and the new build
    /// starts as the swap does, with no crash counted; an app stopped after crashes or refused
    /// at launch starts with a fresh count (the new build is the fix). Off, idle (waiting for a
    /// call), withdrawn, blocked or in safe mode: nothing, the carry happens at its next start.
    /// More than [`REBUILD_LIMIT`] in the window: nothing, and the history says so.
    fn rebuilt(&mut self, id: &str, now: Instant, out: &mut Vec<Cmd>) {
        let held = self.held(id);
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        if !s.enabled || held || s.withdrawn.is_some() || s.quarantined || s.needs_hub {
            return;
        }
        let live = !s.ended && s.update.is_none() && !s.then_launch;
        let how = match s.state {
            State::Running | State::Starting | State::Waiting if live => 0,
            // Not while an installer's helper holds the restart: it starts the new file anyway.
            State::Restarting if s.ended && s.restart_at.is_some() && !s.held => 1,
            State::CrashStopped | State::InstallFailed => 2,
            _ => return,
        };
        s.rebuilds.retain(|t| now - *t < WINDOW);
        if s.rebuilds.len() >= REBUILD_LIMIT {
            // One line per full window: a build loop would otherwise fill the history.
            if !std::mem::replace(&mut s.rebuild_held_noted, true) {
                self.note(id, now, "rebuild restart held: too many in 10 min".into());
            }
            return;
        }
        s.rebuild_held_noted = false;
        s.rebuilt_restart = true;
        // The later cause is the one the row names (#1451).
        s.hand_restart = false;
        s.applied_restart = false;
        s.relaunch = false;
        s.rebuilds.push_back(now);
        match how {
            0 => {
                s.then_launch = true;
                s.exit_by = Some(now + EXIT_AFTER_PIPE);
                self.note(id, now, "new build; restarting".into());
                self.set_state(id, State::Restarting, None, out);
                out.push(Cmd::Exit { id: id.into() });
            }
            1 => {
                // Waiting out a crash delay: the new build starts now. The crash count stays.
                s.restart_at = Some(now);
                self.note(id, now, "new build; restarting now".into());
            }
            _ => {
                self.note(id, now, "new build; started with a fresh count".into());
                self.start_by_hand(id, false, out);
            }
        }
    }

    /// **Restart** on a running app (the driver's start check passed): the planned exit a
    /// rebuild uses, with no crash, planned exit or rebuild counted. Held (nothing happens)
    /// unless the app runs with no swap, update or other stop under way.
    fn restart_by_hand(&mut self, id: &str, now: Instant, out: &mut Vec<Cmd>) {
        let held = self.held(id);
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        if !s.enabled
            || held
            || s.withdrawn.is_some()
            || s.quarantined
            || s.needs_hub
            || s.state != State::Running
            || s.ended
            || s.update.is_some()
            || s.then_launch
            || s.applying
        {
            return;
        }
        s.hand_restart = true;
        // The later cause is the one the row names (#1451).
        s.rebuilt_restart = false;
        s.applied_restart = false;
        s.relaunch = false;
        s.then_launch = true;
        s.exit_by = Some(now + EXIT_AFTER_PIPE);
        self.note(id, now, "Restart chosen; restarting".into());
        self.set_state(id, State::Restarting, None, out);
        out.push(Cmd::Exit { id: id.into() });
    }

    /// [`Ev::RestartRefused`]: the line shows only under an app that still runs.
    fn restart_refused(&mut self, id: &str, line: Option<String>, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        let key = format!("module.{id}.restart_refused");
        match line {
            Some(l) if s.state == State::Running => {
                s.refused_shown = true;
                publish(out, key, Value::String(l));
            }
            None if s.refused_shown => {
                s.refused_shown = false;
                publish(out, key, Value::Null);
            }
            _ => {}
        }
    }

    /// Counts a crash at `now` and restarts with backoff, or stops after five in ten minutes.
    fn crash(&mut self, id: &str, now: Instant, out: &mut Vec<Cmd>) {
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        s.ended = true;
        s.ready_by = None;
        s.exit_by = None;
        if s.update
            .as_ref()
            .is_some_and(|u| u.phase == Phase::Swapping)
        {
            // The new version crashed: the swap is over; the crash path takes it from here.
            s.update = None;
        }
        s.crashes.retain(|t| now - *t < WINDOW);
        if s.crashes.is_empty() {
            s.run_restarts = 0;
        }
        s.crashes.push_back(now);
        let k = s.crashes.len();
        let name = s.name.clone();
        self.note(id, now, format!("crash {k} of {CRASH_LIMIT} in 10 min"));
        let Some(s) = self.slots.get_mut(id) else {
            return;
        };
        if k >= CRASH_LIMIT {
            s.restart_at = None;
            s.update = None;
            s.stops += 1;
            let recent = s
                .updated_at
                .is_some_and(|u| now.saturating_duration_since(u) < WINDOW);
            if let Some(to) = s.offered().filter(|_| recent) {
                // §7.8: back to the previous version by itself. It is said once it is done.
                s.updated_at = None;
                s.rolling = Some(Rolling::Auto(to));
                out.push(Cmd::RollBack { id: id.into() });
                return;
            }
            let stops = s.stops;
            let step = words::Recovery::for_stops(stops, s.offered().is_some()).id();
            self.note(
                id,
                now,
                format!("crash-stopped (stop {stops}); next step {step}"),
            );
            self.show_stopped(id, out);
            if self.notified.insert(id.into()) {
                let (title, body, actions) = words::stopped_notification(&name);
                out.push(Cmd::Notify {
                    id: id.into(),
                    title,
                    body,
                    actions,
                });
            }
            return;
        }
        s.run_restarts += 1;
        let delay = backoff(s.run_restarts);
        s.restart_at = Some(now + delay);
        s.planned_restart = false;
        self.set_state(
            id,
            State::Restarting,
            Some(words::crash_bar(&name, delay.as_secs(), k).0),
            out,
        );
        publish(
            out,
            format!("module.{id}.restart"),
            json!({"delay_s": delay.as_secs(), "crash": k, "of": CRASH_LIMIT}),
        );
    }

    /// Runs the timers due at `now`.
    pub fn tick(&mut self, now: Instant) -> Vec<Cmd> {
        let mut out = Vec::new();
        let ids: Vec<String> = self.slots.keys().cloned().collect();
        for id in ids {
            let s = self.slots.get_mut(&id).unwrap();
            if s.restart_at.is_some_and(|t| t <= now) {
                s.restart_at = None;
                if std::mem::take(&mut s.held) {
                    // The cap only stops the waiting: the module restarts, and the installer
                    // still running is not ended (an update that takes longer than the cap
                    // must not be cut off mid-install). No Kill here. What it left running
                    // stays the module's: listed in its ended instance's job, and ended by
                    // any later stop (turn off, withdrawn, quarantine, a held round, Remove).
                    self.note(
                        &id,
                        now,
                        "installer still running after 60 s; restarting anyway".into(),
                    );
                }
                let s = self.slots.get_mut(&id).unwrap();
                if s.enabled {
                    publish(&mut out, format!("module.{id}.restart"), Value::Null);
                    self.launch(&id, &mut out);
                }
                continue;
            }
            if s.applying && s.then_launch && s.exit_by.is_some_and(|t| t <= now) {
                // Ended to apply a turn-off (#1451) and no end was reported in time: nothing
                // is started beside what may still be there. It is ended once more and the
                // app reads as stopped; a late end starts nothing.
                s.exit_by = None;
                s.then_launch = false;
                s.ended = true;
                let instance = s.instance;
                out.push(Cmd::KillInstance {
                    id: id.clone(),
                    instance,
                });
                out.push(Cmd::Kill { id: id.clone() });
                // Loud: it may still be there as it was allowed before.
                log::error!(
                    "supervisor: {id}: ended to apply a turn-off and NOT SEEN TO EXIT; ended again, shown as stopped"
                );
                self.note(
                    &id,
                    now,
                    "ended to apply a turn-off; no end reported within 5 s: stopped".into(),
                );
                self.stopped_to_apply(&id, &mut out);
                continue;
            }
            if s.then_launch && s.exit_by.is_some_and(|t| t <= now) {
                // Asked to exit for a swap or Start again and still there: ended through its
                // job, not a crash; its exit starts the next instance.
                s.exit_by = None;
                let instance = s.instance;
                out.push(Cmd::KillInstance {
                    id: id.clone(),
                    instance,
                });
                continue;
            }
            if s.ready_by.is_some_and(|t| t <= now) || s.exit_by.is_some_and(|t| t <= now) {
                // No module.ready in 30 s (§7.5), or the pipe closed and it didn't exit: a crash.
                let line = if s.ready_by.is_some_and(|t| t <= now) {
                    "no module.ready within 30 s"
                } else {
                    "pipe closed; the process didn't exit within 5 s"
                };
                self.note(&id, now, line.into());
                let s = self.slots.get_mut(&id).unwrap();
                s.ready_by = None;
                s.exit_by = None;
                // A crash, not a stop: only this instance ends (#1450).
                let instance = s.instance;
                out.push(Cmd::KillInstance {
                    id: id.clone(),
                    instance,
                });
                self.crash(&id, now, &mut out);
                continue;
            }
            if s.adopt_by.is_some_and(|t| t <= now) {
                // Not back within the grace period: started fresh, not a crash (§7.9).
                s.adopt_by = None;
                s.ended = true;
                let instance = s.instance;
                out.push(Cmd::KillInstance {
                    id: id.clone(),
                    instance,
                });
                let held = self.held(&id);
                let s = self.slots.get_mut(&id).unwrap();
                if s.enabled && !held {
                    self.launch(&id, &mut out);
                }
            }
        }
        self.refresh_waiting(&mut out);
        out
    }
}

/// The history line an event leaves, for the events worth one (Copy diagnostics).
fn history_line(ev: &Ev, p: &Policy) -> Option<(String, String)> {
    let state = |id: &str| p.slots.get(id).map(|s| s.state);
    Some(match ev {
        Ev::Started { id, instance } => (id.clone(), format!("started instance {instance}")),
        Ev::LaunchFailed { id, reason } => (id.clone(), format!("launch failed: {reason}")),
        Ev::NotInstalled { id, path } => (id.clone(), format!("not installed: {path}")),
        Ev::NeedsOk { id } => (id.clone(), "launch refused: waits for the user's OK".into()),
        Ev::VersionMismatch {
            id,
            said,
            registered,
        } => (
            id.clone(),
            format!(
                "initialize refused: trust.mismatch, registered {registered}, it says {}",
                said.as_deref().unwrap_or("nothing")
            ),
        ),
        Ev::Adopted { id, instance } => (
            id.clone(),
            format!("taken back instance {instance} after a hub restart"),
        ),
        Ev::Earlier { id, why: Some(why) } => (
            id.clone(),
            format!("an earlier copy may still run ({})", why.id()),
        ),
        Ev::Earlier { id, why: None } => (id.clone(), "no earlier copy runs".into()),
        Ev::Ready { id } => (id.clone(), "module.ready".into()),
        Ev::Exited { id, instance, code } => {
            let current = p.slots.get(id).is_some_and(|s| s.instance == *instance);
            if !current {
                return None;
            }
            (id.clone(), format!("exited with code {}", exit_code(*code)))
        }
        Ev::HelperRunning { id, .. } => (id.clone(), "restart held for the installer".into()),
        Ev::HelperDone { id, .. } => (id.clone(), "installer finished; restarting".into()),
        Ev::PipeGone { id } => (id.clone(), "router connection closed".into()),
        Ev::Fault { id } => (id.clone(), "channel closed: rpc.frame-too-large".into()),
        Ev::Refused { id } => (
            id.clone(),
            "initialize refused: pid or exe hash check".into(),
        ),
        Ev::StartAgain { id } => (id.clone(), "step tried: start-again".into()),
        Ev::StartDefaults { id } => (id.clone(), "step tried: defaults".into()),
        Ev::GoBack { id } => (id.clone(), "step tried: go-back".into()),
        Ev::Kept { .. } | Ev::RolledBack { ok: true, .. } => return None,
        Ev::RolledBack { id, ok: false } => (id.clone(), "go back refused".into()),
        Ev::Updated {
            id,
            version,
            previous,
        } => (id.clone(), format!("updated {previous} -> {version}")),
        Ev::Enable { id } => (id.clone(), "enabled".into()),
        Ev::Disable { id } if state(id) == Some(State::CrashStopped) => {
            (id.clone(), "step tried: turn-off".into())
        }
        Ev::Disable { id } => (id.clone(), "disabled".into()),
        Ev::DisableUnsaved { id, .. } if state(id) == Some(State::CrashStopped) => {
            (id.clone(), "step tried: turn-off; off not saved".into())
        }
        Ev::DisableUnsaved { id, .. } => (id.clone(), "disabled; off not saved".into()),
        Ev::SavedBack {
            id,
            failed: Some(_),
        } => (id.clone(), "off not saved".into()),
        Ev::SavedBack { failed: None, .. } => return None,
        Ev::Revoked { id, version, .. } => {
            if p.slots.get(id).and_then(|s| s.withdrawn.as_deref()) == Some(version.as_str()) {
                return None;
            }
            (
                id.clone(),
                format!("stopped: its publisher withdrew {version} (catalog revocation)"),
            )
        }
        Ev::Cleared { id } => (id.clone(), "no longer withdrawn".into()),
        Ev::Check { id } => (id.clone(), "check for updates: started".into()),
        Ev::Checked { id, reached } => (
            id.clone(),
            if *reached {
                "check for updates: nothing newer".into()
            } else {
                "check for updates: couldn't reach the source".into()
            },
        ),
        Ev::NeedsHub { id } => (
            id.clone(),
            "not started: its manifest needs a newer hub (manifest.hub)".into(),
        ),
        Ev::Quarantine { id } => (
            id.clone(),
            "panels quarantined: two hub restarts while drawing them".into(),
        ),
        Ev::UpdateStaged {
            id,
            version,
            previous,
            asks,
        } => (
            id.clone(),
            format!(
                "update {previous} -> {version} staged{}",
                if asks.is_some() {
                    "; adds permissions, waits for Review"
                } else {
                    ""
                }
            ),
        ),
        Ev::Review { id } => (id.clone(), "update reviewed and approved".into()),
        Ev::NotNow { id } => (id.clone(), "update: not now".into()),
        Ev::Force { id } => (id.clone(), "update: forced".into()),
        Ev::Drained { id, busy } => (
            id.clone(),
            match busy {
                Some(r) => format!("drain: busy ({r})"),
                None => "drain: done".into(),
            },
        ),
        Ev::Idle { id } => (id.clone(), "module.idle".into()),
        // `rebuilt` and `reapply` leave their own lines (or none, when they do nothing).
        Ev::Rebuilt { .. } | Ev::Reapply { .. } | Ev::StopUnapplied { .. } => return None,
        // So does a Restart press; a refused one is the driver's log line.
        Ev::RestartByHand { .. } | Ev::RestartRefused { .. } => return None,
        Ev::Known { .. }
        | Ev::Activate { .. }
        | Ev::StartNormally
        | Ev::Round { .. }
        | Ev::Relaunched { .. }
        | Ev::Taking { .. }
        | Ev::Depends { .. } => return None,
    })
}

/// An exit code as decimal and, for Windows NTSTATUS-style codes, hex (`3221225477 (0xC0000005)`).
pub fn exit_code(code: i64) -> String {
    let u = code as u32;
    if code < 0 || u >= 0x8000_0000 {
        format!("{u} (0x{u:08X})")
    } else {
        code.to_string()
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "policy_taken_back_tests.rs"]
mod taken_back_tests;
