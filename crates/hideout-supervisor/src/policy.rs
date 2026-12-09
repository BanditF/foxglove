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
                    } else if s.at_enable
                        && !held
                        && matches!(s.state, State::InstallFailed | State::CrashStopped)
                    {
                        // The user's OK was given and the module turned on: it starts as Start
                        // again does. Safe mode, a withdrawn or blocked module start nothing.
                        self.start_by_hand(&id, false, &mut out);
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
mod history_tests {
    use super::*;

    /// Copy diagnostics' history: exit codes (hex for NTSTATUS), crash numbers, the stop and
    /// the ladder steps tried, in order.
    #[test]
    fn the_history_has_exit_codes_crashes_and_steps() {
        let mut p = Policy::new();
        let t0 = Instant::now();
        let id = "m.art".to_string();
        p.handle(
            Ev::Known {
                id: id.clone(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t0,
        );
        for n in 1..=5u64 {
            let t = t0 + Duration::from_secs(n);
            p.handle(
                Ev::Started {
                    id: id.clone(),
                    instance: n,
                },
                t,
            );
            p.handle(
                Ev::Exited {
                    id: id.clone(),
                    instance: n,
                    code: 0xC000_0005,
                },
                t,
            );
        }
        p.handle(
            Ev::StartAgain { id: id.clone() },
            t0 + Duration::from_secs(9),
        );
        let h: Vec<String> = p.history(&id).into_iter().map(|(_, l)| l).collect();
        assert!(
            h.contains(&"exited with code 3221225477 (0xC0000005)".to_string()),
            "{h:?}"
        );
        assert!(h.contains(&"crash 5 of 5 in 10 min".to_string()), "{h:?}");
        assert!(
            h.iter()
                .any(|l| l.starts_with("crash-stopped (stop 1); next step start-again")),
            "{h:?}"
        );
        assert_eq!(
            h.last().map(String::as_str),
            Some("step tried: start-again")
        );
        assert_eq!(p.stops(&id), 1);
        assert_eq!(exit_code(1), "1");
        assert_eq!(exit_code(-1), "4294967295 (0xFFFFFFFF)");
    }
}

/// #1534: a copy left from before a Hideout restart, and an app restarted because it couldn't
/// be taken back.
#[cfg(test)]
mod earlier_copy_tests {
    use super::*;

    const ID: &str = "m.art";

    fn known(enabled: bool, at_enable: bool) -> Ev {
        Ev::Known {
            id: ID.into(),
            name: "Art".into(),
            enabled,
            at_enable,
            previous: None,
        }
    }

    fn earlier(why: Option<Left>) -> Ev {
        Ev::Earlier { id: ID.into(), why }
    }

    /// #1561: what a launch asked for earlier says late neither ends an unsaved Off nor
    /// starts the app; a refused instance is still ended.
    #[test]
    fn a_late_launch_result_keeps_an_unsaved_off() {
        let t = Instant::now();
        let mut p = Policy::new();
        p.handle(known(true, true), t);
        p.handle(
            Ev::DisableUnsaved {
                id: ID.into(),
                why: crate::words::OffUnsaved::Unsaved,
            },
            t,
        );
        let id = || ID.to_string();
        for ev in [
            Ev::LaunchFailed {
                id: id(),
                reason: "no".into(),
            },
            Ev::NeedsOk { id: id() },
            Ev::NotInstalled {
                id: id(),
                path: "x".into(),
            },
            Ev::VersionMismatch {
                id: id(),
                said: None,
                registered: "1".into(),
            },
            Ev::Refused { id: id() },
            Ev::NeedsHub { id: id() },
        ] {
            let refused = matches!(ev, Ev::Refused { .. });
            let cmds = p.handle(ev, t);
            let ended = cmds
                .iter()
                .any(|c| matches!(c, Cmd::KillInstance { id, .. } if id == ID));
            assert_eq!(ended, refused, "{cmds:?}");
            assert_eq!(p.state(ID), Some(State::Off));
            assert!(p.off_is_unsaved(ID));
            assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        }
        // Start again then says what blocks it, and starts nothing.
        let cmds = p.handle(Ev::Enable { id: id() }, t);
        assert_eq!(p.state(ID), Some(State::NeedsHub));
        assert!(!p.off_is_unsaved(ID));
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
    }

    /// #1553: an Off that couldn't be saved is said before the state reads off, goes with every
    /// start, saved Off and removal, and holds the app off against a list read that still
    /// says on.
    #[test]
    fn an_unsaved_off_is_said_until_something_settles_it() {
        use crate::words::OffUnsaved;
        let t = Instant::now();
        let unsaved = || Ev::DisableUnsaved {
            id: ID.into(),
            why: OffUnsaved::Busy,
        };
        let mut p = Policy::new();
        p.handle(known(true, true), t);

        let cmds = p.handle(unsaved(), t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(fact(&cmds, "off"), Some(json!("busy")));
        let at = |k: &str| {
            let want = format!("module.{ID}.{k}");
            cmds.iter()
                .position(|c| matches!(c, Cmd::Publish { key, .. } if *key == want))
        };
        assert!(at("off") < at("state"));
        // A read that says off settles nothing here.
        assert_eq!(fact(&p.handle(known(false, true), t), "off"), None);
        // One that still says on starts nothing: still off, and still said.
        let cmds = p.handle(known(true, true), t);
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "state"), Some(json!("off")));
        assert_eq!(fact(&cmds, "off"), None);
        assert_eq!(p.enabled(ID), Some(false));
        assert_eq!(p.off_unsaved(), [ID]);
        // Start again releases it.
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "off"), Some(Value::Null));

        for settles in [
            Ev::Disable { id: ID.into() },
            Ev::Enable { id: ID.into() },
            Ev::SavedBack {
                id: ID.into(),
                failed: None,
            },
        ] {
            p.handle(unsaved(), t);
            assert_eq!(fact(&p.handle(settles, t), "off"), Some(Value::Null));
            assert!(p.off_unsaved().is_empty());
        }
        // Nothing to clear: nothing published.
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "off"), None);

        p.handle(unsaved(), t);
        assert!(p.forget(ID));
        assert!(p.off_unsaved().is_empty());
        // An app with no slot has the fact all the same.
        let cmds = p.handle(unsaved(), t);
        assert_eq!(fact(&cmds, "off"), Some(json!("busy")));
        // Learnt only now, from a file that says on: held off too.
        let cmds = p.handle(known(true, true), t);
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "state"), Some(json!("off")));
        assert_eq!(p.off_unsaved(), [ID]);
    }

    fn start_again() -> Ev {
        Ev::StartAgain { id: ID.into() }
    }

    fn launches(cmds: &[Cmd]) -> usize {
        cmds.iter()
            .filter(|c| matches!(c, Cmd::Launch { .. }))
            .count()
    }

    fn checks(cmds: &[Cmd]) -> usize {
        cmds.iter()
            .filter(|c| matches!(c, Cmd::CheckEarlier { .. }))
            .count()
    }

    /// The last value `cmds` publishes for the app's fact `k`; `None`: it isn't published.
    fn fact(cmds: &[Cmd], k: &str) -> Option<Value> {
        let key = format!("module.{ID}.{k}");
        cmds.iter().rev().find_map(|c| match c {
            Cmd::Publish { key: at, value } if *at == key => Some(value.clone()),
            _ => None,
        })
    }

    /// A hub restart that found a copy it couldn't account for.
    fn left(why: Left, at_enable: bool) -> (Policy, Vec<Cmd>) {
        let mut p = Policy::new();
        let t = Instant::now();
        let mut cmds = p.handle(earlier(Some(why)), t);
        cmds.extend(p.handle(known(true, at_enable), t));
        (p, cmds)
    }

    #[test]
    fn nothing_starts_beside_an_earlier_copy_and_the_row_says_why() {
        for why in [Left::Unchecked, Left::Unidentified, Left::NotEnded] {
            let (mut p, cmds) = left(why, true);
            assert_eq!((launches(&cmds), checks(&cmds)), (0, 0), "{why:?}");
            assert_eq!(p.state(ID), Some(State::InstallFailed));
            assert_eq!(fact(&cmds, "reason"), Some(json!(words::earlier_row(why))));
            assert_eq!(fact(&cmds, "earlier"), Some(json!(why.id())));
            assert_eq!(fact(&cmds, "failed"), Some(json!("earlier")));
            // No timer and no call starts it.
            assert_eq!(p.next_deadline(), None);
            let cmds = p.handle(Ev::Activate { id: ID.into() }, Instant::now());
            assert_eq!(launches(&cmds), 0, "{why:?}");
        }
    }

    #[test]
    fn try_again_looks_once_and_starts_only_when_the_copy_is_gone() {
        let (mut p, _) = left(Left::NotEnded, true);
        let t = Instant::now();
        let cmds = p.handle(start_again(), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 1));
        assert_eq!(fact(&cmds, "reason"), Some(json!(words::CHECKING_EARLIER)));
        assert_eq!(fact(&cmds, "earlier"), Some(json!("checking")));
        // Pressed again while the look runs: no second look.
        let cmds = p.handle(start_again(), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 0));
        // Still there: the row says why again.
        let cmds = p.handle(earlier(Some(Left::NotEnded)), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 0));
        assert_eq!(
            fact(&cmds, "reason"),
            Some(json!(words::earlier_row(Left::NotEnded)))
        );
        // Gone: it starts, once.
        assert_eq!(checks(&p.handle(start_again(), t)), 1);
        let cmds = p.handle(earlier(None), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (1, 0));
        assert_eq!(p.state(ID), Some(State::Starting));
        assert_eq!(fact(&cmds, "earlier"), Some(Value::Null));
        assert_eq!(fact(&cmds, "failed"), Some(Value::Null));
    }

    #[test]
    fn turning_it_off_keeps_the_fact_and_turning_it_on_looks_first() {
        let (mut p, _) = left(Left::Unidentified, true);
        let t = Instant::now();
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(fact(&cmds, "earlier"), None, "the fact stays");
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 1));
        // Turned off while the look runs: the answer starts nothing.
        p.handle(Ev::Disable { id: ID.into() }, t);
        let cmds = p.handle(earlier(None), t);
        assert_eq!(launches(&cmds), 0);
        assert_eq!(p.state(ID), Some(State::Off));
    }

    #[test]
    fn an_app_that_waits_for_its_first_use_only_gets_the_look() {
        let mut p = Policy::new();
        let t = Instant::now();
        p.handle(earlier(Some(Left::Unchecked)), t);
        p.handle(known(false, false), t);
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 1));
        let cmds = p.handle(earlier(None), t);
        assert_eq!(launches(&cmds), 0);
        assert_eq!(p.state(ID), Some(State::Idle));
        assert_eq!(fact(&cmds, "failed"), Some(Value::Null));
    }

    #[test]
    fn safe_mode_and_start_normally_start_nothing_beside_it() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        p.handle(earlier(Some(Left::Unchecked)), t);
        let cmds = p.handle(known(true, true), t);
        assert_eq!((launches(&cmds), checks(&cmds)), (0, 0));
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        let cmds = p.handle(Ev::StartNormally, t);
        assert_eq!(launches(&cmds), 0);
    }

    /// The next start of an app that was ended because it couldn't be taken back says so, also
    /// when that start waits for the app's first use. The line goes with the next state.
    #[test]
    fn the_restart_is_said_once_it_runs_again() {
        for at_enable in [true, false] {
            let mut p = Policy::new();
            let t = Instant::now();
            p.handle(Ev::Relaunched { id: ID.into() }, t);
            let mut cmds = p.handle(known(true, at_enable), t);
            if !at_enable {
                assert_eq!(launches(&cmds), 0);
                cmds = p.handle(Ev::Activate { id: ID.into() }, t);
            }
            assert_eq!(launches(&cmds), 1);
            assert_eq!(fact(&cmds, "relaunched"), None);
            p.handle(
                Ev::Started {
                    id: ID.into(),
                    instance: 1,
                },
                t,
            );
            let cmds = p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(fact(&cmds, "relaunched"), Some(json!(true)));
            let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
            assert_eq!(fact(&cmds, "relaunched"), Some(Value::Null));
        }
    }
}

#[cfg(test)]
mod safe_mode_tests {
    use super::*;

    fn known(id: &str, enabled: bool, at_enable: bool) -> Ev {
        Ev::Known {
            id: id.into(),
            name: id.into(),
            enabled,
            at_enable,
            previous: None,
        }
    }

    fn launches(cmds: &[Cmd]) -> Vec<String> {
        cmds.iter()
            .filter_map(|c| match c {
                Cmd::Launch { id } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    /// Safe mode starts nothing; Start normally starts each enabled module that starts at
    /// enable, once, and nothing that is off or waits for a call.
    #[test]
    fn start_normally_starts_the_enabled_modules() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        let mut cmds = Vec::new();
        for ev in [
            known("m.art", true, true),
            known("m.beat", true, true),
            known("m.call", true, false),
            known("m.off", false, true),
        ] {
            cmds.extend(p.handle(ev, t));
        }
        assert!(launches(&cmds).is_empty(), "safe mode started {cmds:?}");
        assert!(p
            .handle(
                Ev::Activate {
                    id: "m.call".into()
                },
                t
            )
            .is_empty());
        let cmds = p.handle(Ev::StartNormally, t);
        assert_eq!(launches(&cmds), ["m.art", "m.beat"]);
        assert!(!p.safe_mode);
        assert_eq!(p.state("m.art"), Some(State::Starting));
        // Pressed again (the tray and the banner): nothing starts twice.
        assert!(launches(&p.handle(Ev::StartNormally, t)).is_empty());
        // Activation works again outside safe mode.
        assert_eq!(
            launches(&p.handle(
                Ev::Activate {
                    id: "m.call".into()
                },
                t
            )),
            ["m.call"]
        );
        assert!(p
            .history("m.art")
            .iter()
            .any(|(_, l)| l == "safe mode ended: started normally"));
    }

    /// A search's rounds (#1033): in safe mode only the round's modules start; the next round
    /// stops the ones out of it (no crash, still enabled); `None` stops them all; activation
    /// stays held for modules out of the round; Start normally ends the round and starts all.
    #[test]
    fn rounds_start_their_half_and_stop_the_rest() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        for id in ["m.a", "m.b", "m.c"] {
            assert!(launches(&p.handle(known(id, true, true), t)).is_empty());
        }
        p.handle(known("m.off", false, true), t);
        let set = |ids: &[&str]| Some(ids.iter().map(|s| s.to_string()).collect());
        assert_eq!(p.startable().len(), 3);
        let cmds = p.handle(
            Ev::Round {
                on: set(&["m.a", "m.b", "m.off"]),
            },
            t,
        );
        assert_eq!(launches(&cmds), ["m.a", "m.b"]);
        p.handle(
            Ev::Started {
                id: "m.a".into(),
                instance: 1,
            },
            t,
        );
        p.handle(Ev::Ready { id: "m.a".into() }, t);
        p.handle(
            Ev::Started {
                id: "m.b".into(),
                instance: 1,
            },
            t,
        );
        assert!(launches(&p.handle(Ev::Activate { id: "m.c".into() }, t)).is_empty());
        let cmds = p.handle(Ev::Round { on: set(&["m.c"]) }, t);
        assert_eq!(launches(&cmds), ["m.c"]);
        let kills: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                Cmd::Kill { id } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(kills, ["m.a", "m.b"]);
        assert_eq!(p.state("m.a"), Some(State::Idle));
        // The killed instance's exit is no crash.
        p.handle(
            Ev::Exited {
                id: "m.a".into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.crashes("m.a", t), 0);
        assert_eq!(p.state("m.a"), Some(State::Idle));
        p.handle(
            Ev::Started {
                id: "m.c".into(),
                instance: 1,
            },
            t,
        );
        let cmds = p.handle(Ev::Round { on: None }, t);
        assert!(launches(&cmds).is_empty());
        assert!(cmds.contains(&Cmd::Kill { id: "m.c".into() }));
        assert!(p.safe_mode && p.round.is_none());
        let cmds = p.handle(Ev::StartNormally, t);
        assert_eq!(launches(&cmds), ["m.a", "m.b", "m.c"]);
    }

    /// An enabled row that is not started at enable rests idle and says so with a null state
    /// fact, so a waiter on the row (the sign-in copy) is answered at once.
    #[test]
    fn an_enabled_idle_row_publishes_its_state() {
        let mut p = Policy::new();
        let cmds = p.handle(known("m.rest", true, false), Instant::now());
        assert_eq!(p.state("m.rest"), Some(State::Idle));
        assert!(cmds.iter().any(|c| matches!(
            c,
            Cmd::Publish { key, value } if key == "module.m.rest.state" && value.is_null()
        )));
        assert!(launches(&cmds).is_empty());
    }

    /// Turn on in safe mode (#1033): saved on, not started, no state id (the row reads "On ·
    /// not started in safe mode"); Start normally then starts it.
    #[test]
    fn turn_on_in_safe_mode_waits_for_start_normally() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        p.handle(known("m.oak", false, true), t);
        assert_eq!(p.state("m.oak"), Some(State::Off));
        let cmds = p.handle(Ev::Enable { id: "m.oak".into() }, t);
        assert!(launches(&cmds).is_empty(), "safe mode started {cmds:?}");
        assert_eq!(p.state("m.oak"), Some(State::Idle));
        assert_eq!(State::Idle.id(), None);
        assert_eq!(launches(&p.handle(Ev::StartNormally, t)), ["m.oak"]);
    }

    /// The last `module.<id>.held` value published in `cmds`.
    fn held_fact<'a>(cmds: &'a [Cmd], id: &str) -> Option<&'a Value> {
        let want = format!("module.{id}.held");
        cmds.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if *key == want => Some(value),
            _ => None,
        })
    }

    /// `module.<id>.held` (#1517): true from Known in safe mode and before the state, null for
    /// an app on in a round, true again when a round drops it, null for all after Start
    /// normally. `held` answers the same, also for an app not known yet.
    #[test]
    fn the_held_fact_follows_safe_mode_and_the_round() {
        let mut p = Policy::new();
        p.safe_mode = true;
        let t = Instant::now();
        let cmds = p.handle(known("m.a", true, true), t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&json!(true)));
        let at = |key: &str| {
            cmds.iter()
                .position(|c| matches!(c, Cmd::Publish { key: k, .. } if k == key))
        };
        assert!(at("module.m.a.held") < at("module.m.a.state"), "{cmds:?}");
        let cmds = p.handle(known("m.off", false, true), t);
        assert_eq!(held_fact(&cmds, "m.off"), Some(&json!(true)));
        p.handle(known("m.b", true, true), t);
        assert!(p.held("m.a") && p.held("m.new"));
        let set = |ids: &[&str]| Some(ids.iter().map(|s| s.to_string()).collect());
        let cmds = p.handle(Ev::Round { on: set(&["m.a"]) }, t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&Value::Null));
        assert_eq!(held_fact(&cmds, "m.b"), Some(&json!(true)));
        assert_eq!(held_fact(&cmds, "m.off"), Some(&json!(true)));
        assert!(!p.held("m.a") && p.held("m.b"));
        let cmds = p.handle(Ev::Round { on: set(&["m.b"]) }, t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&json!(true)));
        assert_eq!(held_fact(&cmds, "m.b"), Some(&Value::Null));
        let cmds = p.handle(Ev::StartNormally, t);
        for id in ["m.a", "m.b", "m.off"] {
            assert_eq!(held_fact(&cmds, id), Some(&Value::Null), "{id}");
            assert!(!p.held(id), "{id}");
        }
        let cmds = p.handle(known("m.a", true, true), t);
        assert_eq!(held_fact(&cmds, "m.a"), Some(&Value::Null));
    }

    /// Step truth (#1517): the way out the held lines name works. A stopped app is held (Start
    /// again does nothing); after Start normally, also after Stop finding, it is not held and
    /// Start again starts it.
    #[test]
    fn a_stopped_app_starts_by_hand_after_start_normally() {
        for search in [false, true] {
            let mut p = Policy::new();
            let t = Instant::now();
            p.handle(known("m.a", true, true), t);
            let mut n = 0;
            while p.state("m.a") != Some(State::CrashStopped) {
                n += 1;
                assert!(n < 20, "never stopped");
                p.handle(
                    Ev::Started {
                        id: "m.a".into(),
                        instance: n,
                    },
                    t,
                );
                p.handle(
                    Ev::Exited {
                        id: "m.a".into(),
                        instance: n,
                        code: 1,
                    },
                    t,
                );
                if p.state("m.a") == Some(State::Restarting) {
                    p.tick(t + Duration::from_secs(120));
                }
            }
            p.safe_mode = true;
            if search {
                let on = Some(BTreeSet::from(["m.a".to_string()]));
                p.handle(Ev::Round { on }, t);
                // Stop finding.
                p.handle(Ev::Round { on: None }, t);
            }
            assert!(p.held("m.a"));
            let again = Ev::StartAgain { id: "m.a".into() };
            assert!(launches(&p.handle(again.clone(), t)).is_empty());
            // Start normally leaves a stopped app as it is.
            assert!(launches(&p.handle(Ev::StartNormally, t)).is_empty());
            assert!(!p.held("m.a"));
            assert_eq!(launches(&p.handle(again, t)), ["m.a"], "search {search}");
        }
    }
}

#[cfg(test)]
mod withdrawn_tests {
    use super::*;

    const ID: &str = "m.art";

    fn running(p: &mut Policy, t: Instant, previous: Option<&str>) {
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: previous.map(String::from),
            },
            t,
        );
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        p.handle(Ev::Ready { id: ID.into() }, t);
    }

    fn revoked(go_back: Option<&str>) -> Ev {
        Ev::Revoked {
            id: ID.into(),
            version: "0.5.0".into(),
            go_back: go_back.map(String::from),
        }
    }

    fn fact<'a>(cmds: &'a [Cmd], key: &str) -> Option<&'a Value> {
        let want = format!("module.{ID}.{key}");
        cmds.iter().rev().find_map(|c| match c {
            Cmd::Publish { key: k, value } if *k == want => Some(value),
            _ => None,
        })
    }

    fn count(cmds: &[Cmd], f: impl Fn(&Cmd) -> bool) -> usize {
        cmds.iter().filter(|c| f(c)).count()
    }

    /// Stopped, Withdrawn, one notification per version, and nothing starts it.
    #[test]
    fn a_withdrawn_running_module_stops_and_stays_stopped() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        let cmds = p.handle(revoked(Some("0.4.2")), t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Kill { .. })), 1);
        assert_eq!(p.state(ID), Some(State::Revoked));
        assert_eq!(fact(&cmds, "state"), Some(&json!("revoked")));
        assert_eq!(fact(&cmds, "reason"), Some(&json!(words::WITHDRAWN_LINE)));
        assert_eq!(fact(&cmds, "previous"), Some(&json!("0.4.2")));
        let notes: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Notify { .. }))
            .collect();
        assert_eq!(notes.len(), 1);
        if let Cmd::Notify { title, body, .. } = notes[0] {
            assert_eq!(title, "Art 0.5.0 was withdrawn");
            assert_eq!(body, "Its publisher withdrew it, so Hideout stopped it.");
        }
        assert!(cmds.contains(&Cmd::RememberNotified {
            id: ID.into(),
            version: "0.5.0".into()
        }));
        // Its exit afterwards is no crash; nothing restarts it.
        let cmds = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert!(cmds.is_empty(), "{cmds:?}");
        assert_eq!(p.crashes(ID, t), 0);
        // Start again, an activation, Enable and Start normally start nothing.
        for ev in [
            Ev::StartAgain { id: ID.into() },
            Ev::Activate { id: ID.into() },
            Ev::Enable { id: ID.into() },
            Ev::StartNormally,
        ] {
            let cmds = p.handle(ev.clone(), t);
            assert_eq!(
                count(&cmds, |c| matches!(c, Cmd::Launch { .. })),
                0,
                "{ev:?} started it"
            );
            assert_eq!(p.state(ID), Some(State::Revoked), "{ev:?}");
        }
        // Seen again: no second notification.
        let cmds = p.handle(revoked(Some("0.4.2")), t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Notify { .. })), 0);
    }

    /// A later sign-in: the card again (state revoked), no notification.
    #[test]
    fn a_withdrawal_notified_before_is_not_notified_again() {
        let mut p = Policy::new();
        p.already_notified(ID, "0.5.0");
        let t = Instant::now();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: false,
                previous: None,
            },
            t,
        );
        let cmds = p.handle(revoked(None), t);
        assert_eq!(p.state(ID), Some(State::Revoked));
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Notify { .. })), 0);
        // The stop reaches the driver also with no instance known to run (#1450).
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Kill { .. })), 1);
        // Another withdrawn version is a new event: notified once.
        let cmds = p.handle(
            Ev::Revoked {
                id: ID.into(),
                version: "0.5.1".into(),
                go_back: None,
            },
            t,
        );
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Notify { .. })), 1);
    }

    /// Turn off: Off (the dot goes), still withdrawn; a Turn on that arrives anyway doesn't
    /// start it.
    #[test]
    fn turned_off_it_stays_off_and_withdrawn() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(revoked(None), t);
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "state"), Some(&json!("off")));
        assert_eq!(p.withdrawn(ID), Some("0.5.0"));
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(p.state(ID), Some(State::Revoked));
        // Withdrawn while off: nothing to stop, no notification.
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: false,
                at_enable: true,
                previous: None,
            },
            t,
        );
        let cmds = p.handle(revoked(None), t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert!(cmds.iter().all(|c| !matches!(c, Cmd::Notify { .. })));
    }

    /// A launch refused only for the missing OK reads "Waits for your OK" and `failed` is `ok`,
    /// never the crash wording; a plain launch failure still says `launch` (not misreported).
    #[test]
    fn a_missing_ok_is_worded_as_waiting_and_a_failed_start_is_not_misreported() {
        let t = Instant::now();
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&cmds, "failed"), Some(&json!("ok")));
        assert_eq!(fact(&cmds, "reason"), Some(&json!(words::WAITS_FOR_OK)));
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: words::DIDNT_START.into(),
            },
            t,
        );
        assert_eq!(fact(&cmds, "failed"), Some(&json!("launch")));
        assert_eq!(fact(&cmds, "reason"), Some(&json!(words::DIDNT_START)));
    }

    /// The user's Allow turns the module on: a module that sat in `install-failed` is started,
    /// as Start again does. Safe mode and a module that is off for another reason start nothing
    /// extra, and a module that is already running is not started twice.
    #[test]
    fn turn_on_after_the_ok_starts_a_module_that_could_not_start() {
        let t = Instant::now();
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(
            count(&cmds, |c| matches!(c, Cmd::Launch { .. })),
            1,
            "{cmds:?}"
        );
        // Not turned on (no Enable): a missing OK alone starts nothing.
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        let cmds = p.handle(Ev::NeedsOk { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        // Safe mode: held, nothing starts.
        let mut p = Policy::new();
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        p.safe_mode = true;
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        // A running module: Enable starts nothing.
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
    }

    fn known_slot(p: &mut Policy, id: &str, at_enable: bool, t: Instant) {
        p.handle(
            Ev::Known {
                id: id.into(),
                name: id.into(),
                enabled: true,
                at_enable,
                previous: None,
            },
            t,
        );
    }

    /// An on-demand module (`at_enable` false) is not launched by an Allow or Turn on, even
    /// when it waited for the OK.
    #[test]
    fn an_on_demand_module_that_waited_for_the_ok_is_not_started_by_enable() {
        let t = Instant::now();
        let mut p = Policy::new();
        known_slot(&mut p, ID, false, t);
        p.handle(Ev::NeedsOk { id: ID.into() }, t);
        let cmds = p.handle(Ev::Enable { id: ID.into() }, t);
        assert_eq!(
            count(&cmds, |c| matches!(c, Cmd::Launch { .. })),
            0,
            "{cmds:?}"
        );
    }

    /// A missing OK raises no stopped or crash toast, and an Enable for one module never
    /// launches another module that also waits for its OK.
    #[test]
    fn a_missing_ok_raises_no_toast_and_one_enable_never_starts_another_module() {
        let t = Instant::now();
        let mut p = Policy::new();
        known_slot(&mut p, "a", true, t);
        known_slot(&mut p, "b", true, t);
        let cmds = p.handle(Ev::NeedsOk { id: "b".into() }, t);
        assert_eq!(
            count(&cmds, |c| matches!(c, Cmd::Notify { .. })),
            0,
            "{cmds:?}"
        );
        p.handle(Ev::NeedsOk { id: "a".into() }, t);
        let cmds = p.handle(Ev::Enable { id: "a".into() }, t);
        let launched: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Launch { .. }))
            .collect();
        assert_eq!(launched.len(), 1, "{cmds:?}");
        assert!(format!("{:?}", launched[0]).contains("\"a\""));
        assert_eq!(p.state("b"), Some(State::InstallFailed));
    }

    /// An adopted module whose program is gone, or that says another version than its
    /// registration: install-failed with the one sentence as its reason and `failed` saying
    /// which.
    #[test]
    fn adopted_failures_carry_their_one_sentence() {
        let t = Instant::now();
        let mut p = Policy::new();
        running(&mut p, t, None);
        let cmds = p.handle(
            Ev::NotInstalled {
                id: ID.into(),
                path: "C:/Apps/Art/art.exe".into(),
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&cmds, "failed"), Some(&json!("missing")));
        assert_eq!(
            fact(&cmds, "reason"),
            Some(&json!(
                "Art isn't installed on this PC \u{2014} it was registered from C:/Apps/Art/art.exe"
            ))
        );
        let mut p = Policy::new();
        running(&mut p, t, None);
        let mut cmds = p.handle(Ev::Refused { id: ID.into() }, t);
        cmds.extend(p.handle(
            Ev::VersionMismatch {
                id: ID.into(),
                said: Some("0.5.0".into()),
                registered: "0.4.0".into(),
            },
            t,
        ));
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        let last = |k: &str| {
            cmds.iter().rev().find_map(|c| match c {
                Cmd::Publish { key, value } if key == &format!("module.{ID}.{k}") => Some(value),
                _ => None,
            })
        };
        assert_eq!(last("failed"), Some(&json!("version")));
        assert_eq!(
            last("reason"),
            Some(&json!(
                "Art is version 0.5.0 but was registered as 0.4.0 \u{2014} register it again"
            ))
        );
    }

    /// Check for updates: checking, then nothing newer or couldn't check; a fixed version
    /// clears it and the module starts.
    #[test]
    fn check_for_updates_then_a_fixed_version_starts() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(revoked(None), t);
        let cmds = p.handle(Ev::Check { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "check"), Some(&json!("checking")));
        assert!(cmds.contains(&Cmd::CheckUpdates { id: ID.into() }));
        let cmds = p.handle(
            Ev::Checked {
                id: ID.into(),
                reached: true,
            },
            t,
        );
        assert_eq!(fact(&cmds, "check"), Some(&json!("none")));
        let cmds = p.handle(
            Ev::Checked {
                id: ID.into(),
                reached: false,
            },
            t,
        );
        assert_eq!(fact(&cmds, "check"), Some(&json!("failed")));
        let cmds = p.handle(Ev::Cleared { id: ID.into() }, t);
        assert_eq!(fact(&cmds, "check"), Some(&Value::Null));
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 1);
        assert_eq!(p.state(ID), Some(State::Starting));
        // Not withdrawn: a check does nothing.
        assert!(p.handle(Ev::Check { id: ID.into() }, t).is_empty());
    }

    /// Go back: only with a kept version that isn't withdrawn; a rollback, then a start.
    #[test]
    fn go_back_rolls_back_and_starts() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        p.handle(revoked(None), t);
        let cmds = p.handle(Ev::GoBack { id: ID.into() }, t);
        assert!(cmds.is_empty(), "no Go back without a version: {cmds:?}");
        p.handle(revoked(Some("0.4.2")), t);
        let mut cmds = p.handle(Ev::GoBack { id: ID.into() }, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        let ok = Ev::RolledBack {
            id: ID.into(),
            ok: true,
        };
        cmds.extend(p.handle(ok, t));
        let order: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::RollBack { .. } | Cmd::Launch { .. }))
            .collect();
        assert_eq!(
            order,
            [
                &Cmd::RollBack { id: ID.into() },
                &Cmd::Launch { id: ID.into() }
            ]
        );
        assert_eq!(p.withdrawn(ID), None);
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l == "stopped: its publisher withdrew 0.5.0 (catalog revocation)"));
    }

    /// A refused Go back: no start, the card stays, Go back goes and the version is named.
    #[test]
    fn a_refused_go_back_starts_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        p.handle(revoked(Some("0.4.2")), t);
        p.handle(Ev::GoBack { id: ID.into() }, t);
        let kept = Ev::Kept {
            id: ID.into(),
            kept: Some(Kept::Unlisted("0.4.2".into())),
        };
        p.handle(kept, t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(fact(&cmds, "previous"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unlisted"), Some(&json!("0.4.2")));
        assert_eq!(p.state(ID), Some(State::Revoked));
        let cmds = p.handle(Ev::GoBack { id: ID.into() }, t);
        assert!(cmds.is_empty(), "no Go back once unlisted: {cmds:?}");
    }

    /// A refused automatic rollback: no "Went back", no start, and the stopped card without
    /// Go back, naming the version.
    #[test]
    fn a_refused_automatic_rollback_says_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let updated = Ev::Updated {
            id: ID.into(),
            version: "0.5.0".into(),
            previous: "0.4.2".into(),
        };
        p.handle(updated, t);
        let mut cmds = Vec::new();
        for _ in 0..CRASH_LIMIT {
            p.crash(ID, t, &mut cmds);
        }
        let said =
            |c: &Cmd| matches!(c, Cmd::Notify { title, .. } if title.starts_with("Went back"));
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::RollBack { .. })), 1);
        assert_eq!(count(&cmds, said), 0);
        let kept = Ev::Kept {
            id: ID.into(),
            kept: Some(Kept::Unlisted("0.4.2".into())),
        };
        p.handle(kept, t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(count(&cmds, said), 0);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(p.state(ID), Some(State::CrashStopped));
        assert_eq!(fact(&cmds, "previous"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unlisted"), Some(&json!("0.4.2")));
        assert_ne!(fact(&cmds, "recovery"), Some(&json!("go-back")));
    }

    /// A refusal because the source's list isn't loaded: nothing starts, its own fact, and Go
    /// back returns once the version checks out.
    #[test]
    fn an_unchecked_kept_version_comes_back_when_it_checks_out() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        p.handle(revoked(Some("0.4.2")), t);
        p.handle(Ev::GoBack { id: ID.into() }, t);
        let kept = |kept| Ev::Kept {
            id: ID.into(),
            kept: Some(kept),
        };
        p.handle(kept(Kept::Unchecked("0.4.2".into())), t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
        assert_eq!(fact(&cmds, "previous"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unlisted"), Some(&Value::Null));
        assert_eq!(fact(&cmds, "unchecked"), Some(&json!("0.4.2")));
        let cmds = p.handle(kept(Kept::Usable("0.4.2".into())), t);
        assert_eq!(fact(&cmds, "previous"), Some(&json!("0.4.2")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&Value::Null));
    }

    /// A refused automatic rollback shows the last step with the line, then Go back once the
    /// version checks out.
    #[test]
    fn an_unchecked_automatic_rollback_ends_at_the_last_step() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let updated = Ev::Updated {
            id: ID.into(),
            version: "0.5.0".into(),
            previous: "0.4.2".into(),
        };
        p.handle(updated, t);
        let mut cmds = Vec::new();
        for _ in 0..CRASH_LIMIT {
            p.crash(ID, t, &mut cmds);
        }
        let kept = |kept| Ev::Kept {
            id: ID.into(),
            kept: Some(kept),
        };
        p.handle(kept(Kept::Unchecked("0.4.2".into())), t);
        let no = Ev::RolledBack {
            id: ID.into(),
            ok: false,
        };
        let cmds = p.handle(no, t);
        assert_eq!(p.state(ID), Some(State::CrashStopped));
        assert_eq!(fact(&cmds, "recovery"), Some(&json!("last")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&json!("0.4.2")));
        let cmds = p.handle(kept(Kept::Usable("0.4.2".into())), t);
        assert_eq!(fact(&cmds, "recovery"), Some(&json!("go-back")));
        assert_eq!(fact(&cmds, "previous"), Some(&json!("0.4.2")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&Value::Null));
    }

    /// A first crash stop has no Go back to wait for: no line about one.
    #[test]
    fn an_early_stop_says_nothing_of_an_unchecked_version() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, Some("0.4.2"));
        let mut cmds = Vec::new();
        for _ in 0..CRASH_LIMIT {
            p.crash(ID, t, &mut cmds);
        }
        let kept = Ev::Kept {
            id: ID.into(),
            kept: Some(Kept::Unchecked("0.4.2".into())),
        };
        let cmds = p.handle(kept, t);
        assert_eq!(fact(&cmds, "recovery"), Some(&json!("start-again")));
        assert_eq!(fact(&cmds, "unchecked"), Some(&Value::Null));
    }

    /// The search's Go back refused with no card up: the app says why, with its next step.
    #[test]
    fn a_refused_search_go_back_says_why_and_what_to_press() {
        let cases = [
            (
                Kept::Unlisted("0.4.2".into()),
                words::cant_go_back_try("0.4.2"),
            ),
            (
                Kept::Unchecked("0.4.2".into()),
                words::cant_check_back_try("0.4.2"),
            ),
        ];
        for (kept, said) in cases {
            let mut p = Policy::new();
            let t = Instant::now();
            let known = Ev::Known {
                id: ID.into(),
                name: "Art".into(),
                enabled: true,
                at_enable: true,
                previous: Some("0.4.2".into()),
            };
            p.handle(known, t);
            let kept = Ev::Kept {
                id: ID.into(),
                kept: Some(kept),
            };
            p.handle(kept, t);
            let no = Ev::RolledBack {
                id: ID.into(),
                ok: false,
            };
            let cmds = p.handle(no, t);
            assert_eq!(count(&cmds, |c| matches!(c, Cmd::Launch { .. })), 0);
            assert_eq!(p.state(ID), Some(State::InstallFailed));
            assert_eq!(fact(&cmds, "reason"), Some(&json!(said)));
            assert_eq!(fact(&cmds, "failed"), Some(&json!("launch")));
        }
    }

    /// A restart that was waiting is called off, and the crash bar's fact goes.
    #[test]
    fn a_waiting_restart_is_called_off() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::Restarting));
        let cmds = p.handle(revoked(None), t);
        assert_eq!(fact(&cmds, "restart"), Some(&Value::Null));
        assert_eq!(p.next_deadline(), None);
        assert!(p.tick(t + Duration::from_secs(120)).is_empty());
        assert_eq!(p.state(ID), Some(State::Revoked));
    }

    /// A turn-off while a crash restart waits: off, its countdown goes, and no timer is left
    /// to start it.
    #[test]
    fn turning_off_a_waiting_restart_starts_nothing_later() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let exit = Ev::Exited {
            id: ID.into(),
            instance: 1,
            code: 1,
        };
        let cmds = p.handle(exit, t);
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(fact(&cmds, "restart").is_some_and(|v| !v.is_null()));
        assert!(p.next_deadline().is_some());
        let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(fact(&cmds, "restart"), Some(&Value::Null));
        assert_eq!(p.next_deadline(), None);
        assert!(p.tick(t + Duration::from_secs(120)).is_empty());
        assert_eq!(p.state(ID), Some(State::Off));
    }

    /// A start by hand ends a crash restart's countdown, so a planned restart after it isn't
    /// read as one after a crash.
    #[test]
    fn a_start_ends_a_crash_restarts_countdown() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        let exit = Ev::Exited {
            id: ID.into(),
            instance: 1,
            code: 1,
        };
        let cmds = p.handle(exit, t);
        assert!(fact(&cmds, "restart").is_some_and(|v| !v.is_null()));
        let cmds = p.handle(Ev::StartAgain { id: ID.into() }, t);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Launch { .. })));
        assert_eq!(fact(&cmds, "restart"), Some(&Value::Null));
    }

    /// A turn-off of an app that reads Waiting turns off that app alone: what needs it goes on
    /// reading Waiting, and what it needs is left as it is.
    #[test]
    fn turning_off_a_waiting_app_leaves_the_others_as_they_are() {
        let mut p = Policy::new();
        let t = Instant::now();
        // "c" needs "b", which needs "a".
        for (n, id) in ["a", "b", "c"].into_iter().enumerate() {
            let known = Ev::Known {
                id: id.into(),
                name: id.to_uppercase(),
                enabled: true,
                at_enable: true,
                previous: None,
            };
            p.handle(known, t);
            let started = Ev::Started {
                id: id.into(),
                instance: n as u64 + 1,
            };
            p.handle(started, t);
            p.handle(Ev::Ready { id: id.into() }, t);
        }
        for (id, on) in [("b", "a"), ("c", "b")] {
            let on = BTreeSet::from([on.to_string()]);
            p.handle(Ev::Depends { id: id.into(), on }, t);
        }
        let exit = Ev::Exited {
            id: "a".into(),
            instance: 1,
            code: 1,
        };
        p.handle(exit, t);
        assert_eq!(p.state("b"), Some(State::Waiting));
        assert_eq!(p.state("c"), Some(State::Waiting));
        let cmds = p.handle(Ev::Disable { id: "b".into() }, t);
        assert_eq!(p.state("b"), Some(State::Off));
        assert_eq!(p.state("c"), Some(State::Waiting));
        assert_eq!(p.state("a"), Some(State::Restarting));
        let ends: Vec<&Cmd> = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Kill { .. } | Cmd::Launch { .. }))
            .collect();
        assert_eq!(ends, [&Cmd::Kill { id: "b".into() }]);
        // The restart that was due is the other app's alone.
        let cmds = p.tick(t + Duration::from_secs(120));
        assert!(!cmds.contains(&Cmd::Launch { id: "b".into() }), "{cmds:?}");
        assert_eq!(p.state("b"), Some(State::Off));
    }

    /// A module removed while its restart waited (#1054): forgotten, nothing starts later, and
    /// it isn't among the startable modules or its history.
    #[test]
    fn a_removed_module_is_forgotten() {
        let mut p = Policy::new();
        let t = Instant::now();
        running(&mut p, t, None);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(p.forget(ID));
        assert_eq!(p.state(ID), None);
        assert!(p.known().is_empty() && p.history(ID).is_empty());
        assert_eq!(p.next_deadline(), None);
        assert!(p.tick(t + Duration::from_secs(120)).is_empty());
        assert!(!p.forget(ID), "forgotten twice");
    }
}

/// Planned exits (§7.7, #1143 P7).
#[cfg(test)]
mod planned_tests {
    use super::*;

    const ID: &str = "m.fox";

    fn start(p: &mut Policy, t: Instant, instance: u64) {
        if instance == 1 {
            p.handle(
                Ev::Known {
                    id: ID.into(),
                    name: "Foxglove".into(),
                    enabled: true,
                    at_enable: true,
                    previous: None,
                },
                t,
            );
        }
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance,
            },
            t,
        );
        p.handle(Ev::Ready { id: ID.into() }, t);
    }

    fn exit(p: &mut Policy, t: Instant, instance: u64, code: i64) -> Vec<Cmd> {
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance,
                code,
            },
            t,
        )
    }

    fn launched(cmds: &[Cmd]) -> bool {
        cmds.iter().any(|c| matches!(c, Cmd::Launch { .. }))
    }

    #[test]
    fn the_code_is_the_documented_one() {
        assert_eq!(PLANNED_EXIT_CODE, 75);
    }

    #[test]
    fn a_planned_exit_restarts_without_counting() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        let cmds = exit(&mut p, t, 1, 75);
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert_eq!(p.crashes(ID, t), 0);
        assert!(!launched(&cmds));
        assert!(
            !cmds.iter().any(|c| matches!(c, Cmd::Notify { .. })),
            "no notification"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c,
                Cmd::Publish { key, value } if key.ends_with(".restart") && !value.is_null())),
            "no crash bar fact"
        );
        assert_eq!(p.restart_at(ID), Some(t + PLANNED_DELAY));
        let later = t + PLANNED_DELAY;
        assert!(launched(&p.tick(later)));
    }

    #[test]
    fn planned_exits_do_not_use_the_crash_budget_or_backoff() {
        let mut p = Policy::new();
        let t = Instant::now();
        // Four crashes, with a planned exit between each pair: the fifth crash still stops it,
        // and the planned ones changed neither the count nor the backoff.
        for n in 1..=4u64 {
            start(&mut p, t, 2 * n - 1);
            exit(&mut p, t, 2 * n - 1, 1);
            assert_eq!(p.crashes(ID, t), n as usize);
            start(&mut p, t, 2 * n);
            exit(&mut p, t, 2 * n, 75);
            assert_eq!(p.crashes(ID, t), n as usize);
            assert_eq!(p.state(ID), Some(State::Restarting));
        }
        start(&mut p, t, 9);
        exit(&mut p, t, 9, 1);
        assert_eq!(p.state(ID), Some(State::CrashStopped));
    }

    #[test]
    fn a_crash_is_still_counted_and_five_still_stop() {
        let mut p = Policy::new();
        let t = Instant::now();
        for n in 1..=5u64 {
            start(&mut p, t, n);
            exit(&mut p, t, n, 74);
            assert_eq!(p.crashes(ID, t), n as usize, "74 is a crash");
        }
        assert_eq!(p.state(ID), Some(State::CrashStopped));
    }

    #[test]
    fn planned_exits_alone_never_stop_it_until_the_loop_cap() {
        let mut p = Policy::new();
        let t = Instant::now();
        for n in 1..=PLANNED_LIMIT as u64 {
            start(&mut p, t, n);
            exit(&mut p, t, n, 75);
            assert_eq!(p.state(ID), Some(State::Restarting));
            assert_eq!(p.crashes(ID, t), 0);
        }
        // A module that exits 75 in a loop is counted from the next exit on.
        start(&mut p, t, 7);
        exit(&mut p, t, 7, 75);
        assert_eq!(p.crashes(ID, t), 1);
        // Once the window has passed, planned exits are free again.
        let later = t + WINDOW + Duration::from_secs(1);
        start(&mut p, later, 8);
        exit(&mut p, later, 8, 75);
        assert_eq!(p.crashes(ID, later), 0);
    }

    fn helper(p: &mut Policy, t: Instant, instance: u64, running: bool) -> Vec<Cmd> {
        let id = ID.to_string();
        p.handle(
            if running {
                Ev::HelperRunning { id, instance }
            } else {
                Ev::HelperDone { id, instance }
            },
            t,
        )
    }

    #[test]
    fn a_live_installer_holds_the_restart_until_it_ends() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        helper(&mut p, t, 1, true);
        // The usual 2 s pass and nothing starts.
        assert!(!launched(&p.tick(t + PLANNED_DELAY)));
        assert!(!launched(&p.tick(t + Duration::from_secs(30))));
        assert_eq!(p.state(ID), Some(State::Restarting));
        // The helper ends at 31 s: the restart follows after the usual short delay.
        let done = t + Duration::from_secs(31);
        helper(&mut p, done, 1, false);
        assert!(!launched(&p.tick(done)));
        assert!(launched(&p.tick(done + PLANNED_DELAY)));
        assert_eq!(p.crashes(ID, done), 0);
    }

    #[test]
    fn a_helper_that_never_ends_is_waited_for_at_most_the_cap() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        helper(&mut p, t, 1, true);
        assert!(!launched(
            &p.tick(t + HELPER_WAIT_CAP - Duration::from_secs(1))
        ));
        assert!(launched(&p.tick(t + HELPER_WAIT_CAP)));
        assert_eq!(p.crashes(ID, t), 0);
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l.contains("installer still running after 60 s")));
    }

    #[test]
    fn no_helper_restarts_after_the_usual_delay_and_stale_events_do_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        // Another instance's events change nothing.
        helper(&mut p, t, 7, true);
        assert_eq!(p.restart_at(ID), Some(t + PLANNED_DELAY));
        assert!(launched(&p.tick(t + PLANNED_DELAY)));
        // After the restart a late "done" for the old instance does not touch the new one.
        helper(&mut p, t + PLANNED_DELAY, 1, false);
        assert_eq!(p.restart_at(ID), None);
    }

    #[test]
    fn a_crash_is_never_held_and_stays_counted() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 1);
        // A helper event after a crash (it can't come from the driver) is ignored too.
        helper(&mut p, t, 1, true);
        assert_eq!(p.crashes(ID, t), 1);
        assert_eq!(p.restart_at(ID), Some(t + backoff(1)));
    }

    #[test]
    fn a_stop_during_the_hold_cancels_the_restart() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        exit(&mut p, t, 1, 75);
        helper(&mut p, t, 1, true);
        p.handle(Ev::Disable { id: ID.into() }, t);
        helper(&mut p, t, 1, false);
        assert!(!launched(&p.tick(t + HELPER_WAIT_CAP)));
    }

    #[test]
    fn a_planned_exit_of_a_stopped_instance_does_nothing() {
        let mut p = Policy::new();
        let t = Instant::now();
        start(&mut p, t, 1);
        // An exit of an older instance (not the one launched now) is ignored.
        let cmds = exit(&mut p, t, 99, 75);
        assert!(cmds.is_empty());
        assert_eq!(p.state(ID), Some(State::Running));
    }
}

#[cfg(test)]
mod rebuild_tests {
    use super::*;

    const ID: &str = "m.fox";

    fn running(p: &mut Policy, t: Instant) {
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Foxglove".into(),
                enabled: true,
                at_enable: true,
                previous: None,
            },
            t,
        );
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        p.handle(Ev::Ready { id: ID.into() }, t);
    }

    fn rebuilt(p: &mut Policy, t: Instant) -> Vec<Cmd> {
        p.handle(Ev::Rebuilt { id: ID.into() }, t)
    }

    fn launches(c: &[Cmd]) -> usize {
        c.iter().filter(|c| matches!(c, Cmd::Launch { .. })).count()
    }

    #[test]
    fn a_running_app_is_asked_to_exit_and_the_exit_starts_the_new_build() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = rebuilt(&mut p, t);
        assert!(c.contains(&Cmd::Exit { id: ID.into() }));
        assert_eq!(launches(&c), 0, "it starts when the old one is gone");
        assert_eq!(p.state(ID), Some(State::Restarting));
        let c = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 0,
            },
            t,
        );
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t), 0, "no crash counted");
    }

    #[test]
    fn an_exit_that_does_not_come_ends_through_the_job_not_as_a_crash() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        let c = p.tick(t + EXIT_AFTER_PIPE);
        let (id, instance) = (ID.to_string(), 1);
        assert!(c.contains(&Cmd::KillInstance { id, instance }));
        assert_eq!(p.crashes(ID, t), 0);
    }

    fn by_hand(p: &mut Policy, t: Instant) -> Vec<Cmd> {
        p.handle(Ev::RestartByHand { id: ID.into() }, t)
    }

    fn named_fact(c: &[Cmd], name: &str) -> Option<Value> {
        c.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if key == &format!("module.{ID}.{name}") => {
                Some(value.clone())
            }
            _ => None,
        })
    }

    #[test]
    fn a_restart_press_exits_then_launches_and_counts_nothing() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = by_hand(&mut p, t);
        assert!(c.contains(&Cmd::Exit { id: ID.into() }), "{c:?}");
        assert_eq!(launches(&c), 0, "it starts when the old one is gone");
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(by_hand(&mut p, t).is_empty(), "a second press does nothing");
        let c = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t), 0, "no crash counted");
        assert_eq!(named_fact(&c, "hand_restarted"), None, "not before it runs");
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 2,
            },
            t,
        );
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(named_fact(&c, "hand_restarted"), Some(json!(true)));
        assert_eq!(named_fact(&c, "rebuilt"), None);
        // The next other state takes the line away.
        let c = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(named_fact(&c, "hand_restarted"), Some(Value::Null));
    }

    #[test]
    fn a_restart_press_is_held_unless_the_app_just_runs() {
        let t = Instant::now();
        // Nothing known, off, waiting after a crash, and a rebuild's restart under way.
        let mut p = Policy::new();
        assert!(by_hand(&mut p, t).is_empty());
        running(&mut p, t);
        p.handle(Ev::Disable { id: ID.into() }, t);
        assert!(by_hand(&mut p, t).is_empty(), "off");
        let mut p = Policy::new();
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert!(by_hand(&mut p, t).is_empty(), "waiting after a crash");
        let mut p = Policy::new();
        running(&mut p, t);
        rebuilt(&mut p, t);
        assert!(by_hand(&mut p, t).is_empty(), "a swap is under way");
        // An update under way holds it too.
        let mut p = Policy::new();
        running(&mut p, t);
        p.slots.get_mut(ID).unwrap().applying = true;
        assert!(by_hand(&mut p, t).is_empty(), "a change is being applied");
        assert_eq!(p.state(ID), Some(State::Running));
    }

    #[test]
    fn a_refused_restart_shows_its_line_only_while_the_app_runs() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let refused = |p: &mut Policy, line: Option<&str>| {
            p.handle(
                Ev::RestartRefused {
                    id: ID.into(),
                    line: line.map(String::from),
                },
                t,
            )
        };
        assert!(refused(&mut p, None).is_empty());
        let c = refused(&mut p, Some("no"));
        assert_eq!(named_fact(&c, "restart_refused"), Some(json!("no")));
        assert_eq!(c.len(), 1, "nothing is stopped or started: {c:?}");
        assert_eq!(p.state(ID), Some(State::Running));
        let c = refused(&mut p, None);
        assert_eq!(named_fact(&c, "restart_refused"), Some(Value::Null));
        refused(&mut p, Some("no"));
        let c = by_hand(&mut p, t);
        assert_eq!(named_fact(&c, "restart_refused"), Some(Value::Null));
        assert!(refused(&mut p, Some("late")).is_empty(), "not running");
    }

    #[test]
    fn two_builds_in_a_row_make_one_restart() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        let c = rebuilt(&mut p, t);
        assert!(c.is_empty(), "the stop is already under way: {c:?}");
    }

    #[test]
    fn a_stopped_app_starts_with_a_fresh_count_and_a_crash_wait_is_cut_short() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let mut inst = 1;
        for n in 0..CRASH_LIMIT {
            let at = t + Duration::from_secs(n as u64);
            p.handle(
                Ev::Exited {
                    id: ID.into(),
                    instance: inst,
                    code: 1,
                },
                at,
            );
            if n + 1 < CRASH_LIMIT {
                // A rebuild during the wait: the new build starts now.
                assert_eq!(p.state(ID), Some(State::Restarting));
                assert!(p.restart_at(ID).is_some());
                inst += 1;
                p.handle(
                    Ev::Started {
                        id: ID.into(),
                        instance: inst,
                    },
                    at,
                );
            }
        }
        assert_eq!(p.state(ID), Some(State::CrashStopped));
        let c = rebuilt(&mut p, t + Duration::from_secs(9));
        assert_eq!(launches(&c), 1, "the new build is the fix");
        assert_eq!(p.crashes(ID, t + Duration::from_secs(9)), 0);
    }

    #[test]
    fn a_crash_wait_gives_way_to_the_new_build_without_clearing_the_count() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 1,
            },
            t,
        );
        assert_eq!(p.restart_at(ID), Some(t + backoff(1)));
        rebuilt(&mut p, t);
        assert_eq!(p.restart_at(ID), Some(t));
        assert_eq!(p.crashes(ID, t), 1, "still counted");
        assert_eq!(launches(&p.tick(t)), 1);
    }

    #[test]
    fn off_idle_and_safe_mode_do_nothing() {
        let t = Instant::now();
        // Off.
        let mut p = Policy::new();
        running(&mut p, t);
        p.handle(Ev::Disable { id: ID.into() }, t);
        assert!(rebuilt(&mut p, t).is_empty());
        // Idle (stopped by its own clean exit).
        let mut p = Policy::new();
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 0,
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::Idle));
        assert!(rebuilt(&mut p, t).is_empty());
        // Safe mode.
        let mut p = Policy::new();
        running(&mut p, t);
        p.safe_mode = true;
        assert!(rebuilt(&mut p, t).is_empty());
        // Unknown id.
        assert!(Policy::new()
            .handle(Ev::Rebuilt { id: "x".into() }, t)
            .is_empty());
    }

    #[test]
    fn the_flapping_cap_holds_the_twenty_first_restart_in_ten_minutes() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        for n in 0..REBUILD_LIMIT {
            let inst = n as u64 + 1;
            let at = t + Duration::from_secs(n as u64 * 5);
            let c = rebuilt(&mut p, at);
            assert!(c.contains(&Cmd::Exit { id: ID.into() }), "restart {n}");
            p.handle(
                Ev::Exited {
                    id: ID.into(),
                    instance: inst,
                    code: 0,
                },
                at,
            );
            p.handle(
                Ev::Started {
                    id: ID.into(),
                    instance: inst + 1,
                },
                at,
            );
            p.handle(Ev::Ready { id: ID.into() }, at);
        }
        let at = t + Duration::from_secs(REBUILD_LIMIT as u64 * 5);
        assert!(rebuilt(&mut p, at).is_empty(), "held");
        assert_eq!(p.state(ID), Some(State::Running), "still running as it was");
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l.contains("rebuild restart held")));
        // Ten minutes after the first, the window has room again.
        let later = t + WINDOW + Duration::from_secs(1);
        assert!(rebuilt(&mut p, later)
            .iter()
            .any(|c| matches!(c, Cmd::Exit { .. })));
    }

    fn rebuilt_fact(c: &[Cmd]) -> Option<Value> {
        c.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if key == &format!("module.{ID}.rebuilt") => {
                Some(value.clone())
            }
            _ => None,
        })
    }

    #[test]
    fn the_cap_note_is_written_once_per_full_window() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        for n in 0..REBUILD_LIMIT {
            let at = t + Duration::from_secs(n as u64 * 5);
            rebuilt(&mut p, at);
            let inst = n as u64 + 1;
            p.handle(
                Ev::Exited {
                    id: ID.into(),
                    instance: inst,
                    code: 0,
                },
                at,
            );
            p.handle(
                Ev::Started {
                    id: ID.into(),
                    instance: inst + 1,
                },
                at,
            );
            p.handle(Ev::Ready { id: ID.into() }, at);
        }
        let at = t + Duration::from_secs(REBUILD_LIMIT as u64 * 5);
        for k in 0..5 {
            rebuilt(&mut p, at + Duration::from_secs(k));
        }
        let held = p
            .history(ID)
            .iter()
            .filter(|(_, l)| l.contains("rebuild restart held"))
            .count();
        assert_eq!(held, 1);
    }

    #[test]
    fn a_wait_for_an_installer_helper_is_not_cut_short_by_a_build() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: i64::from(PLANNED_EXIT_CODE),
            },
            t,
        );
        p.handle(
            Ev::HelperRunning {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        let before = p.restart_at(ID);
        assert!(rebuilt(&mut p, t).is_empty());
        assert_eq!(p.restart_at(ID), before, "the hold stays");
    }

    #[test]
    fn the_rebuilt_line_shows_from_running_until_the_next_state_change() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = rebuilt(&mut p, t);
        assert_eq!(rebuilt_fact(&c), None, "not while it restarts");
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 1,
                code: 0,
            },
            t,
        );
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 2,
            },
            t,
        );
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(rebuilt_fact(&c), Some(json!(true)));
        // The next crash clears it.
        let c = p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: 2,
                code: 1,
            },
            t,
        );
        assert_eq!(rebuilt_fact(&c), Some(Value::Null));
    }

    // #1451: a turn-off that changes how the app is contained restarts what runs.

    fn reapply(p: &mut Policy, t: Instant) -> Vec<Cmd> {
        p.handle(
            Ev::Reapply {
                id: ID.into(),
                instance: None,
            },
            t,
        )
    }

    fn started(p: &mut Policy, t: Instant, instance: u64) -> Vec<Cmd> {
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance,
            },
            t,
        )
    }

    fn fact(c: &[Cmd], name: &str) -> Option<Value> {
        c.iter().rev().find_map(|c| match c {
            Cmd::Publish { key, value } if key == &format!("module.{ID}.{name}") => {
                Some(value.clone())
            }
            _ => None,
        })
    }

    fn applied(c: &[Cmd]) -> Vec<Applied> {
        c.iter()
            .filter_map(|c| match c {
                Cmd::Applied { how, .. } => Some(*how),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_turn_off_ends_the_running_app_at_once_and_its_end_starts_it_again() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let c = reapply(&mut p, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert!(
            !c.iter().any(|c| matches!(c, Cmd::Exit { .. })),
            "it is not asked first: until it has ended it runs as it was allowed before"
        );
        assert_eq!(launches(&c), 0, "it starts when the old one is gone");
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(applied(&c).is_empty(), "the answer waits for the outcome");
        // Its end is no crash, whatever its exit code.
        let c = exited(&mut p, t, 1, 1);
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t), 0);
        assert!(applied(&c).is_empty());
        let c = started(&mut p, t, 2);
        assert_eq!(applied(&c), [Applied::Restarted]);
    }

    /// Checklist 1: the line appears only after Running and goes at the next state change.
    #[test]
    fn the_restarted_line_shows_from_running_until_the_next_state_change() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let mut before = reapply(&mut p, t);
        before.extend(exited(&mut p, t, 1, 1));
        before.extend(started(&mut p, t, 2));
        assert_eq!(fact(&before, "restarted"), None, "not before it runs");
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Running));
        assert_eq!(fact(&c, "restarted"), Some(json!(true)));
        // The next state other than Running clears it, and a later start does not bring it back.
        let c = exited(&mut p, t, 2, 1);
        assert_eq!(fact(&c, "restarted"), Some(Value::Null));
        started(&mut p, t, 3);
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(fact(&c, "restarted"), None);
    }

    /// Checklist 6: a rebuild line and a restart line never show together; the later cause is
    /// the one the row names.
    #[test]
    fn a_rebuild_line_and_a_restart_line_never_show_together() {
        // A turn-off while the app restarts for a new build: the row names the turn-off.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        started(&mut p, t, 2);
        let c = p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(fact(&c, "restarted"), Some(json!(true)));
        assert_eq!(fact(&c, "rebuilt"), None);

        // A new build while the restarted line shows: the line goes before the rebuilt one
        // can show, and only the rebuilt one comes back.
        let later = t + Duration::from_secs(1);
        let mut c = rebuilt(&mut p, later);
        assert_eq!(fact(&c, "restarted"), Some(Value::Null));
        c.extend(exited(&mut p, later, 2, 0));
        c.extend(started(&mut p, later, 3));
        c.extend(p.handle(Ev::Ready { id: ID.into() }, later));
        assert_eq!(fact(&c, "rebuilt"), Some(json!(true)));
        assert_eq!(fact(&c, "restarted"), Some(Value::Null));

        // A new build right after the restart to apply started, before it is ready.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        started(&mut p, t, 2);
        let mut c = rebuilt(&mut p, t);
        c.extend(exited(&mut p, t, 2, 0));
        c.extend(started(&mut p, t, 3));
        c.extend(p.handle(Ev::Ready { id: ID.into() }, t));
        assert_eq!(fact(&c, "rebuilt"), Some(json!(true)));
        assert_eq!(fact(&c, "restarted"), None);
    }

    /// An app that can't be started again is stopped, and its row says why (checklist 3's
    /// facts: install-failed with `failed` = "apply").
    #[test]
    fn an_app_that_cant_restart_to_apply_is_stopped_and_says_so() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        let c = p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: words::DIDNT_START.into(),
            },
            t,
        );
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&c, "failed"), Some(json!("apply")));
        assert_eq!(
            fact(&c, "reason"),
            Some(json!(words::COULDNT_RESTART_TO_APPLY))
        );
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_eq!(fact(&c, "restarted"), None);
        // Start again starts it; no restarted line then, and a later failure reads as any other.
        let c = p.handle(Ev::StartAgain { id: ID.into() }, t);
        assert_eq!(launches(&c), 1);
        let c = p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: words::DIDNT_START.into(),
            },
            t,
        );
        assert_eq!(fact(&c, "failed"), Some(json!("launch")));
        assert!(applied(&c).is_empty());
    }

    #[test]
    fn a_restart_to_apply_that_may_not_start_ends_stopped() {
        // Turned off by the user while it restarts.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        let c = p.handle(Ev::Disable { id: ID.into() }, t);
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);

        // The program is gone.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        let c = p.handle(
            Ev::NotInstalled {
                id: ID.into(),
                path: "C:\\gone.exe".into(),
            },
            t,
        );
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_ne!(p.state(ID), Some(State::Restarting));
    }

    #[test]
    fn a_turn_off_with_nothing_running_restarts_nothing() {
        let (mut p, t) = (Policy::new(), Instant::now());
        // Not known at all.
        assert_eq!(applied(&reapply(&mut p, t)), [Applied::NotRunning]);
        // Known and stopped.
        running(&mut p, t);
        exited(&mut p, t, 1, 0);
        let c = reapply(&mut p, t);
        assert_eq!(applied(&c), [Applied::NotRunning]);
        assert_eq!(launches(&c), 0);
        assert_eq!(fact(&c, "restarted"), None);
        assert_eq!(p.state(ID), Some(State::Idle));
    }

    #[test]
    fn a_second_turn_off_during_the_restart_shares_its_answer() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        assert!(reapply(&mut p, t).is_empty());
        exited(&mut p, t, 1, 1);
        assert!(reapply(&mut p, t).is_empty(), "the launch is under way");
        assert_eq!(applied(&started(&mut p, t, 2)), [Applied::Restarted]);
    }

    /// Whoever waits for the restart's answer always gets one: an end that is not reported
    /// within the stop wait counts as stopped, and a late end starts nothing.
    #[test]
    fn a_restart_to_apply_with_no_end_reported_ends_stopped() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        assert_eq!(p.next_deadline(), Some(t + EXIT_AFTER_PIPE));
        assert!(applied(&p.tick(t + EXIT_AFTER_PIPE - Duration::from_millis(1))).is_empty());
        let c = p.tick(t + EXIT_AFTER_PIPE);
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&c, "failed"), Some(json!("apply")));
        assert_eq!(launches(&c), 0);
        let late = exited(&mut p, t + EXIT_AFTER_PIPE, 1, 1);
        assert_eq!(launches(&late), 0);
        assert_eq!(p.crashes(ID, t + EXIT_AFTER_PIPE), 0);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        // An end reported in time: no deadline is left to fire.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        exited(&mut p, t, 1, 1);
        started(&mut p, t, 2);
        assert!(applied(&p.tick(t + EXIT_AFTER_PIPE)).is_empty());
        assert_ne!(p.state(ID), Some(State::InstallFailed));
    }

    /// A turn-off that could not be recorded: the running app is stopped, not restarted.
    #[test]
    fn a_turn_off_that_cant_be_recorded_stops_the_running_app() {
        let stop = |p: &mut Policy, t| p.handle(Ev::StopUnapplied { id: ID.into() }, t);
        let (mut p, t) = (Policy::new(), Instant::now());
        // Nothing known, nothing running: nothing to do.
        assert!(stop(&mut p, t).is_empty());
        running(&mut p, t);
        let c = stop(&mut p, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert_eq!(launches(&c), 0);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        // Its own value and words: no restart was tried.
        assert_eq!(fact(&c, "failed"), Some(json!("unsaved")));
        assert_eq!(fact(&c, "reason"), Some(json!(words::STOPPED_UNSAVED)));
        assert_eq!(p.restart_at(ID), None);
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);
        assert_eq!(p.crashes(ID, t), 0);
        // Already stopped: ended once more, and nothing else is said.
        assert_eq!(stop(&mut p, t), [Cmd::Kill { id: ID.into() }]);
        // Start again is the way back.
        assert_eq!(launches(&p.handle(Ev::StartAgain { id: ID.into() }, t)), 1);
        // A restart to apply that is under way hears Stopped.
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        reapply(&mut p, t);
        let c = stop(&mut p, t);
        assert_eq!(applied(&c), [Applied::Stopped]);
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);
    }

    /// A turn-off that can't be recorded while the app is gone and due to come back (a
    /// restart after a crash): nothing starts it as it was allowed before.
    #[test]
    fn a_turn_off_that_cant_be_recorded_drops_a_pending_restart() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 0);
        let due = p
            .restart_at(ID)
            .expect("a restart after the crash is pending");
        let c = p.handle(Ev::StopUnapplied { id: ID.into() }, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }), "{c:?}");
        assert_eq!(launches(&c), 0);
        assert_eq!(p.restart_at(ID), None);
        assert_eq!(p.next_deadline(), None);
        assert_eq!(p.state(ID), Some(State::InstallFailed));
        assert_eq!(fact(&c, "failed"), Some(json!("unsaved")));
        assert_eq!(launches(&p.tick(due)), 0);
        assert_eq!(launches(&p.tick(due + Duration::from_secs(600))), 0);
        // Start again is the way back.
        assert_eq!(
            launches(&p.handle(Ev::StartAgain { id: ID.into() }, due)),
            1
        );
    }

    /// The driver's check after a start counts for that instance only.
    #[test]
    fn the_check_after_a_start_restarts_that_instance_only() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let stale = p.handle(
            Ev::Reapply {
                id: ID.into(),
                instance: Some(7),
            },
            t,
        );
        assert!(stale.is_empty());
        let c = p.handle(
            Ev::Reapply {
                id: ID.into(),
                instance: Some(1),
            },
            t,
        );
        assert!(c.contains(&Cmd::Kill { id: ID.into() }));
        assert_eq!(launches(&exited(&mut p, t, 1, 1)), 1);
    }

    /// A turn-off is not held for a helper an ended instance left running: it ends too.
    #[test]
    fn a_turn_off_ends_what_an_ended_instance_left_running() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        p.handle(
            Ev::HelperRunning {
                id: ID.into(),
                instance: 1,
            },
            t,
        );
        let c = reapply(&mut p, t);
        assert!(c.contains(&Cmd::Kill { id: ID.into() }));
        assert_eq!(applied(&c), [Applied::NotRunning]);
        assert_eq!(p.restart_at(ID), Some(t), "the held restart goes ahead");
    }

    // The stop for a rebuild is only ever sent after the driver verified and pinned the new
    // build (`rebuild_preflight`); these cover what the policy does once the swap is under way.

    fn exited(p: &mut Policy, t: Instant, inst: u64, code: i64) -> Vec<Cmd> {
        p.handle(
            Ev::Exited {
                id: ID.into(),
                instance: inst,
                code,
            },
            t,
        )
    }

    #[test]
    fn the_old_copy_crashing_mid_swap_still_starts_the_verified_build_once() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        // It dies badly instead of exiting cleanly.
        let c = exited(&mut p, t, 1, 139);
        assert_eq!(launches(&c), 1, "the new build starts: {c:?}");
        assert_eq!(p.crashes(ID, t), 0, "the swap's own exit is not a crash");
        // And nothing else starts later.
        assert_eq!(launches(&p.tick(t + Duration::from_secs(60))), 0);
    }

    #[test]
    fn an_old_copy_that_will_not_exit_is_killed_and_the_new_build_starts_once() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        let c = p.tick(t + EXIT_AFTER_PIPE);
        let (id, instance) = (ID.to_string(), 1);
        assert!(c.contains(&Cmd::KillInstance { id, instance }));
        assert_eq!(launches(&c), 0, "not before it is gone");
        let c = exited(&mut p, t + EXIT_AFTER_PIPE, 1, 1);
        assert_eq!(launches(&c), 1);
        assert_eq!(p.crashes(ID, t + EXIT_AFTER_PIPE), 0);
    }

    #[test]
    fn a_build_that_will_not_start_after_the_stop_ends_in_the_row_and_does_not_loop() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        assert_eq!(launches(&exited(&mut p, t, 1, 0)), 1);
        // The driver's launch check refused it (file gone, folder changed, trust changed).
        p.handle(
            Ev::LaunchFailed {
                id: ID.into(),
                reason: "Couldn't start".into(),
            },
            t,
        );
        assert_ne!(p.state(ID), Some(State::Running));
        assert_ne!(p.state(ID), Some(State::Restarting));
        for secs in [1, 5, 60, 600] {
            assert_eq!(
                launches(&p.tick(t + Duration::from_secs(secs))),
                0,
                "no start loop after {secs} s"
            );
        }
        assert_eq!(p.crashes(ID, t), 0);
    }

    #[test]
    fn a_second_trigger_during_the_stop_adds_no_second_stop_or_start() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        let first = rebuilt(&mut p, t);
        assert!(first.contains(&Cmd::Exit { id: ID.into() }));
        for _ in 0..3 {
            assert!(rebuilt(&mut p, t).is_empty());
        }
        assert_eq!(launches(&exited(&mut p, t, 1, 0)), 1, "one start in all");
    }

    #[test]
    fn the_new_build_crashing_right_after_the_swap_takes_the_crash_ladder_not_a_rebuild() {
        let (mut p, t) = (Policy::new(), Instant::now());
        running(&mut p, t);
        rebuilt(&mut p, t);
        exited(&mut p, t, 1, 0);
        p.handle(
            Ev::Started {
                id: ID.into(),
                instance: 2,
            },
            t,
        );
        let c = exited(&mut p, t + Duration::from_secs(1), 2, 1);
        assert_eq!(p.crashes(ID, t + Duration::from_secs(1)), 1);
        assert_eq!(p.state(ID), Some(State::Restarting));
        assert!(!c.contains(&Cmd::Exit { id: ID.into() }));
    }
}

/// #1450: turn off, a withdrawn version, quarantine and a search's round leave nothing of the
/// module running, whenever they arrive.
#[cfg(test)]
mod stop_tests {
    use super::*;

    const ID: &str = "m.stop";

    fn known(p: &mut Policy, t: Instant, enabled: bool) -> Vec<Cmd> {
        p.handle(
            Ev::Known {
                id: ID.into(),
                name: "Stop".into(),
                enabled,
                at_enable: true,
                previous: None,
            },
            t,
        )
    }

    fn started(p: &mut Policy, t: Instant, instance: u64) -> Vec<Cmd> {
        let id = ID.to_string();
        p.handle(Ev::Started { id, instance }, t)
    }

    fn exited(p: &mut Policy, t: Instant, instance: u64, code: i64) -> Vec<Cmd> {
        let id = ID.to_string();
        p.handle(Ev::Exited { id, instance, code }, t)
    }

    fn kills(cmds: &[Cmd]) -> usize {
        let kill = Cmd::Kill { id: ID.into() };
        cmds.iter().filter(|c| **c == kill).count()
    }

    /// How often `cmds` ends exactly instance `n`.
    fn ends(cmds: &[Cmd], n: u64) -> usize {
        let kill = Cmd::KillInstance {
            id: ID.into(),
            instance: n,
        };
        cmds.iter().filter(|c| **c == kill).count()
    }

    fn launched(cmds: &[Cmd]) -> bool {
        cmds.iter().any(|c| matches!(c, Cmd::Launch { .. }))
    }

    /// The four stops, each as the event the driver feeds.
    fn stops() -> Vec<(&'static str, Ev, State)> {
        let id = ID.to_string();
        vec![
            ("turn off", Ev::Disable { id: id.clone() }, State::Off),
            (
                "withdrawn",
                Ev::Revoked {
                    id: id.clone(),
                    version: "1.0.0".into(),
                    go_back: None,
                },
                State::Revoked,
            ),
            (
                "quarantine",
                Ev::Quarantine { id: id.clone() },
                State::Quarantined,
            ),
            (
                "round",
                Ev::Round {
                    on: Some(BTreeSet::new()),
                },
                State::Idle,
            ),
        ]
    }

    /// A policy for `stop`: a search's round only holds a module back in safe mode.
    fn policy(stop: &Ev) -> Policy {
        let mut p = Policy::new();
        p.safe_mode = matches!(stop, Ev::Round { .. });
        p.round = p.safe_mode.then(|| BTreeSet::from([ID.to_string()]));
        p
    }

    #[test]
    fn a_stop_reaches_the_driver_after_the_instance_has_ended() {
        for (what, stop, _) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            // Its process ended by itself: the policy knows of no running instance.
            exited(&mut p, t, 1, 0);
            assert_eq!(p.state(ID), Some(State::Idle), "{what}");
            assert_eq!(kills(&p.handle(stop, t)), 1, "{what}");
        }
    }

    #[test]
    fn a_stop_while_running_is_sent_once_and_a_second_stop_is_harmless() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(kills(&p.handle(stop.clone(), t)), 1, "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            // The ended process's exit and a repeated stop start nothing and count nothing.
            assert!(!launched(&exited(&mut p, t, 1, 1)), "{what}");
            assert!(!launched(&p.handle(stop, t)), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            assert_eq!(p.crashes(ID, t), 0, "{what}");
        }
    }

    #[test]
    fn a_stop_during_a_helper_hold_ends_the_hold() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
            let id = ID.to_string();
            p.handle(Ev::HelperRunning { id, instance: 1 }, t);
            assert!(p.helper_held(ID, 1), "{what}");
            assert!(!p.helper_held(ID, 2), "another instance holds nothing");
            assert_eq!(kills(&p.handle(stop, t)), 1, "{what}");
            assert!(!p.helper_held(ID, 1), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            // The helper's end, and the cap's time, start nothing afterwards.
            let id = ID.to_string();
            assert!(!launched(&p.handle(Ev::HelperDone { id, instance: 1 }, t)));
            assert!(!launched(&p.tick(t + HELPER_WAIT_CAP)), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
        }
    }

    /// The cap ends the waiting, not the installer: the restart goes ahead with no stop sent,
    /// and a stop afterwards still reaches the driver, which ends what was left running.
    #[test]
    fn the_cap_restarts_without_ending_the_helper_and_a_later_stop_ends_it() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
            let id = ID.to_string();
            p.handle(Ev::HelperRunning { id, instance: 1 }, t);
            let cmds = p.tick(t + HELPER_WAIT_CAP);
            assert!(launched(&cmds), "{what}: {cmds:?}");
            assert_eq!(kills(&cmds), 0, "{what}: the cap ended the installer");
            assert!(!cmds.iter().any(|c| matches!(c, Cmd::KillInstance { .. })));
            assert!(!p.helper_held(ID, 1), "{what}");
            // The module runs again; the helper's late end changes nothing.
            assert_eq!(kills(&started(&mut p, t, 2)), 0, "{what}");
            p.handle(Ev::Ready { id: ID.into() }, t);
            let id = ID.to_string();
            assert!(p.handle(Ev::HelperDone { id, instance: 1 }, t).is_empty());
            assert_eq!(p.state(ID), Some(State::Running), "{what}");
            // A stop afterwards ends everything of the module, the old helper included.
            assert_eq!(kills(&p.handle(stop, t)), 1, "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
        }
        // A helper that ended in time: the restart needs no stop.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        let id = ID.to_string();
        p.handle(Ev::HelperDone { id, instance: 1 }, t);
        let cmds = p.tick(t + PLANNED_DELAY);
        assert!(launched(&cmds) && kills(&cmds) == 0, "{cmds:?}");
    }

    /// After the cap, an end that is not a stop names its instance: what an earlier instance
    /// left running is ended only by a stop.
    #[test]
    fn after_the_cap_only_a_stop_ends_what_was_left_running() {
        type End = fn(&mut Policy, Instant) -> Vec<Cmd>;
        let ends_of: [(&str, End); 4] = [
            ("fault", |p, t| p.handle(Ev::Fault { id: ID.into() }, t)),
            ("refused", |p, t| p.handle(Ev::Refused { id: ID.into() }, t)),
            ("no ready", |p, t| p.tick(t + Duration::from_secs(31))),
            ("pipe gone", |p, t| {
                p.handle(Ev::Ready { id: ID.into() }, t);
                p.handle(Ev::PipeGone { id: ID.into() }, t);
                p.tick(t + Duration::from_secs(6))
            }),
        ];
        for (what, end) in ends_of {
            let (mut p, t) = (Policy::new(), Instant::now());
            known(&mut p, t, true);
            started(&mut p, t, 1);
            p.handle(Ev::Ready { id: ID.into() }, t);
            exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
            let id = ID.to_string();
            p.handle(Ev::HelperRunning { id, instance: 1 }, t);
            let t = t + HELPER_WAIT_CAP;
            assert!(launched(&p.tick(t)), "{what}");
            started(&mut p, t, 2);
            let cmds = end(&mut p, t);
            assert_eq!(kills(&cmds), 0, "{what}: {cmds:?}");
            assert_eq!(ends(&cmds, 2), 1, "{what}: {cmds:?}");
            // A stop still ends everything of the module.
            let cmds = p.handle(Ev::Disable { id: ID.into() }, t);
            assert_eq!(kills(&cmds), 1, "{what}: {cmds:?}");
        }
    }

    #[test]
    fn an_instance_that_arrives_after_a_stop_is_stopped() {
        for (what, stop, state) in stops() {
            let (mut p, t) = (policy(&stop), Instant::now());
            // The start is asked for and not yet answered when the stop comes.
            assert!(launched(&known(&mut p, t, true)), "{what}");
            assert_eq!(p.state(ID), Some(State::Starting), "{what}");
            p.handle(stop, t);
            assert_eq!(p.state(ID), Some(state), "{what}");
            // The instance arrives: stopped, never ready, never running.
            assert_eq!(ends(&started(&mut p, t, 1), 1), 1, "{what}");
            p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(p.state(ID), Some(state), "{what}");
            assert_eq!(p.next_deadline(), None, "{what}: a timer was left");
            // Its end is not a crash and starts nothing.
            assert!(!launched(&exited(&mut p, t, 1, 1)), "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            assert_eq!(p.crashes(ID, t), 0, "{what}");
            assert!(p
                .history(ID)
                .iter()
                .any(|(_, l)| l == "instance 1 stopped: it may not run"));
        }
    }

    #[test]
    fn an_instance_of_a_module_that_needs_a_newer_hub_or_is_gone_is_stopped() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        p.handle(Ev::NeedsHub { id: ID.into() }, t);
        assert_eq!(ends(&started(&mut p, t, 1), 1), 1);
        assert_eq!(p.state(ID), Some(State::NeedsHub));
        // Removed while its start was under way: no slot, and still nothing runs.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        assert!(p.forget(ID));
        assert_eq!(ends(&started(&mut p, t, 1), 1), 1);
        assert_eq!(p.state(ID), None);
    }

    #[test]
    fn a_wanted_start_and_the_start_after_turning_on_again_run() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        assert_eq!(kills(&started(&mut p, t, 1)), 0);
        p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Running));
        p.handle(Ev::Disable { id: ID.into() }, t);
        exited(&mut p, t, 1, 1);
        assert!(launched(&p.handle(Ev::Enable { id: ID.into() }, t)));
        assert_eq!(kills(&started(&mut p, t, 2)), 0);
        p.handle(Ev::Ready { id: ID.into() }, t);
        assert_eq!(p.state(ID), Some(State::Running));
    }

    #[test]
    fn a_taken_back_instance_that_may_not_run_is_stopped() {
        let adopted = |p: &mut Policy, t: Instant| {
            let id = ID.to_string();
            p.handle(Ev::Adopted { id, instance: 4 }, t)
        };
        // Wanted: taken back as before, with its grace period.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        exited(&mut p, t, 0, 0);
        assert_eq!(kills(&adopted(&mut p, t)), 0);
        assert_eq!(p.state(ID), Some(State::Starting));
        assert_eq!(p.next_deadline(), Some(t + GRACE));
        // Off.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, false);
        assert_eq!(ends(&adopted(&mut p, t), 4), 1);
        assert_eq!(p.state(ID), Some(State::Off));
        assert_eq!(p.next_deadline(), None);
        // Withdrawn, quarantined, waiting for a newer hub.
        for (what, stop, state) in stops().into_iter().skip(1).take(2) {
            let (mut p, t) = (Policy::new(), Instant::now());
            known(&mut p, t, true);
            exited(&mut p, t, 0, 0);
            p.handle(stop, t);
            assert_eq!(ends(&adopted(&mut p, t), 4), 1, "{what}");
            assert_eq!(p.state(ID), Some(state), "{what}");
            p.handle(Ev::Ready { id: ID.into() }, t);
            assert_eq!(p.state(ID), Some(state), "{what}");
        }
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        p.handle(Ev::NeedsHub { id: ID.into() }, t);
        assert_eq!(ends(&adopted(&mut p, t), 4), 1);
        assert_eq!(p.state(ID), Some(State::NeedsHub));
        // Safe mode starts nothing and takes nothing back.
        let (mut p, t) = (Policy::new(), Instant::now());
        p.safe_mode = true;
        known(&mut p, t, true);
        assert_eq!(ends(&adopted(&mut p, t), 4), 1);
        assert_eq!(p.state(ID), Some(State::Idle));
        assert_eq!(p.next_deadline(), None);
    }

    /// A turned-away instance is ended by its number: the instance that runs by then, wanted,
    /// is left alone. An older instance arriving after a later one changes nothing either.
    #[test]
    fn ending_a_turned_away_instance_never_ends_a_later_one() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 5);
        p.handle(Ev::Ready { id: ID.into() }, t);
        let cmds = started(&mut p, t, 3);
        assert_eq!((ends(&cmds, 3), kills(&cmds)), (1, 0), "{cmds:?}");
        assert_eq!(p.instance(ID), 5);
        assert_eq!(p.state(ID), Some(State::Running));
        // The older one's exit is not the running one's.
        assert!(exited(&mut p, t, 3, 1).is_empty());
        assert_eq!(p.state(ID), Some(State::Running));
    }

    /// Safe mode starts no module, by hand either (§7.10): Start again, Start with default
    /// settings and Go back ask for no launch and change nothing while it holds the module.
    #[test]
    fn a_hand_start_in_safe_mode_starts_nothing() {
        let hand = |id: String| {
            [
                Ev::StartAgain { id: id.clone() },
                Ev::StartDefaults { id: id.clone() },
                Ev::GoBack { id },
            ]
        };
        let (mut p, t) = (Policy::new(), Instant::now());
        p.safe_mode = true;
        known(&mut p, t, true);
        assert_eq!(p.state(ID), Some(State::Idle));
        for ev in hand(ID.to_string()) {
            let cmds = p.handle(ev, t);
            assert!(!launched(&cmds), "{cmds:?}");
            assert_eq!(p.state(ID), Some(State::Idle));
        }
        assert!(p
            .history(ID)
            .iter()
            .any(|(_, l)| l == "not started: safe mode holds it"));
        // Quarantined in safe mode: Start again does not lift the quarantine.
        p.handle(Ev::Quarantine { id: ID.into() }, t);
        assert!(!launched(&p.handle(Ev::StartAgain { id: ID.into() }, t)));
        assert_eq!(p.state(ID), Some(State::Quarantined));
        // In the search's round a hand start works as before.
        p.round = Some(BTreeSet::from([ID.to_string()]));
        assert!(launched(&p.handle(Ev::StartAgain { id: ID.into() }, t)));
        // And after Start normally.
        let (mut p, t) = (Policy::new(), Instant::now());
        p.safe_mode = true;
        known(&mut p, t, true);
        p.handle(Ev::StartNormally, t);
        started(&mut p, t, 1);
        exited(&mut p, t, 1, 0);
        assert!(launched(&p.handle(Ev::StartAgain { id: ID.into() }, t)));
    }

    /// A hand start while a restart is held for a helper: the helper is ended first, then the
    /// module starts.
    #[test]
    fn a_hand_start_during_a_helper_hold_ends_the_helper_first() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        assert!(p.helper_held(ID, 1));
        assert_eq!(p.state(ID), Some(State::Restarting));
        let cmds = p.handle(Ev::StartAgain { id: ID.into() }, t);
        let kill = cmds.iter().position(|c| *c == Cmd::Kill { id: ID.into() });
        let launch = cmds.iter().position(|c| matches!(c, Cmd::Launch { .. }));
        assert!(kill.is_some() && kill < launch, "{cmds:?}");
        assert!(!p.helper_held(ID, 1));
        // The helper's end starts nothing more.
        let id = ID.to_string();
        assert!(!launched(&p.handle(Ev::HelperDone { id, instance: 1 }, t)));
        assert!(!launched(&p.tick(t + HELPER_WAIT_CAP)));
    }

    /// A planned exit no restart is held for (the module was turned off, or its end was
    /// already counted): what it left running has no hold to run on under.
    #[test]
    fn a_planned_exit_with_no_restart_due_holds_nothing() {
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        p.handle(Ev::Disable { id: ID.into() }, t);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        assert!(!p.helper_held(ID, 1));
        assert_eq!(p.state(ID), Some(State::Off));
        // An end already counted as a stop: the planned code after it holds nothing.
        let (mut p, t) = (Policy::new(), Instant::now());
        known(&mut p, t, true);
        started(&mut p, t, 1);
        p.handle(Ev::Ready { id: ID.into() }, t);
        exited(&mut p, t, 1, 0);
        exited(&mut p, t, 1, i64::from(PLANNED_EXIT_CODE));
        let id = ID.to_string();
        p.handle(Ev::HelperRunning { id, instance: 1 }, t);
        assert!(!p.helper_held(ID, 1));
        assert_eq!(p.next_deadline(), None);
    }
}

#[cfg(test)]
#[path = "policy_taken_back_tests.rs"]
mod taken_back_tests;
