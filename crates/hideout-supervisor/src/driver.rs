// SPDX-License-Identifier: MIT
//! Drives the [`Policy`] with real processes (Windows): launches in Job Objects (§7.5, §7.7),
//! the launch check the router runs at `initialize`, adoption after a hub restart (§7.9: pid,
//! start time, program path and exe hash from `run\instances.json`, then a fresh Job Object;
//! #986, #1534),
//! `run\instances.json`, stderr to each module's log, and one timer thread that sleeps until
//! the policy's next deadline. Notices ends by events only: a thread per instance blocks on its
//! process handle; the router reports the pipe closing (no heartbeats, #281).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hideout_contract::capability::has_switch;
use hideout_contract::module::DataPolicy;
use hideout_registry::hub_config::HubConfig;
use hideout_registry::inventory::Inventory;
use hideout_registry::{Kept, NoAddition, Registry};
use hideout_router::server::{user, Hub};
use hideout_router::{ModuleEntry, Out, Router};
use serde_json::Value;

use crate::contain::{Held, Open};
use crate::data_choice::{resolve, DataChoice, DataRule};
use crate::instances::{
    self, Instances, Left, Listed, Match, Member, Record, RunMode, Seen, TakeBack,
};
use crate::policy::{Applied, Cmd, Ev, Policy, Staged, State};
use crate::sha256_file;
use crate::win::{self, Caps, Job, MemoryAsk, Process, Watch};
use crate::words;

/// A notification for the shell (§7.7): title, body, buttons, the module it is about.
pub type Notifier = Box<dyn FnMut(&str, &str, &str, &[String]) + Send>;

/// Whether a copy of an app is open on its own now, verified or not ([`Supervisor::start_beside`]).
pub type CopyOpen<'a> = &'a dyn Fn(&str) -> bool;

/// Fetches the catalog of a module's source now and accepts it into the hub's trust store
/// (§12.4): one fetch, no retry loop. `Err` says why the source couldn't be reached. The
/// catalog fetch registers one; without one, Check for updates reads "Couldn't check" (#1026).
pub type Refresh = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// The end of a Remove from Hideout that had to wait for the module to stop: `Ok` when it is
/// gone, `Err` (plain reason in the log, not for the screen) when it could not be removed. The
/// shell sets one to tell the Modules page without polling.
pub type RemoveDone = Arc<dyn Fn(&str, Result<(), String>) + Send + Sync>;

/// Why [`Supervisor::finish_removal`] did not finish. The reasons are for the log, not for the
/// screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotFinished {
    /// The saved list of apps can't be read, or is in a format this hub doesn't know: nothing
    /// was deleted.
    ListNotRead,
    /// The saved list of apps was being saved elsewhere, so it could not be held: nothing was
    /// deleted.
    ListBusy,
    /// Not every secret saved for the app could be deleted. The rest of the cleanup was still
    /// tried.
    SecretsKept(String),
    /// The rest of the removal is done (record, secrets) but the data the user asked to delete
    /// was kept: a delete that failed, an app installed again or running, or a Hideout that was
    /// not checked ([`DATA_NOT_CHECKED`]). The text says why. Finish removing can try again,
    /// except for [`DATA_NOT_CHECKED`], which gives the same answer.
    DataKept(String),
    /// Anything else: the app runs or is listed, or a file or the settings file failed.
    Other(String),
}

/// Why a Delete that was asked for kept the data: what the app's maker says about its data could
/// not be read (no readable manifest, a lab app, no record, or this run of Hideout never saw the
/// Remove), so nothing was checked and nothing is deleted.
pub const DATA_NOT_CHECKED: &str =
    "Hideout couldn't check that it may delete its data, so it kept it";

/// The log's reason when the list could not be held.
fn not_held(e: &std::io::Error) -> String {
    format!("the list of apps could not be held: {e}")
}

/// Which addition of an app a Remove was asked about ([`hideout_registry::secrets_addition`],
/// read when it was asked).
type Asked = Result<Option<String>, NoAddition>;

/// What the saved list of apps says of one app.
#[derive(PartialEq)]
enum OnList {
    Gone,
    /// With the addition it holds.
    Listed(Option<String>),
    /// A lab module: its folder adds it, the saved list never holds it.
    Lab,
    NotRead,
}

fn on_list(home: &Path, id: &str) -> OnList {
    match (
        hideout_registry::listed_now(home, id),
        hideout_registry::secrets_addition(home, id),
    ) {
        (None, _) | (_, Err(NoAddition::ListNotRead(_))) => OnList::NotRead,
        (Some(false), Err(NoAddition::NotListed)) => OnList::Gone,
        (Some(true), Ok(addition)) => OnList::Listed(addition),
        (Some(false), Ok(_)) => OnList::Lab,
        // The two reads disagree: nothing is decided from them.
        (Some(true), Err(NoAddition::NotListed)) => OnList::NotRead,
    }
}

/// What Copy diagnostics says about a withdrawal (#1026).
#[derive(Clone, Debug, Default)]
struct Withdrawal {
    version: String,
    reason: String,
    source: String,
    at: Option<SystemTime>,
    leases_ended: usize,
    /// The last Check for updates: when, and what came of it.
    last_check: Option<(SystemTime, String)>,
}

/// A manifest's `activation.on`; `["enable"]` when it names none (or can't be read).
fn activation_of(manifest: Option<&hideout_contract::module::Module>) -> Vec<String> {
    manifest
        .map(|m| m.activation_on.clone())
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| vec!["enable".into()])
}

/// Whether the app starts when it is turned on (`activation.on` has `enable`), as its `Known`
/// says. An app on `open` or `call` rests until asked.
pub(crate) fn starts_at_enable(manifest: Option<&hideout_contract::module::Module>) -> bool {
    activation_of(manifest).iter().any(|a| a == "enable")
}

/// What the router and the policy learn of an installed module, at the start and when it
/// joins later (#1076): its router entry with the manifest's name and `call` activation, and
/// its `Known` (`None` when the manifest has no `run`: nothing to start).
fn known_event(
    reg: &Registry,
    id: &str,
    manifest: Option<&hideout_contract::module::Module>,
) -> (Option<ModuleEntry>, Option<Ev>) {
    let activation = activation_of(manifest);
    let on_call = activation.iter().any(|a| a == "call");
    let name = manifest.map_or_else(|| id.to_string(), |m| m.name.clone());
    let entry = ModuleEntry::from_registry(reg, id).map(|mut e| {
        e.activate_on_call = on_call;
        e.name = name.clone();
        e
    });
    let runs = manifest.is_some_and(|m| m.run.is_some());
    let ev = runs.then(|| Ev::Known {
        id: id.into(),
        name,
        enabled: reg.hub.enabled(id),
        at_enable: starts_at_enable(manifest),
        previous: reg
            .inventory
            .modules
            .get(id)
            .and_then(|m| m.previous.clone()),
    });
    (entry, ev)
}

/// An installed manifest as the supervisor reads it: the module (`None`: unreadable), or one
/// whose `hub` this hub doesn't serve (§7.8 needs-hub), with the `Known` it is learnt by.
// Short-lived, once per module read: the size difference doesn't matter.
#[allow(clippy::large_enum_variant)]
enum Read {
    Module(Option<hideout_contract::module::Module>),
    NeedsHub(Vec<Ev>),
}

fn read_manifest(reg: &Registry, id: &str) -> Read {
    match reg.manifest_checked(id) {
        Err(e) if e.id() == Some(NEEDS_HUB) => {
            // The hub went back a version, or the module joined needing a newer one: known, so
            // its row and card read Needs a newer Hideout (§7.8), never started.
            log::warn!("supervisor: {id}: {e}; needs a newer hub");
            Read::NeedsHub(vec![Ev::Known {
                id: id.into(),
                // Its head's name (#1096): the rest of the file isn't read.
                name: reg.module_name(id),
                enabled: reg.hub.enabled(id),
                at_enable: false,
                previous: reg
                    .inventory
                    .modules
                    .get(id)
                    .and_then(|m| m.previous.clone()),
            }])
        }
        m => Read::Module(m.ok()),
    }
}

/// What the app list's two files hold now, to tell a change to them from any other change
/// in the folder (a save that failed leaves one too).
fn list_stamp(home: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for file in ["inventory.json", "hideout.toml"] {
        std::fs::read(home.join(file)).ok().hash(&mut h);
    }
    h.finish()
}

/// The root-cause graph's edges from `id` (§4.4), when it has any.
fn depends_event(id: &str, m: Option<&hideout_contract::module::Module>) -> Option<Ev> {
    let on = depends_on(m?);
    (!on.is_empty()).then(|| Ev::Depends { id: id.into(), on })
}

/// `run\withdrawn-notified.json`: the withdrawn versions already notified (`id@version`), so a
/// later sign-in shows the card and the dot but no second notification (decision 3, 11/10).
fn notified_path(home: &Path) -> PathBuf {
    home.join("run").join("withdrawn-notified.json")
}

fn load_notified(home: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(notified_path(home))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| {
            v["notified"].as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
        })
        .unwrap_or_default()
}

fn save_notified(home: &Path, set: &BTreeSet<String>) -> std::io::Result<()> {
    let path = notified_path(home);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    hideout_acl::write_replace(
        &path,
        &serde_json::to_vec_pretty(&serde_json::json!({ "notified": set }))?,
    )
}

/// What the launch check compares (§7.5): the pid the hub started or took back, and its exe.
#[derive(Clone, Debug)]
struct Expected {
    pid: u32,
    exe: PathBuf,
    sha256: String,
    /// The canonical full path of the verified image (#1155-B); what a keyboard grant is
    /// compared with.
    canon: String,
    /// The write-locked program file while the instance runs (#1155-B); `None` for one taken
    /// back whose file could not be pinned.
    pin: Option<Arc<crate::pin::Pin>>,
}

/// One running instance.
struct Live {
    instance: u64,
    pid: u32,
    /// Its Job Object; `None` for one taken back that couldn't be put in a fresh job.
    job: Option<Arc<Job>>,
    /// Its process, for one taken back (a started one is ended through its job).
    process: Option<Arc<Process>>,
}

impl Live {
    fn kill(&self, code: u32) {
        if let Some(j) = &self.job {
            j.kill(code);
        }
        if let Some(p) = &self.process {
            p.kill(code);
        }
    }
}

/// How long a process just ended is waited for before it counts as not ended (#1534), in ms.
const END_WAIT_MS: u32 = 5_000;

/// The pause between a starting hub's tries to read `run\instances.json`.
const READ_PAUSE: Duration = Duration::from_millis(50);

/// Ends a process positively identified as a recorded one ([`instances::identify`]) through its
/// own handle, never by name, and says what follows: only one seen to end loses its record.
fn end_identified(p: Option<&Process>) -> TakeBack {
    instances::after_end(p.is_some_and(|p| {
        p.kill(1);
        p.ended_within(END_WAIT_MS)
    }))
}

/// What settling the last hub's records asks of this PC's processes, so that every step of it
/// is testable without one.
trait Processes {
    /// A handle on one process.
    type Handle;
    /// When this PC last started (FILETIME).
    fn booted(&self) -> Option<u64>;
    /// One look at a pid. The handle, when there is one, is on that very process and can end it.
    fn look(&mut self, pid: u32) -> (Seen, Option<Self::Handle>);
    /// Ends the process behind `p`, the one `id`'s record names, with everything in its job
    /// when that job can be told to be the app's, and says what follows.
    fn end(&mut self, id: &str, rec: &Record, p: Option<&Self::Handle>) -> TakeBack;
    /// The process `id`'s record names has gone: says so if its job still holds processes,
    /// which nothing can tell to be the app's.
    fn gone(&mut self, _id: &str, _rec: &Record) {}
}

/// [`Processes`] on this PC, for the supervisor whose records are settled.
struct ThisPc<'a>(&'a Supervisor);

impl Processes for ThisPc<'_> {
    type Handle = Arc<Process>;

    fn booted(&self) -> Option<u64> {
        Some(win::booted())
    }

    fn look(&mut self, pid: u32) -> (Seen, Option<Arc<Process>>) {
        let (seen, handle) = instances::look(pid);
        (seen, handle.map(Arc::new))
    }

    fn end(&mut self, id: &str, rec: &Record, p: Option<&Arc<Process>>) -> TakeBack {
        let job = p.and_then(|p| self.0.own_job(id, rec, p));
        match &job {
            Some(job) => job.kill(1),
            None => log::warn!(
                "supervisor: {id}: its job can't be opened; only pid {} is ended, and anything \
                 it started that still runs can't be identified",
                rec.pid
            ),
        }
        let next = end_identified(p.map(Arc::as_ref));
        // Listed while anything in it lives, so a later stop or Remove ends it.
        if let Some(job) = job {
            self.0.retire(id, Arc::new(job));
        }
        next
    }

    fn gone(&mut self, id: &str, rec: &Record) {
        if self.0.lists(&rec.job) {
            return;
        }
        let left = self.0.open_job_of(id, &rec.job);
        let left = left.and_then(|j| j.active_processes().ok());
        if let Some(n) = left.filter(|n| *n > 0) {
            log::warn!(
                "supervisor: {id}: {n} process(es) run in the job of an instance that ended \
                 while Hideout was away; they can't be identified, so none is ended"
            );
        }
    }
}

/// Whether `job` holds a process; one that can't be asked counts as holding some.
fn alive(job: &Job) -> bool {
    job.active_processes().map_or(true, |n| n > 0)
}

/// Settles every record the last hub left (§7.9), wanted or not: what it left is taken back
/// (`adopt`) or ended, by its own pid only, never by name (#986). One that can be neither keeps
/// its record, marked (#1534). Answers the instances taken back, and what the rows say of the
/// others' copies.
fn settle_left<P: Processes>(
    records: &Mutex<Instances>,
    left: BTreeMap<String, Record>,
    runnable: &BTreeSet<String>,
    procs: &mut P,
    mut adopt: impl FnMut(&str, &Record, &P::Handle) -> Result<(), String>,
) -> (Vec<Ev>, Vec<Ev>) {
    let booted = procs.booted();
    let mut adopted = Vec::new();
    let mut told = Vec::new();
    for (id, mut rec) in left {
        let (seen, handle) = procs.look(rec.pid);
        // A stdio module's pipes went with the last hub; it can't reconnect.
        let wanted = runnable.contains(&id) && !rec.token.is_empty();
        let found = instances::identify(&rec, &seen, booted);
        let mut next = instances::take_back(found, rec.earlier.is_some(), handle.is_some(), wanted);
        if let (TakeBack::Adopt, Some(p)) = (next, &handle) {
            match adopt(&id, &rec, p) {
                Ok(()) => {
                    adopted.push(Ev::Adopted {
                        id,
                        instance: rec.instance,
                    });
                    continue;
                }
                Err(e) => {
                    log::warn!("supervisor: {id} not taken back: {e}");
                    next = TakeBack::End;
                }
            }
        }
        if next == TakeBack::End {
            log::info!(
                "supervisor: {id} (pid {}), left by the last hub, is being ended",
                rec.pid
            );
            next = procs.end(&id, &rec, handle.as_ref());
            // An app that was to be taken back and starts again says so on its row.
            if next == TakeBack::Drop && wanted {
                told.push(Ev::Relaunched { id: id.clone() });
            }
        }
        // Before `records` is locked: the question looks at the listed jobs (lock order:
        // `retired`, then `records`).
        if found == Match::No {
            procs.gone(&id, &rec);
        }
        let mut records = records.lock().unwrap();
        if let TakeBack::Keep(why) = next {
            log::warn!(
                "supervisor: {id}: pid {} may still be the copy the last hub started ({}); \
                 neither taken back nor ended, its record is kept",
                rec.pid,
                why.id()
            );
            rec.leave(why, win::filetime_now());
            records.modules.insert(id.clone(), rec);
            told.push(Ev::Earlier { id, why: Some(why) });
        } else {
            if found == Match::No {
                log::info!(
                    "supervisor: {id} not taken back: what ran as pid {} has ended",
                    rec.pid
                );
            }
            records.modules.remove(&id);
        }
    }
    (adopted, told)
}

/// One look at the copy `id`'s record was left for: one that is gone loses its record, one
/// positively identified is ended, and any other stays on record (`Some`: why). A record that
/// wasn't left behind is not touched, nor is one written since the look began.
fn look_again<P: Processes>(records: &Mutex<Instances>, id: &str, procs: &mut P) -> Option<Left> {
    let rec = records.lock().unwrap().modules.get(id).cloned()?;
    rec.earlier?;
    let (seen, handle) = procs.look(rec.pid);
    let found = instances::identify(&rec, &seen, procs.booted());
    let mut next = instances::take_back(found, true, handle.is_some(), false);
    if next == TakeBack::End {
        log::info!(
            "supervisor: {id}: ending the earlier copy (pid {})",
            rec.pid
        );
        next = procs.end(id, &rec, handle.as_ref());
    } else if found == Match::No {
        procs.gone(id, &rec);
    }
    let why = match next {
        TakeBack::Keep(why) => Some(why),
        _ => None,
    };
    let mut records = records.lock().unwrap();
    let same = records
        .modules
        .get(id)
        .is_some_and(|r| r.instance == rec.instance && r.pid == rec.pid);
    match why {
        Some(why) if same => {
            if let Some(r) = records.modules.get_mut(id) {
                r.leave(why, win::filetime_now());
            }
        }
        None if same => {
            records.modules.remove(id);
        }
        _ => {}
    }
    why
}

/// The supervisor's [`Watch`] on its listed jobs: the thread waiting on it ends when the
/// supervisor goes.
struct Watching(Arc<Watch>);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.quit();
    }
}

/// How long the notices of the listed jobs are gathered: however fast processes come and go in
/// them, the records are written once in this time for it at most (#1588).
const GATHER: Duration = Duration::from_secs(1);

/// Writes the listed jobs' processes down anew when one starts or ends in them (#1588).
fn watch_listed(me: Weak<Inner>, watch: Arc<Watch>) {
    while watch.changed(GATHER) {
        let Some(inner) = me.upgrade() else { return };
        Supervisor(inner).save_records();
    }
}

/// Puts `now`, what runs in a listed job, in place of what was written for it. Nothing found,
/// or processes that can't be listed, leaves what was written: an ended process identifies
/// nothing, and a later look may find it again (#1588).
fn write_members(written: &mut Vec<Member>, now: Option<Vec<(u32, u64)>>) {
    let now = now.into_iter().flatten();
    let now: Vec<Member> = now.map(|(pid, started)| Member { pid, started }).collect();
    if !now.is_empty() {
        *written = now;
    }
}

/// The answer to a Turn on or Turn off asked from a window (#1553).
#[derive(Debug, PartialEq, Eq)]
pub enum Turned {
    /// Saved.
    Saved,
    /// Not saved. `busy`: another writer held the settings file for the whole wait.
    Refused { why: String, busy: bool },
    /// A later choice for the app came first, so nothing was done for this one.
    Superseded,
    /// The saving thread failed: whether it was saved is not known.
    Lost,
}

impl Turned {
    fn of(saved: Result<(), String>, busy: bool) -> Turned {
        match saved {
            Ok(()) => Turned::Saved,
            Err(why) => Turned::Refused { why, busy },
        }
    }
}

/// Whether a save failed because another writer held the settings file.
fn held_by_writer(saved: &Result<(), hideout_registry::Failure>) -> bool {
    saved
        .as_ref()
        .err()
        .is_some_and(|e| words::OffUnsaved::of(e) == words::OffUnsaved::Busy)
}

/// Why [`Supervisor::begin_hand_over`] refuses while a Turn off waits: the caller then starts
/// nothing, by any route. Never shown.
pub const OFF_PENDING: &str = "a Turn off is still being saved";

/// What [`Supervisor::turn_off_then`] runs once the app's instance has exited.
pub type OnExit = Box<dyn FnOnce() + Send>;

/// What [`Supervisor::ask_turn_on`] and [`Supervisor::ask_turn_off`] answer at once.
#[derive(Debug, PartialEq, Eq)]
pub enum TurnAsk {
    Now(Turned),
    /// The saving thread has it, and gives the answer to the caller's [`TurnDone`].
    Saving,
}

/// Gets a waiting choice's number and its answer, once. The answer is current only while the
/// number is still [`Supervisor::latest_choice`].
pub type TurnDone = Box<dyn FnOnce(u64, Turned) + Send>;

#[derive(Default)]
struct Choices {
    /// The number of each app's latest choice.
    latest: BTreeMap<String, u64>,
    /// Waiting for the saving thread: the choice's number, and whether it is a Turn on.
    saving: BTreeMap<String, (u64, bool)>,
    /// A Turn off chosen and not settled yet, by its number: while it is here nothing starts
    /// the app.
    off: BTreeMap<String, u64>,
    /// Handed to the saving thread and not answered, so no later choice overtakes one.
    queued: usize,
    saver: Option<Sender<Waiting>>,
}

/// One choice on its way to the saving thread.
struct Waiting {
    sup: Supervisor,
    id: String,
    on: bool,
    nth: u64,
    done: TurnDone,
}

impl Waiting {
    fn run(self) {
        let saved = catch_unwind(AssertUnwindSafe(|| {
            self.sup.save_waiting(&self.id, self.on, self.nth)
        }));
        self.finish(saved.unwrap_or(Turned::Lost));
    }

    fn finish(self, turned: Turned) {
        let Waiting {
            sup, id, nth, done, ..
        } = self;
        // The counts first, so nothing below can leave them behind.
        {
            let mut c = sup.choices();
            c.queued -= 1;
            if c.saving.get(&id).is_some_and(|(n, _)| *n == nth) {
                c.saving.remove(&id);
            }
            if c.off.get(&id) == Some(&nth) {
                c.off.remove(&id);
            }
        }
        // A panic in either must not end the saving thread: choices wait behind this one.
        let busy = matches!(turned, Turned::Refused { busy: true, .. });
        if matches!(turned, Turned::Refused { .. } | Turned::Lost)
            && catch_unwind(AssertUnwindSafe(|| sup.end_saving(&id, nth, busy))).is_err()
        {
            log::error!("supervisor: {id}: its unsaved choice could not be said");
        }
        if catch_unwind(AssertUnwindSafe(|| done(nth, turned))).is_err() {
            log::error!("supervisor: {id}: the answer to its choice could not be given");
        }
    }
}

/// The saving thread: it blocks on its channel and ends with the supervisor. A thread that
/// couldn't start drops the receiver, so the send fails and is answered as lost.
fn start_saver() -> Sender<Waiting> {
    let (send, jobs) = std::sync::mpsc::channel::<Waiting>();
    let started = std::thread::Builder::new()
        .name("hideout-choices".into())
        .spawn(move || jobs.into_iter().for_each(Waiting::run));
    if let Err(e) = started {
        log::error!("supervisor: the saving thread didn't start: {e}");
    }
    send
}

struct Inner {
    home: PathBuf,
    hub: Hub,
    policy: Mutex<Policy>,
    live: Mutex<BTreeMap<String, Live>>,
    /// Jobs of ended instances that still hold processes, with the module's id: a child that
    /// outlives its module is still a module process for the caller check (#1178), until the
    /// job is empty. Only a planned exit's helper hold leaves one running (#1159); every other
    /// end, and every stop of that module, ends the job (#1450).
    /// What each entry says is kept in `run\instances.json`, so a restarted hub lists the job
    /// again (#1516).
    retired: Mutex<Vec<(Listed, Arc<Job>)>>,
    /// Tells when processes start or end in a listed job; `None` if Windows gave none.
    watch: Option<Watching>,
    /// Rolls over-cap module logs at hub start, at handle close and at flush (#1830); growth that
    /// is never flushed is not noticed, so one run is not bounded by it. Ends with the supervisor.
    _log_watch: Option<crate::log_watch::LogWatch>,
    expected: Arc<Mutex<BTreeMap<String, Expected>>>,
    /// The program hash of each app's latest start, kept after it ends: a rebuild that wrote the
    /// same bytes again is not a new build, even while the app is stopped after crashes.
    last_started: Mutex<BTreeMap<String, String>>,
    /// R3: a new build checked and pinned *before* the running copy was asked to stop. The
    /// launch that follows the stop takes it instead of reading the name again, so what starts
    /// is the file that was verified. Dropped after [`PREPARED_TTL`] and when nothing stops.
    prepared: Mutex<BTreeMap<String, Prepared>>,
    records: Mutex<Instances>,
    /// Held through one [`Supervisor::save_records`], so an older look at the listed jobs is
    /// never written over a newer one. Taken before any other lock.
    saving: Mutex<()>,
    next_instance: AtomicU64,
    nudge: Mutex<Sender<()>>,
    notifier: Mutex<Option<Notifier>>,
    caps: Caps,
    refresh: Mutex<Option<Refresh>>,
    withdrawals: Mutex<BTreeMap<String, Withdrawal>>,
    /// Modules asked to be removed (Remove from Hideout) while they run: stopped first, removed
    /// from the registry when their instance ends ([`Supervisor::remove`]).
    removing: Mutex<BTreeMap<String, (Asked, DataChoice)>>,
    /// The `[lifecycle] data` policy each app had when its last Remove was asked (`None`: not
    /// readable, or an app whose data is never deleted here), read before its record went:
    /// Finish removing resolves the user's answer against it. Lost at a hub restart, which
    /// keeps the data (the safe side).
    data_policy: Mutex<BTreeMap<String, Option<DataPolicy>>>,
    /// Apps whose last Remove or Finish removing finished everything but deleting the data
    /// ([`Supervisor::take_data_kept`]).
    data_kept: Mutex<BTreeSet<String>>,
    /// Apps whose Remove was asked to Delete while their rule could not be read: when it ends it
    /// keeps the data and says so ([`Supervisor::take_data_not_checked`]).
    unchecked: Mutex<BTreeSet<String>>,
    /// Apps whose last Remove ended that way.
    not_checked: Mutex<BTreeSet<String>>,
    /// Apps whose last Remove found them added again ([`Supervisor::take_added_again`]).
    added_again: Mutex<BTreeSet<String>>,
    /// Apps whose last Remove could not hold the list because it was being saved
    /// ([`Supervisor::take_list_busy`]).
    list_busy: Mutex<BTreeSet<String>>,
    /// Apps whose last save as on found the settings file held
    /// ([`Supervisor::take_on_busy`]).
    on_busy: Mutex<BTreeSet<String>>,
    /// Apps whose standalone copy is being handed over: saved as on already, but not started by
    /// what the inventory watch reads from `hideout.toml` until the hand-over ends. `true`: the
    /// user turned the app off meanwhile, so the hand-over starts nothing.
    handing: Mutex<BTreeMap<String, bool>>,
    /// Apps the startup pass held because a copy of them was open on its own, until the window
    /// takes them ([`Supervisor::held_at_start`]).
    held_first: Mutex<Vec<String>>,
    /// Apps the startup pass held, until their copy goes or the user chooses. One whose
    /// hand-over fails stays listed: its row stays saved as on, so the next start tries again,
    /// and nothing starts it in this run.
    from_start: Mutex<BTreeSet<String>>,
    /// Held through a Turn off, the saving and starting of a Turn on, the saving at the start
    /// of a hand-over, and one retry of an unsaved Off ([`Supervisor::reread_off`]), so a
    /// retry never undoes a later choice.
    choosing: Mutex<()>,
    choices: Mutex<Choices>,
    /// What the app list read as when an unsaved Off was said or last tried, by app.
    list_seen: Mutex<BTreeMap<String, u64>>,
    remove_done: Mutex<Option<RemoveDone>>,
    /// Notifications made before the shell's notifier was set (a withdrawal found at hub start):
    /// delivered by [`Supervisor::set_notifier`]. At most [`EARLY_NOTES`].
    early: Mutex<Vec<EarlyNote>>,
    /// Hub calls the supervisor made (`module.drain`, `module.exit`), by tag: the module and
    /// whether its answer is a drain's. Tags stay below the panel feed's (`1 << 40`).
    calls: Mutex<BTreeMap<u64, (String, bool)>>,
    next_tag: AtomicU64,
    /// Who waits to hear how an app's restart to apply a turn-off ended (#1451): `true` when
    /// its new instance runs, `false` when it is stopped. Dropped unanswered with the app.
    applying: Mutex<BTreeMap<String, Vec<Sender<bool>>>>,
    /// What [`Supervisor::turn_off_then`] runs once nothing of the app's instance runs.
    exits: Mutex<BTreeMap<String, OnExit>>,
    /// The apps a launch is under way for, one entry per launch: until it ends, "nothing
    /// runs" can't be said. Lock order: `exits`, then `launching`, then `live`.
    launching: Mutex<Vec<String>>,
    /// Lab hub only (#1096, [`lab`]): what the next `module.drain` answer of a lab module reads
    /// as, set by a lab verb; and the condvar every policy step signals, for a verb's wait.
    lab: lab::LabState,
    /// Held for the whole of [`Supervisor::catalog_accepted`], from its registry read on: an
    /// older read never undoes what a newer one judged (#1575). Taken before every other lock.
    judging: Mutex<()>,
    /// Held from a registry read to the router taking what that read says of the apps' catalog
    /// entries ([`Supervisor::follow_catalog`]): an older read never replaces a newer one.
    /// Taken after `judging`, before the router's lock.
    catalog_view: Mutex<()>,
    /// Programs the apps' pages keep running (§4.11, `hosted`): [`host`].
    host: host::Hosting,
}

// The lab hub's update and quarantine verbs (#1096).
#[path = "driver_lab.rs"]
pub mod lab;

// Programs an app's page keeps running (§4.11, `hosted`, v1.37).
#[path = "driver_host.rs"]
pub mod host;

/// The launch variable that carries a module's data root (contract §7.5, v1.48).
pub(crate) const DATA_ROOT_VAR: &str = "HIDEOUT_DATA_ROOT";
/// Sets the data root of a child, or takes it away: never the hub's own value of the name, so a
/// root that was not made is absent.
fn set_data_root(cmd: &mut Command, root: Option<&Path>) {
    match root {
        Some(root) => cmd.env(DATA_ROOT_VAR, root),
        None => cmd.env_remove(DATA_ROOT_VAR),
    };
}

/// What [`Supervisor::launch`] answers when the manifest's `hub` isn't served (§7.8 needs-hub).
const NEEDS_HUB: &str = "manifest.hub";
/// A launch error that is the program missing: the text after it is its path.
const NOT_INSTALLED: &str = "not installed: ";
type LaunchHook = Box<dyn Fn(&str) + Send + Sync>;
static LAUNCH_HOOK: Mutex<Option<LaunchHook>> = Mutex::new(None);

/// Test seam (S7), process-wide: `f("before-count")` runs in a launch before the start is
/// counted, `f("asked-read")` after the launch has read the registry and before the router is
/// told, `f("before-pin")` after the pre-launch check and before the program is pinned,
/// `f("pinned")` right after the pin and its checks. `f("allow-read")` runs in an Allow or a
/// Deny after it has read the registry and before the router is told. In a Remove,
/// `f("removing <id>")` runs before the app's record is taken out and `f("removed <id>")`
/// after that, before its saved secrets are looked at. `None` clears it. Tests that set it
/// must not run concurrently with other launches or Allows.
#[doc(hidden)]
pub fn set_launch_hook(f: Option<LaunchHook>) {
    *LAUNCH_HOOK.lock().unwrap() = f;
}

fn launch_hook(stage: &str) {
    if let Some(f) = LAUNCH_HOOK.lock().unwrap().as_ref() {
        f(stage);
    }
}

/// Lets a taken-back instance reconnect with its token, judged by the version it runs (§7.9,
/// §8.4). A version revoked while the hub was away gets no channel from that reconnect on;
/// one that can't be judged yet gets none until [`rejudge_versions`] can. The router is told
/// in the same step.
fn let_back_in(hub: &Hub, reg: Option<&Registry>, home: &Path, id: &str, rec: &Record) {
    let version = running_version(home, id, rec);
    let verdict = reg.and_then(|reg| reg.version_withdrawal(id, version.as_deref()));
    let judged = verdict.is_some();
    // A revoked installed version counts too: the app is stopped for it.
    let revoked = verdict
        .flatten()
        .or_else(|| reg.and_then(|reg| reg.revocation_of(id)));
    hub.act(|r| {
        let out = revoked
            .as_ref()
            .map_or_else(Vec::new, |v| r.revoke(id, &v.version, &v.reason));
        if !judged {
            r.hold_channels(id, version.clone());
        }
        r.set_token(id, &rec.token);
        out
    });
}

/// The version the recorded process runs, when anything says which.
fn running_version(home: &Path, id: &str, rec: &Record) -> Option<String> {
    rec.version
        .clone()
        .or_else(|| version_folder(home, id, &rec.exe))
}

/// The version of a record that names none (written by an older hub), when its program runs
/// from the app's version folder, however the two paths are spelled. The names are compared as
/// the file system has them where both can be asked, else as written, whatever their case.
fn version_folder(home: &Path, id: &str, exe: &Path) -> Option<String> {
    use hideout_registry::keyboard::canonical_path;
    let base = home.join("modules").join(id);
    let inside = canonical_path(exe)
        .ok()
        .zip(canonical_path(&base).ok())
        .and_then(|(exe, base)| under(&exe, &base))
        .or_else(|| under(&exe.to_string_lossy(), &base.to_string_lossy()))?;
    let (version, program) = inside.split_once('\\')?;
    (!matches!(version, "" | "." | "..") && !program.is_empty()).then(|| version.to_string())
}

/// Refuses each recorded running copy whose own version `reg` reads as withdrawn, whichever
/// version is installed (§8.4). An app whose installed version is withdrawn is left to the
/// caller, which stops it. A record of a copy neither taken back nor ended is not counted.
fn revoke_running(hub: &Hub, reg: &Registry, home: &Path, records: &Mutex<Instances>) {
    // Read and let go: `records` is not held while the router is told.
    let running: Vec<(String, Option<String>)> = records
        .lock()
        .unwrap()
        .modules
        .iter()
        .filter(|(_, rec)| rec.earlier.is_none())
        .map(|(id, rec)| (id.clone(), running_version(home, id, rec)))
        .collect();
    hub.act(|r| {
        let mut out = Vec::new();
        for (id, version) in &running {
            if reg.revocation_of(id).is_some() {
                continue;
            }
            if let Some(Some(v)) = reg.version_withdrawal(id, version.as_deref()) {
                out.extend(r.revoke(id, &v.version, &v.reason));
            }
        }
        out
    });
}

/// Judges again, with what `reg` read, what the router refuses by version (§8.4): a
/// revocation of a version no longer withdrawn ends, whichever version is installed, and a
/// held instance that can now be judged is revoked or let go.
fn rejudge_versions(hub: &Hub, reg: &Registry) {
    hub.act(|r| {
        for (id, version) in r.revoked_versions() {
            if matches!(reg.version_withdrawal(&id, Some(&version)), Some(None)) {
                r.lift_revocation(&id);
            }
        }
        let mut out = Vec::new();
        for (id, version) in r.held_versions() {
            let Some(verdict) = reg.version_withdrawal(&id, version.as_deref()) else {
                continue;
            };
            if let Some(v) = verdict {
                out.extend(r.revoke(&id, &v.version, &v.reason));
            }
            r.release_hold(&id);
        }
        out
    });
}

const NEEDS_OK: &str = "needs-ok";
/// The app's own source no longer lists the installed version (§12.5).
const NOT_LISTED: &str = "trust.unknown-archive";
/// Internal: refused as [`NOT_LISTED`], but because the source's list isn't loaded.
const NOT_CHECKED: &str = "list-not-loaded";
/// The app file is there but could not be read at the launch: refused, nothing voided.
const UNREADABLE: &str = "app-file-unreadable";
/// Internal: new bytes met a follow-folder grant after the keep step; run the step once more.
const RETRY_KEPT: &str = "retry-kept";
/// How [`Supervisor::launch`]'s answer starts when containment is on and the module may not
/// run without one (§7.7).
const NO_SANDBOX: &str = "no sandbox";

/// The modules a manifest needs (§4.4): its `requires` ids and its `channel.open:` providers.
fn depends_on(m: &hideout_contract::module::Module) -> BTreeSet<String> {
    use hideout_contract::capability::Capability;
    let required = m
        .requires
        .iter()
        .map(|r| r.split(">=").next().unwrap_or(r).trim().to_string());
    let opened = m.permissions.iter().filter_map(|c| match c {
        Capability::ChannelOpen { module, .. } => Some(module.clone()),
        _ => None,
    });
    required
        .chain(opened)
        .filter(|d| !d.is_empty() && *d != m.id)
        .collect()
}

/// The `update-waiting` reason for the permissions an update adds (§6.4): the first in plain
/// words, when it has them.
fn asks_words(pending: &[String]) -> Option<String> {
    use hideout_contract::capability::Capability;
    let first = pending.first()?;
    let plain = match Capability::parse(first) {
        Ok(Capability::Kept(p)) => Some(p.describe()),
        _ => None,
    };
    Some(words::update_asks(plain.as_deref(), pending.len() > 1))
}

/// A notification held for the notifier: module id, title, body, buttons.
type EarlyNote = (String, String, String, Vec<String>);

/// The most notifications held for a notifier that isn't set yet.
const EARLY_NOTES: usize = 16;

/// The supervisor. Cheap to clone; clones share everything.
#[derive(Clone)]
pub struct Supervisor(Arc<Inner>);

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `path` relative to `base` when it is inside it (case-insensitive, either slash).
fn under(path: &str, base: &str) -> Option<String> {
    let (p, b) = (path.replace('/', "\\"), base.replace('/', "\\"));
    let b = b.trim_end_matches('\\');
    let head = p.get(..b.len())?;
    let rest = p[b.len()..].strip_prefix('\\')?;
    head.eq_ignore_ascii_case(b).then(|| rest.to_string())
}

/// Whether a settled new build of `id` may restart it (R3). Read-only, and it only decides
/// whether to *try*: the launch check (`pre_launch`, the carry and the pinned hash) still runs
/// before anything starts. All of these must hold now, not when the watch started:
/// developer mode is on; `id` is enrolled under a listed dev folder (the Allow was the window's,
/// the folder passes the writable-by-others checks, `run[1..]` unchanged); the carry would hold
/// for the file now there (`binding_void` is `None`); and the build is not the one already
/// running.
pub fn rebuild_gate(
    reg: &Registry,
    id: &str,
    running_sha256: Option<&str>,
    new_sha256: &str,
) -> Result<(), &'static str> {
    if !reg.dev_folders_on() {
        return Err("developer mode is off");
    }
    if reg.dev_folder_of(id).is_none() {
        return Err("not enrolled in a dev folder, or the folder no longer qualifies");
    }
    if reg.binding_void(id).is_some() {
        return Err("the new build would need your OK");
    }
    if running_sha256.is_some_and(|r| r.eq_ignore_ascii_case(new_sha256)) {
        return Err("it is the build already running");
    }
    Ok(())
}

/// How long a verified new build stays pinned while the running copy stops (the stop itself is
/// bounded by `EXIT_AFTER_PIPE`; this is the outer limit before the pin is let go).
pub const PREPARED_TTL: Duration = Duration::from_secs(30);

/// A new build's pin, taken before the stop (R3).
struct Prepared {
    pin: Arc<crate::pin::Pin>,
    at: Instant,
}

/// Whether `p` may start `exe` at `now`: young enough and the very file that was pinned.
fn prepared_usable(p: &Prepared, exe: &Path, now: Instant) -> bool {
    now.saturating_duration_since(p.at) < PREPARED_TTL && same_path(Path::new(&p.pin.path), exe)
}

/// Drops every pin older than [`PREPARED_TTL`], which releases its write lock.
fn prune_expired(map: &mut BTreeMap<String, Prepared>, now: Instant) {
    map.retain(|_, p| now.saturating_duration_since(p.at) < PREPARED_TTL);
}

/// When the oldest pin expires: the timer's own deadline for it, so a pin nothing takes is
/// released on time with no event and no polling.
fn next_expiry(map: &BTreeMap<String, Prepared>) -> Option<Instant> {
    map.values().map(|p| p.at + PREPARED_TTL).min()
}

/// The program file of a launch: `run[0]`, relative to the module's folder unless absolute.
pub fn program_of(dir: &Path, run0: &str) -> PathBuf {
    let p = PathBuf::from(run0);
    if p.is_absolute() {
        p
    } else {
        dir.join(p)
    }
}

/// Everything a start of the new build would check, run BEFORE the running copy is asked to
/// stop (R3). Read-only on the registry. On success it returns the new build's pin (the file
/// opened write-locked and hashed through that handle), which the launch after the stop reuses.
/// On any refusal nothing was stopped, so the old copy keeps running: the gate
/// ([`rebuild_gate`]), a withdrawn version, the launch check (`pre_launch`), the program being
/// there and readable (a build that failed or is still being written has no readable file), the
/// bytes being the ones the watch settled on (a later build superseded them), the carry for
/// those bytes, and the hash list of a hub-installed module. Fails closed: anything unreadable
/// refuses.
pub fn rebuild_preflight(
    reg: &Registry,
    id: &str,
    running_sha256: Option<&str>,
    settled_sha256: &str,
) -> Result<crate::pin::Pin, String> {
    rebuild_gate(reg, id, running_sha256, settled_sha256).map_err(String::from)?;
    // `rebuild_gate` above proved an enrolled dev folder: its pin may be renamed aside.
    let (pin, run) = pin_dev_program(reg, id)?;
    if !pin.sha256.eq_ignore_ascii_case(settled_sha256) {
        return Err("superseded: the file is not the build that settled".into());
    }
    if running_sha256.is_some_and(|r| r.eq_ignore_ascii_case(&pin.sha256)) {
        return Err("it is the build already running".into());
    }
    dev_pin_allowed(reg, id, &pin, &run).map_err(|(_, why)| why)?;
    Ok(pin)
}

/// The first half of a start check before a stop: not withdrawn, `pre_launch` passes, and the
/// program is there and pinned. Only for an app already proved enrolled in a dev folder.
/// Returns the pin and the launch's `run`.
fn pin_dev_program(reg: &Registry, id: &str) -> Result<(crate::pin::Pin, Vec<String>), String> {
    if reg.revocation_of(id).is_some() {
        return Err("this version was withdrawn".into());
    }
    let l = reg.pre_launch(id).map_err(|e| format!("{e:?}"))?;
    let run = l.run.ok_or("no run in the manifest")?;
    let exe = program_of(&l.dir, run.first().ok_or("no run in the manifest")?);
    if !exe.exists() {
        return Err(format!("the new build is not there: {}", exe.display()));
    }
    let pin = crate::pin::Pin::open_dev(&exe)
        .map_err(|e| format!("the new build can't be read yet: {}: {e}", exe.display()))?;
    Ok((pin, run))
}

/// The second half: what the user allowed still covers the pinned bytes.
fn dev_pin_allowed(
    reg: &Registry,
    id: &str,
    pin: &crate::pin::Pin,
    run: &[String],
) -> Result<(), (NoRestart, String)> {
    // No start is counted here, so an app whose OK is for one run never passes: its next start
    // asks again.
    if let Some(why) = reg.binding_void_launch(id, &pin.path, &pin.sha256, &run[1..], false) {
        return Err((
            NoRestart::NeedsOk,
            format!("the new build would need your OK ({why:?})"),
        ));
    }
    if let Some(why) = reg.pinned_files_void(id, &pin.path, &pin.sha256) {
        return Err((
            NoRestart::Failed,
            format!("the new build is not the checked file: {why}"),
        ));
    }
    Ok(())
}

/// Why a **Restart** press stops nothing: which line the row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRestart {
    /// Developer mode is off, or the app's rebuilds are no longer kept.
    NotKept,
    /// The program there now needs the user's OK.
    NeedsOk,
    /// Anything else, a program that can't be read included.
    Failed,
}

/// The whole start check of a **Restart** press, run BEFORE the running copy is asked to stop,
/// as [`rebuild_preflight`] but for whatever program is there now (usually the build that runs).
/// The user's own press, so "Restart apps after a rebuild" doesn't matter. Read-only on the
/// registry; fails closed. The error is the reason and its log text.
pub fn restart_preflight(reg: &Registry, id: &str) -> Result<crate::pin::Pin, (NoRestart, String)> {
    if reg.binding_void(id).is_some() {
        // `binding_void` answers the same for a program that is not there or can't be read just
        // now (a build under way). That one needs no OK, and turning the app off would only stop
        // the running copy.
        if let Err(why) = reg.current_program(id) {
            return Err((
                NoRestart::Failed,
                format!("the program can't be read: {why:?}"),
            ));
        }
        return Err((NoRestart::NeedsOk, "the program needs your OK".into()));
    }
    if let Err(why) = rebuild_gate(reg, id, None, "") {
        return Err((NoRestart::NotKept, why.into()));
    }
    let (pin, run) = pin_dev_program(reg, id).map_err(|why| (NoRestart::Failed, why))?;
    dev_pin_allowed(reg, id, &pin, &run)?;
    Ok(pin)
}

/// The launch check the router runs at a module's `initialize` (§7.5, §8.2 v1.3).
fn launch_check(
    expected: &Mutex<BTreeMap<String, Expected>>,
    id: &str,
    pid: Option<u32>,
) -> Result<(), String> {
    let Some(want) = expected.lock().unwrap().get(id).cloned() else {
        return Err("no instance of it was started or taken back".into());
    };
    let Some(pid) = pid else {
        return Err("the connection's process is unknown".into());
    };
    if pid != want.pid {
        return Err(format!("pid {pid}, started {}", want.pid));
    }
    let image = win::image_of_pid(pid).map_err(|e| format!("image of {pid}: {e}"))?;
    if !same_path(&image, &want.exe) {
        return Err(format!("pid {pid} runs {}", image.display()));
    }
    let hash = sha256_file(&image).map_err(|e| format!("hash of {}: {e}", image.display()))?;
    if hash != want.sha256 {
        return Err(format!("exe hash of {} changed", image.display()));
    }
    // The pinned handle is the file that was hashed and started: its bytes now must be the same.
    if let Some(pin) = &want.pin {
        match pin.rehash() {
            Ok(h) if h == want.sha256 => {}
            _ => return Err(format!("pinned exe of {} changed", image.display())),
        }
    }
    Ok(())
}

/// The verified image of the instance of `id` (#1155-B): its canonical path and SHA-256.
fn identity_of(
    expected: &Mutex<BTreeMap<String, Expected>>,
    id: &str,
    pid: Option<u32>,
) -> Option<(String, String)> {
    let e = expected.lock().unwrap();
    let want = e.get(id)?;
    (Some(want.pid) == pid && !want.canon.is_empty())
        .then(|| (want.canon.clone(), want.sha256.clone()))
}

/// The keyboard grants of every module in `reg`, for the router.
pub fn keyboard_grants(
    reg: &Registry,
) -> BTreeMap<String, hideout_registry::keyboard::KeyboardGrant> {
    reg.inventory
        .modules
        .iter()
        .filter_map(|(id, m)| m.keyboard.clone().map(|g| (id.clone(), g)))
        .collect()
}

impl Supervisor {
    /// Takes back what still runs from the last hub (§7.9), then starts what is enabled.
    pub fn start(home: &Path, hub: Hub) -> Supervisor {
        Self::start_beside(home, hub, None)
    }

    /// [`Supervisor::start`] in a hub that can see standalone copies: `copy_open` says whether a
    /// copy of an app is open on its own, asked once for each app about to start. Such
    /// an app is not started beside it: its hand-over begins ([`Supervisor::begin_hand_over`])
    /// and it is listed in [`Supervisor::held_at_start`] for the caller to carry out.
    pub fn start_beside(home: &Path, hub: Hub, copy_open: Option<CopyOpen>) -> Supervisor {
        let (nudge, wake) = mpsc::channel();
        let expected: Arc<Mutex<BTreeMap<String, Expected>>> = Arc::default();
        let sup = Supervisor(Arc::new(Inner {
            home: home.to_path_buf(),
            hub: hub.clone(),
            policy: Mutex::new(Policy::new()),
            live: Mutex::new(BTreeMap::new()),
            retired: Mutex::new(Vec::new()),
            watch: Watch::new()
                .map_err(|e| log::warn!("supervisor: listed jobs are not watched: {e}"))
                .ok()
                .map(|w| Watching(Arc::new(w))),
            _log_watch: crate::log_watch::LogWatch::start(
                &home.join("logs"),
                crate::host::MODULE_LOG_CAP,
            )
            .map_err(|e| log::warn!("supervisor: module logs are capped at start only: {e}"))
            .ok(),
            expected: expected.clone(),
            last_started: Mutex::new(BTreeMap::new()),
            prepared: Mutex::new(BTreeMap::new()),
            records: Mutex::new(Instances::default()),
            saving: Mutex::new(()),
            next_instance: AtomicU64::new(unix_ms()),
            nudge: Mutex::new(nudge),
            notifier: Mutex::new(None),
            caps: Caps::default(),
            refresh: Mutex::new(None),
            withdrawals: Mutex::new(BTreeMap::new()),
            removing: Mutex::new(BTreeMap::new()),
            data_policy: Mutex::new(BTreeMap::new()),
            data_kept: Mutex::new(BTreeSet::new()),
            unchecked: Mutex::new(BTreeSet::new()),
            not_checked: Mutex::new(BTreeSet::new()),
            added_again: Mutex::new(BTreeSet::new()),
            list_busy: Mutex::new(BTreeSet::new()),
            on_busy: Mutex::new(BTreeSet::new()),
            handing: Mutex::new(BTreeMap::new()),
            held_first: Mutex::default(),
            from_start: Mutex::default(),
            choosing: Mutex::new(()),
            choices: Mutex::default(),
            list_seen: Mutex::new(BTreeMap::new()),
            remove_done: Mutex::new(None),
            early: Mutex::new(Vec::new()),
            calls: Mutex::new(BTreeMap::new()),
            next_tag: AtomicU64::new(1),
            applying: Mutex::new(BTreeMap::new()),
            exits: Mutex::new(BTreeMap::new()),
            launching: Mutex::new(Vec::new()),
            lab: lab::LabState::default(),
            judging: Mutex::new(()),
            catalog_view: Mutex::new(()),
            host: host::Hosting::default(),
        }));
        {
            // A turn-off finds the supervisor of its hub folder here ([`revoke_items_in`]).
            let mut all = SUPERVISORS.lock().unwrap();
            all.retain(|(_, w)| w.strong_count() > 0);
            all.push((home.to_path_buf(), Arc::downgrade(&sup.0)));
        }
        hub.act(|r| {
            let seen = expected.clone();
            r.set_launch_check(Box::new(move |id, pid| launch_check(&expected, id, pid)));
            r.set_identity_lookup(Box::new(move |id, pid| identity_of(&seen, id, pid)));
            Vec::new()
        });
        let safe = hub.read(|r| r.fact("hub.safe_mode").and_then(Value::as_bool)) == Some(true);
        {
            let mut p = sup.0.policy.lock().unwrap();
            p.safe_mode = safe;
            for k in load_notified(home) {
                if let Some((id, v)) = k.split_once('@') {
                    p.already_notified(id, v);
                }
            }
        }
        let weak = Arc::downgrade(&sup.0);
        std::thread::Builder::new()
            .name("hideout-supervisor-timer".into())
            .spawn(move || timer(weak, wake))
            .expect("supervisor timer thread");

        let old = Instances::read_at_start(home, Some(win::booted()), win::filetime_now(), || {
            std::thread::sleep(READ_PAUSE)
        });
        // Every record stays on file until it is settled below.
        *sup.0.records.lock().unwrap() = old.clone();
        log::info!(
            "supervisor: starting; {} instance(s) recorded in run\\instances.json{}",
            old.modules.len(),
            if safe { "; safe mode" } else { "" }
        );
        let reg = match Registry::open_from_env(home) {
            Ok(r) => Some(r),
            Err(e) => {
                log::warn!("supervisor: registry not read ({e:?}); nothing to start");
                None
            }
        };
        let mut known = Vec::new();
        let mut later = Vec::new();
        let mut runnable = BTreeSet::new();
        // Apps that are on, whose manifest can't be used for now.
        let mut unusable = BTreeSet::new();
        if let Some(reg) = &reg {
            for id in reg.inventory.modules.keys() {
                let manifest = match read_manifest(reg, id) {
                    Read::NeedsHub(evs) => {
                        unusable.extend(reg.hub.enabled(id).then(|| id.clone()));
                        known.extend(evs.into_iter().take(1));
                        later.push(Ev::NeedsHub { id: id.clone() });
                        continue;
                    }
                    Read::Module(m) => m,
                };
                if manifest.is_none() && reg.hub.enabled(id) {
                    unusable.insert(id.clone());
                }
                later.extend(depends_event(id, manifest.as_ref()));
                let (entry, ev) = known_event(reg, id, manifest.as_ref());
                if let Some(e) = entry.filter(|e| e.activate_on_call || e.name != *id) {
                    hub.act(|r| {
                        r.add_module(e);
                        Vec::new()
                    });
                }
                let Some(ev) = ev else {
                    continue;
                };
                if reg.hub.enabled(id) {
                    runnable.insert(id.clone());
                }
                known.push(ev);
            }
        }
        // Before anything is saved or settled, so a stop reaches them (#1516). What an app left
        // is ended here when it is off, no longer installed or has nothing to run; one that is
        // on keeps it while its manifest can't be read or needs a newer hub (#1588).
        sup.list_again(old.jobs, |id| {
            reg.is_some() && !runnable.contains(id) && !unusable.contains(id)
        });
        // Take back first, so `Known` never starts a second instance of a module still running
        // (§7.9), and nothing starts beside a copy that couldn't be settled (#1534).
        // `told`: what the rows say of the last hub's copies, fed before `Known`.
        let (adopted, told) = settle_left(
            &sup.0.records,
            old.modules,
            &runnable,
            &mut ThisPc(&sup),
            |id, rec, p| sup.adopt(id, rec, p.clone()),
        );
        sup.save_records();
        // Only now: a save before every record is settled and every job listed again would
        // write less than the file held. Notices that came meanwhile wait in the watch.
        if let Some(w) = &sup.0.watch {
            let (me, watch) = (Arc::downgrade(&sup.0), w.0.clone());
            std::thread::Builder::new()
                .name("hideout-supervisor-jobs".into())
                .spawn(move || watch_listed(me, watch))
                .expect("supervisor job watch thread");
        }
        for ev in told {
            sup.feed(ev);
        }
        for ev in known {
            let id = match &ev {
                Ev::Known { id, .. } => id.clone(),
                _ => unreachable!(),
            };
            let taken = adopted
                .iter()
                .any(|a| matches!(a, Ev::Adopted { id: i, .. } if *i == id));
            // An app about to start beside its own standalone copy is held instead. Safe mode
            // starts nothing, so it holds nothing either.
            let held = !taken && !safe && copy_open.is_some_and(|open| sup.hold_if_open(&ev, open));
            if taken {
                // Known starts no second instance of it; it keeps its own start rule, so an
                // exit of the taken-back instance is restarted as one this hub started (#1748).
                sup.feed(Ev::Taking { id: id.clone() });
            }
            if let Ev::Known {
                id,
                name,
                enabled,
                at_enable,
                previous,
            } = ev
            {
                sup.feed(Ev::Known {
                    id,
                    name,
                    // Held: learnt as off, so nothing starts it before the hand-over ends.
                    enabled: enabled && !held,
                    at_enable,
                    previous,
                });
            }
        }
        for ev in later {
            sup.feed(ev);
        }
        for ev in adopted {
            sup.feed(ev);
        }
        // A version withdrawn while the hub was away (or turned off, or waiting for a call):
        // the card, the dot and the Off row say so from the start (§12.5, #1026).
        sup.catalog_accepted();
        sup
    }

    /// For an app the startup pass is about to start: when a copy of it is open on its own, its
    /// hand-over begins and it is listed for [`Supervisor::held_at_start`]. True: held, not to
    /// be started. A hand-over that can't begin (the app waits for an OK, or its save was
    /// refused) holds nothing and asks no copy to quit.
    fn hold_if_open(&self, ev: &Ev, copy_open: CopyOpen) -> bool {
        let Ev::Known {
            id,
            enabled: true,
            at_enable: true,
            ..
        } = ev
        else {
            return false;
        };
        if !copy_open(id) {
            return false;
        }
        match self.begin_hand_over(id) {
            Ok(()) => {
                log::info!("supervisor: {id}: open on its own; held for a hand-over");
                self.0.from_start.lock().unwrap().insert(id.clone());
                self.0.held_first.lock().unwrap().push(id.clone());
                true
            }
            Err(why) => {
                log::warn!("supervisor: {id}: open on its own, and not held ({why})");
                false
            }
        }
    }

    /// The apps the startup pass held for a hand-over, once. The caller closes each copy and
    /// ends the hold ([`Supervisor::end_hand_over`]).
    pub fn held_at_start(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.held_first.lock().unwrap())
    }

    /// Where Check for updates fetches a source's catalog (#1026). The catalog fetch sets it;
    /// a lab hub sets one that re-reads `lab-withdrawn.json`.
    pub fn set_refresh(&self, r: Refresh) {
        *self.0.refresh.lock().unwrap() = Some(r);
    }

    /// An accepted catalog may have revoked or restored installed versions (§12.4): call after
    /// every catalog the hub accepts, and once at start. A newly withdrawn version is stopped
    /// (its leases end with `"revoked"` first) and reads Withdrawn; a version no longer
    /// withdrawn (an update installed, the revocation gone) starts as usual. A running copy of
    /// another version than the installed one is refused by its own version. One call runs at a
    /// time.
    pub fn catalog_accepted(&self) {
        let _one = self.0.judging.lock().unwrap_or_else(|e| e.into_inner());
        let reg = match Registry::open_from_env(&self.0.home) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("supervisor: registry not read for withdrawals ({e:?})");
                return;
            }
        };
        rejudge_versions(&self.0.hub, &reg);
        self.follow_catalog(None);
        let known = self.0.policy.lock().unwrap().known();
        for id in known {
            self.feed_kept(&reg, &id);
            let now = self
                .0
                .policy
                .lock()
                .unwrap()
                .withdrawn(&id)
                .map(String::from);
            match reg.revocation_of(&id) {
                Some(r) if now.as_deref() != Some(r.version.as_str()) => {
                    self.withdraw(&reg, &id, r)
                }
                Some(_) => {}
                None if now.is_some() && !reg.withdrawals_known(&id) => {
                    log::warn!(
                        "supervisor: {id}: no catalog of its source could be read; it stays withdrawn"
                    );
                }
                None if now.is_some() => {
                    log::info!("supervisor: {id}: no longer withdrawn");
                    self.0.withdrawals.lock().unwrap().remove(&id);
                    self.feed(Ev::Cleared { id });
                }
                None => {}
            }
        }
        // After the loop: a withdrawal of the installed version counts the leases it ended.
        revoke_running(&self.0.hub, &reg, &self.0.home, &self.0.records);
    }

    /// Tells the policy whether the version kept of `id` can be gone back to (§7.8). Reads
    /// the kept folder, so only at an event; nothing for an app that keeps no version.
    fn feed_kept(&self, reg: &Registry, id: &str) {
        if let Some(kept) = reg.kept_previous(id) {
            self.feed(Ev::Kept {
                id: id.into(),
                kept: Some(kept),
            });
        }
    }

    /// Ends `id`'s leases with `"revoked"` and publishes `module.<id>.revoked` (the router),
    /// then stops it (the policy, #1026).
    fn withdraw(&self, reg: &Registry, id: &str, r: hideout_registry::Revoked) {
        let go_back = reg.go_back_version(id);
        let mut ended = 0;
        self.0.hub.act(|rt| {
            let out = rt.revoke(id, &r.version, &r.reason);
            ended = out
                .iter()
                .filter(|o| matches!(o, Out::Send(_, m) if m["method"] == "lease.closed"))
                .count();
            out
        });
        let m = reg.inventory.modules.get(id);
        log::warn!(
            "supervisor: {id} {} was withdrawn by its publisher (source {}); stopping it, {ended} lease(s) ended",
            r.version,
            m.map_or("unknown", |m| m.source.as_str())
        );
        self.0.withdrawals.lock().unwrap().insert(
            id.into(),
            Withdrawal {
                version: r.version.clone(),
                reason: r.reason.clone(),
                source: m.map(|m| m.source.clone()).unwrap_or_default(),
                at: Some(SystemTime::now()),
                leases_ended: ended,
                last_check: None,
            },
        );
        self.feed_kept(reg, id);
        self.feed(Ev::Revoked {
            id: id.into(),
            version: r.version,
            go_back,
        });
    }

    /// The page **Update Hideout** opens for `id` (#991, §7.8 v1.11): the `min_hub_release` page
    /// of its installed version in its own source's accepted catalog when that page is allowed,
    /// else the releases page's address, which the shell never opens: only a `hideout-v*` release
    /// page opens (gap 6). Reads the registry now (a click, not a frame).
    pub fn update_hideout_url(&self, id: &str) -> String {
        match Registry::open_from_env(&self.0.home) {
            Ok(reg) => {
                let release = reg.hub_release(id);
                if let Some(r) = release {
                    log::info!("supervisor: {id} needs Hideout {}", r.version);
                }
                hideout_contract::release::update_url(release).to_string()
            }
            Err(e) => {
                log::warn!("supervisor: {id}: registry not read for Update Hideout ({e:?})");
                hideout_contract::release::RELEASES_URL.to_string()
            }
        }
    }

    /// **Check for updates** on the withdrawn card, its notification and its Modules row:
    /// fetches the source's catalog once, off the caller's thread, then answers on the card
    /// (`module.<id>.check`, #1026).
    pub fn check_for_updates(&self, id: &str) {
        self.feed(Ev::Check { id: id.into() });
    }

    /// Runs one check (after [`Cmd::CheckUpdates`]): the refresh, then what it changed.
    fn run_check(&self, id: &str) {
        let refresh = self.0.refresh.lock().unwrap().clone();
        let sup = self.clone();
        let id = id.to_string();
        let spawned = std::thread::Builder::new()
            .name(format!("hideout-check-{id}"))
            .spawn(move || {
                let got = match refresh {
                    Some(f) => f(&id),
                    None => Err("no catalog fetch in this hub".into()),
                };
                let outcome = match &got {
                    Ok(()) => {
                        sup.catalog_accepted();
                        let still = sup.0.policy.lock().unwrap().withdrawn(&id).is_some();
                        if still {
                            sup.feed(Ev::Checked {
                                id: id.clone(),
                                reached: true,
                            });
                            "nothing newer".to_string()
                        } else {
                            "found a version that isn't withdrawn".to_string()
                        }
                    }
                    Err(e) => {
                        log::warn!("supervisor: {id}: check for updates: {e}");
                        sup.feed(Ev::Checked {
                            id: id.clone(),
                            reached: false,
                        });
                        format!("couldn't reach the source ({e})")
                    }
                };
                if let Some(w) = sup.0.withdrawals.lock().unwrap().get_mut(&id) {
                    w.last_check = Some((SystemTime::now(), outcome));
                }
            });
        if let Err(e) = spawned {
            log::warn!("supervisor: check for updates not started: {e}");
        }
    }

    /// Looks once more at a copy from before (after [`Cmd::CheckEarlier`]), off the caller's
    /// thread so the row can say so meanwhile, and answers with [`Ev::Earlier`].
    fn check_earlier(&self, id: &str) {
        let sup = self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("hideout-earlier-{id}"))
            .spawn({
                let id = id.to_string();
                move || {
                    let why = sup.look_at_earlier(&id);
                    sup.feed(Ev::Earlier { id, why });
                }
            });
        if let Err(e) = spawned {
            log::warn!("supervisor: {id}: earlier copy not looked at: {e}");
            self.feed(Ev::Earlier {
                id: id.into(),
                why: Some(Left::Unchecked),
            });
        }
    }

    /// One [`look_again`] at `id`'s earlier copy, written down.
    fn look_at_earlier(&self, id: &str) -> Option<Left> {
        let why = look_again(&self.0.records, id, &mut ThisPc(self));
        self.save_records();
        why
    }

    /// `id` left the inventory (#1054): the supervisor drops its records (policy slot,
    /// expected launch, `run\instances.json` entry, withdrawal note). The record of an earlier
    /// copy that may still run stays (#1534). The registry refuses to remove a running module;
    /// one still live anyway is kept (logged) until it ends, and the next start settles it.
    /// Answers whether anything was dropped.
    pub fn forget(&self, id: &str) -> bool {
        // What its page kept running ends with its record, even while an instance runs.
        self.host_forget(id);
        if self.0.live.lock().unwrap().contains_key(id) {
            log::warn!("supervisor: {id} left the inventory but still runs; kept");
            return false;
        }
        // Its unsaved Off goes with it (#1553).
        self.feed(Ev::SavedBack {
            id: id.into(),
            failed: None,
        });
        let known = self.0.policy.lock().unwrap().forget(id);
        // Its AppContainer profile, if it ever ran in one (§7.7); nothing when it didn't.
        if let Some(sid) = crate::sandbox::profile_sid(id) {
            if let Err(e) = self.0.hub.disallow_pipe_client(&sid) {
                log::warn!("supervisor: {id}: AppContainer not taken off the router pipe: {e}");
            }
        }
        crate::sandbox::delete_profile(id);
        self.0.expected.lock().unwrap().remove(id);
        self.0.last_started.lock().unwrap().remove(id);
        self.0.prepared.lock().unwrap().remove(id);
        self.0.withdrawals.lock().unwrap().remove(id);
        self.0.applying.lock().unwrap().remove(id);
        let recorded = self.0.records.lock().unwrap().forget(id);
        if recorded {
            self.save_records();
        }
        if known || recorded {
            log::info!("supervisor: {id} left the inventory; forgotten");
        }
        // The timer's next deadline may have been this module's restart.
        let _ = self.0.nudge.lock().unwrap().send(());
        known || recorded
    }

    /// `id` joined the inventory while the hub runs (#1076; the inventory watch, #1058): the
    /// router learns it (its entry and manifest) and the policy gets its `Known`, so an enabled
    /// module with `[activation] on = ["enable"]` starts now, as it would at a hub start, and
    /// an activation fact already set starts it too (§4.6). `None` when the registry doesn't
    /// hold it yet (a lab folder whose manifest isn't written yet): the caller asks again at
    /// the next change. `Some(manifest)` once learned. A module the router already knows
    /// answers `Some(None)`; if `hideout.toml` turned it on or off since the policy learnt it
    /// (an install that enables in a second write, after the watch read the first), the
    /// policy gets its `Known` again: turned on, it starts; turned off, an idle one reads Off
    /// (a running one keeps running until Turn off, as at a start).
    pub fn learn(&self, id: &str) -> Option<Option<hideout_contract::module::Module>> {
        match Registry::open_from_env(&self.0.home) {
            Ok(reg) => self.learn_from(&reg, id),
            Err(e) => {
                log::warn!(
                    "supervisor: {id}: registry not read ({e:?}); asked again at the next change"
                );
                None
            }
        }
    }

    /// [`Supervisor::learn`] from a registry read just now (the inventory watch reads one per
    /// change and lists the Modules page from the same read, so the page never shows what the
    /// supervisor hasn't seen).
    pub fn learn_from(
        &self,
        reg: &Registry,
        id: &str,
    ) -> Option<Option<hideout_contract::module::Module>> {
        if !reg.inventory.modules.contains_key(id) {
            return None;
        }
        if self.0.hub.read(|r| r.knows_module(id)) {
            // An unsaved Off holds against a file that still says on (#1553).
            let (held, unsaved) = {
                let p = self.0.policy.lock().unwrap();
                (p.enabled(id), p.off_is_unsaved(id))
            };
            let on = reg.hub.enabled(id) && !unsaved && !self.not_started_here(id);
            if held.is_some_and(|h| h != on) {
                if let (_, Some(ev)) = known_event(reg, id, reg.manifest(id).as_ref()) {
                    log::info!(
                        "supervisor: {id} turned {} in hideout.toml",
                        if on { "on" } else { "off" }
                    );
                    self.feed(ev);
                    self.0.hub.act(|r| r.activation_due(Some(id)));
                }
            }
            return Some(None);
        }
        let manifest = match read_manifest(reg, id) {
            Read::NeedsHub(evs) => {
                // An unsaved Off stays said, which the needs-hub state would end (#1553).
                if self.0.policy.lock().unwrap().off_is_unsaved(id) {
                    return Some(None);
                }
                // A late module that needs a newer hub reads so, as at a start (§7.8).
                for ev in evs {
                    self.feed(ev);
                }
                self.feed_kept(reg, id);
                self.feed(Ev::NeedsHub { id: id.into() });
                return Some(None);
            }
            Read::Module(m) => m,
        };
        let (entry, mut ev) = known_event(reg, id, manifest.as_ref());
        // Saved as on for a hand-over that has not finished, or one at this start that did not
        // go: learnt as off, so nothing starts beside the copy.
        if self.not_started_here(id) {
            if let Some(Ev::Known { enabled, .. }) = ev.as_mut() {
                *enabled = false;
            }
        }
        let depends = depends_event(id, manifest.as_ref());
        let m = manifest.clone();
        let tag = grant_tag(reg, id);
        self.0.hub.act(|r| {
            // Only when the router still has none: an entry made meanwhile holds the user's
            // Allow, which this (possibly older) read must not replace (#1375).
            let mut out = Vec::new();
            if let Some(e) = entry.filter(|e| !r.knows_module(&e.id)) {
                r.add_module(e);
                // An Allow that came before this entry, if it was for this very build.
                out.extend(r.apply_early_grants(id, &tag));
            }
            if let Some(m) = &m {
                r.apply_manifest(m);
            }
            out
        });
        match ev {
            Some(ev) => {
                let unsaved = self.0.policy.lock().unwrap().off_is_unsaved(id);
                let on = reg.hub.enabled(id) && !unsaved;
                log::info!(
                    "supervisor: {id} joined the inventory ({})",
                    if on { "on" } else { "off" }
                );
                self.feed(ev);
                self.feed_kept(reg, id);
                // Its place in the Waiting graph (§4.4): it may need, or be needed by, a
                // module already running.
                if let Some(d) = depends {
                    self.feed(d);
                }
                self.0.hub.act(|r| r.activation_due(Some(id)));
            }
            None => log::info!("supervisor: {id} joined the inventory (nothing to run)"),
        }
        Some(manifest)
    }

    /// Whether the policy knows `id` (an installed module it could start).
    pub fn knows(&self, id: &str) -> bool {
        self.0.policy.lock().unwrap().state(id).is_some()
    }

    /// The module's history lines, oldest first (what Copy diagnostics carries).
    pub fn history(&self, id: &str) -> Vec<String> {
        let p = self.0.policy.lock().unwrap();
        p.history(id).into_iter().map(|(_, line)| line).collect()
    }

    /// The pid of the module's live instance (started or taken back), if any.
    pub fn pid(&self, id: &str) -> Option<u32> {
        self.0.live.lock().unwrap().get(id).map(|l| l.pid)
    }

    /// Where the shell's notifications go (§7.7). Those made before it was set (at hub start)
    /// go to it now; without one they are logged.
    pub fn set_notifier(&self, n: Notifier) {
        let mut slot = self.0.notifier.lock().unwrap();
        let n = slot.insert(n);
        for (id, title, body, actions) in std::mem::take(&mut *self.0.early.lock().unwrap()) {
            n(&id, &title, &body, &actions);
        }
    }

    /// What the router reported (the hub's events thread forwards every [`Out`] here).
    pub fn on_router(&self, out: &Out) {
        let ev = match out {
            Out::ModuleGone(id) => Ev::PipeGone { id: id.clone() },
            Out::ModuleFault(id) => Ev::Fault { id: id.clone() },
            Out::Ready(id) => Ev::Ready { id: id.clone() },
            Out::Refused(id) => Ev::Refused { id: id.clone() },
            Out::VersionMismatch {
                module,
                said,
                registered,
            } => Ev::VersionMismatch {
                id: module.clone(),
                said: said.clone(),
                registered: registered.clone(),
            },
            Out::Activate(id) => Ev::Activate { id: id.clone() },
            Out::Idle(id) => Ev::Idle { id: id.clone() },
            Out::HubResult { tag, result } => {
                let Some((id, drain)) = self.0.calls.lock().unwrap().remove(tag) else {
                    return; // the panel feed's
                };
                if !drain {
                    return; // module.exit: its exit is what counts
                }
                let busy = match result {
                    Ok(v) if v["state"] == "busy" => Some(
                        v["reason"]
                            .as_str()
                            .filter(|r| !r.trim().is_empty())
                            .unwrap_or("what it is doing")
                            .to_string(),
                    ),
                    Ok(_) => None,
                    Err(e) => {
                        // No drain handler, gone or timed out: nothing to wait for (§7.6).
                        log::info!("supervisor: {id}: module.drain answered {e}; swapping");
                        None
                    }
                };
                // A lab verb set what this answer reads as (lab modules only, #1096).
                let busy = self.lab_answer(&id).unwrap_or(busy);
                Ev::Drained { id, busy }
            }
            _ => return,
        };
        self.feed(ev);
    }

    /// One hub call to `id` (`module.drain`, `module.exit`); the answer comes back through
    /// [`Supervisor::on_router`].
    fn call(&self, id: &str, method: &str, params: Value, drain: bool) {
        let tag = self.0.next_tag.fetch_add(1, Ordering::Relaxed);
        self.0
            .calls
            .lock()
            .unwrap()
            .insert(tag, (id.to_string(), drain));
        let id = id.to_string();
        let method = method.to_string();
        self.0
            .hub
            .act(|r| r.call_module(&id, &method, params, tag, Instant::now()));
    }

    /// The update step's last half (§7.4): call after a new version of `id` was installed
    /// beside the running one. With permissions to approve it shows Update waiting for you
    /// (never a modal); else it drains and swaps when the module says done.
    pub fn update_staged(&self, id: &str) {
        let Ok(reg) = Registry::open_from_env(&self.0.home) else {
            return;
        };
        let Some(m) = reg.inventory.modules.get(id) else {
            return;
        };
        let Some(previous) = m.previous.clone() else {
            log::warn!("supervisor: {id}: update staged with no previous version; nothing to swap");
            return;
        };
        self.feed(Ev::UpdateStaged {
            id: id.into(),
            version: m.version.clone(),
            previous,
            asks: asks_words(&m.pending_permissions),
        });
    }

    /// **Review** on Update waiting for you, after the user allowed in the permission dialog:
    /// the grant for the list they saw (`list_code`) is recorded (`inventory.json`), then the
    /// swap runs. A list that changed since the dialog opened is refused (`permission.list_changed`)
    /// and nothing is written (#1178).
    pub fn review_approved(
        &self,
        id: &str,
        list_code: &str,
        chosen: &[String],
        declined: &[String],
        by: &str,
    ) -> Result<(), String> {
        self.grant_listed(id, list_code, chosen, declined, by)?;
        self.review(id);
        Ok(())
    }

    /// The swap on **Review** once the grant is recorded (the dialog's Allow already ran
    /// `grant_listed_in`).
    pub fn review(&self, id: &str) {
        self.feed(Ev::Review { id: id.into() });
    }

    /// **Not now** on Update waiting for you or Update ready.
    pub fn not_now(&self, id: &str) {
        self.feed(Ev::NotNow { id: id.into() });
    }

    /// **Force** on Update ready.
    pub fn force_update(&self, id: &str) {
        self.feed(Ev::Force { id: id.into() });
    }

    /// The panel host started `id`'s panels quarantined (§5.5): it stops and reads
    /// quarantined until Start again or Go back.
    pub fn quarantine(&self, id: &str) {
        self.feed(Ev::Quarantine { id: id.into() });
    }

    /// `<user>` plus the hub's folder suffix for Job Object names (#1010), so a lab hub never
    /// opens the user hub's jobs. The default folder keeps `<user>`.
    fn job_user(&self) -> String {
        format!("{}{}", user(), self.0.hub.folder_suffix())
    }

    /// Opens the job of this name, written down for `id`. `None` for a name this hub gives none
    /// of `id`'s jobs (what is written alone doesn't make a job the app's), for one that doesn't
    /// open, and for a job this hub runs in itself, which is never used (§7.9, #1516).
    fn open_job_of(&self, id: &str, name: &str) -> Option<Job> {
        if !Job::is_name_for(&self.job_user(), id, name) {
            return None;
        }
        let job = Job::open(name).ok().filter(|j| !j.holds_this_process())?;
        if let Some(before) = self.0.records.lock().unwrap().handed.get(name) {
            job.set_handed(before);
        }
        Some(job)
    }

    /// The job `rec` names for `id`, opened again ([`Supervisor::open_job_of`]), if the
    /// positively identified process `p` runs in it: it is the job `p` was started in, or one
    /// nested in that, so it holds only the app's processes (§7.9, #1516).
    fn own_job(&self, id: &str, rec: &Record, p: &Process) -> Option<Job> {
        self.open_job_of(id, &rec.job)
            .filter(|j| j.holds(p).unwrap_or(false))
    }

    /// "Start again" (§7.8).
    pub fn start_again(&self, id: &str) {
        self.feed(Ev::StartAgain { id: id.into() });
    }

    /// R3: the rebuild watch saw an enrolled dev app's new program settle (`exe_sha256`). The
    /// gate ([`rebuild_gate`]) runs on the registry as it is now; only a pass reaches the policy.
    /// Every refusal is one log line and nothing else: a running copy is never stopped for a
    /// build Hideout would not start.
    pub fn rebuilt(&self, id: &str, exe_sha256: &str) {
        let running = self.0.last_started.lock().unwrap().get(id).cloned();
        // The whole start check runs and the new file is pinned BEFORE anything is stopped: the
        // running copy is never stopped for a build that would not then start (it failed, a later
        // build superseded it, its folder or trust changed).
        let pin = Registry::open_from_env(&self.0.home)
            .map_err(|e| format!("registry not read: {e:?}"))
            .and_then(|reg| {
                // Settings > Developer > Restart apps after a rebuild: off means Hideout does
                // not stop or start anything for a rebuild; the new build is used at the next
                // start, through the same checks.
                if !reg.restart_after_rebuild() {
                    return Err("restart after a rebuild is off".to_string());
                }
                rebuild_preflight(&reg, id, running.as_deref(), exe_sha256)
            });
        let pin = match pin {
            Ok(p) => Arc::new(p),
            Err(why) => {
                log::info!("rebuild {id}: not carried, the running copy stays: {why}");
                return;
            }
        };
        let (cmds, taken) = {
            let now = Instant::now();
            let mut policy = self.0.policy.lock().unwrap();
            let cmds = policy.handle(Ev::Rebuilt { id: id.into() }, now);
            (cmds, policy.took_rebuild(id, now))
        };
        // The app's kept programs stop first, so the new build's files can be moved into
        // place, and start again once the app runs (§4.11).
        if taken {
            self.host_rebuild_taken(id);
        }
        // Keep the pin only when something stops or starts for it, or a stop for an earlier
        // build is under way (the newest verified build is the one that starts).
        let acts = cmds
            .iter()
            .any(|c| matches!(c, Cmd::Exit { id: i } | Cmd::Launch { id: i } if i == id));
        {
            let mut prepared = self.0.prepared.lock().unwrap();
            if acts || prepared.contains_key(id) {
                prepared.insert(
                    id.into(),
                    Prepared {
                        pin,
                        at: Instant::now(),
                    },
                );
            }
        }
        // The timer learns of the pin's expiry.
        let _ = self.0.nudge.lock().unwrap().send(());
        self.run(cmds);
        self.0.lab.stepped();
    }

    /// **Restart** on a dev app's row. The check reads and hashes the program, so it runs off
    /// the caller's thread.
    pub fn restart(&self, id: &str) {
        let me = self.clone();
        let asked = id.to_string();
        let started = std::thread::Builder::new()
            .name("restart-chosen".into())
            .spawn(move || me.restart_now(&asked));
        if let Err(why) = started {
            log::warn!("restart {id}: {why}; checked on the caller's thread");
            self.restart_now(id);
        }
    }

    /// [`Supervisor::restart`], on this thread. As for a rebuild, the whole start check runs and
    /// the program is pinned BEFORE anything is stopped: a failed check leaves the running copy
    /// and puts one line under its row.
    pub fn restart_now(&self, id: &str) {
        if self.off_pending(id) {
            return;
        }
        // An earlier refusal's line goes while this press is checked.
        self.feed(Ev::RestartRefused {
            id: id.into(),
            line: None,
        });
        let mut name = None;
        let checked = Registry::open_from_env(&self.0.home)
            .map_err(|e| (NoRestart::Failed, format!("registry not read: {e:?}")))
            .and_then(|reg| {
                name = Some(reg.module_name(id));
                restart_preflight(&reg, id)
            });
        let pin = match checked {
            Ok(p) => Arc::new(p),
            Err((kind, why)) => {
                log::info!("restart {id}: not done, the running copy stays: {why}");
                let name = name.as_deref().unwrap_or("the app");
                let line = match kind {
                    NoRestart::NotKept => words::restart_refused_not_kept(name),
                    NoRestart::NeedsOk => words::restart_refused_needs_ok(name),
                    NoRestart::Failed => words::restart_refused(name),
                };
                self.feed(Ev::RestartRefused {
                    id: id.into(),
                    line: Some(line),
                });
                return;
            }
        };
        let cmds = self
            .0
            .policy
            .lock()
            .unwrap()
            .handle(Ev::RestartByHand { id: id.into() }, Instant::now());
        // The pin is kept only when this press stops something: its launch takes it.
        if cmds
            .iter()
            .any(|c| matches!(c, Cmd::Exit { id: i } if i == id))
        {
            self.0.prepared.lock().unwrap().insert(
                id.into(),
                Prepared {
                    pin,
                    at: Instant::now(),
                },
            );
        }
        // The timer learns of the pin's expiry.
        let _ = self.0.nudge.lock().unwrap().send(());
        self.run(cmds);
        self.0.lab.stepped();
    }

    /// The pin taken before the stop, spent whether or not it is used: it is taken out of the
    /// map at the start of every launch, so no refusal path can leave the file locked.
    fn take_prepared(&self, id: &str) -> Option<Prepared> {
        self.0.prepared.lock().unwrap().remove(id)
    }

    /// Test seam: pins `exe` as a new build prepared before a stop, as `rebuilt` does.
    #[doc(hidden)]
    pub fn hold_prepared(&self, id: &str, exe: &Path) -> std::io::Result<()> {
        let pin = Arc::new(crate::pin::Pin::open(exe)?);
        self.0.prepared.lock().unwrap().insert(
            id.into(),
            Prepared {
                pin,
                at: Instant::now(),
            },
        );
        Ok(())
    }

    /// Whether a pin taken before a stop is still held for `id` (tests, diagnostics).
    #[doc(hidden)]
    pub fn prepared_held(&self, id: &str) -> bool {
        self.0.prepared.lock().unwrap().contains_key(id)
    }

    fn prune_prepared(&self) {
        prune_expired(&mut self.0.prepared.lock().unwrap(), Instant::now());
    }

    /// "Start with default settings" (§7.8).
    pub fn start_with_defaults(&self, id: &str) {
        self.feed(Ev::StartDefaults { id: id.into() });
    }

    /// "Go back to <previous>" (the ladder's third step).
    pub fn go_back(&self, id: &str) {
        self.feed(Ev::GoBack { id: id.into() });
    }

    /// "Turn off <Module>" (the ladder's last step): saved as off, like the Modules page's
    /// switch, then stopped. `Err` when the save failed: the app is stopped all the same, may
    /// be on again after Hideout restarts, and `module.<id>.off` says so (#1553). A hand-over
    /// under way for it then starts nothing.
    ///
    /// Waits for a held settings file: a window asks [`Supervisor::ask_turn_off`].
    pub fn turn_off(&self, id: &str) -> Result<(), String> {
        // Chosen, then marked, both before anything is written, so a hand-over's start sees it
        // ([`Supervisor::begin_hand_over`], [`Supervisor::start_after_hand_over`]).
        let nth = self.choose(id, false);
        self.mark_turned_off(id, true);
        let choosing = self.choosing();
        let read = list_stamp(&self.0.home);
        let saved = self.write_off(id, None);
        let settled = self.settle_off(id, read, saved, choosing);
        self.off_settled(id, nth);
        settled
    }

    /// [`Self::turn_off`] for giving an app back to run on its own (#1705). Unlike a plain
    /// Turn off it does nothing, and answers `Err`, unless the Off is saved. `on_exit` runs
    /// once no instance of the app runs: at once when none does, else when the instance's
    /// process has exited.
    pub fn turn_off_then(&self, id: &str, on_exit: OnExit) -> Result<(), String> {
        let choosing = self.choosing();
        let read = list_stamp(&self.0.home);
        if let Err(e) = self.write_off(id, None) {
            if self.file_says_on(id) {
                log::warn!("supervisor: {id}: off not saved, left running: {e:?}");
                return Err(format!("{e:?}"));
            }
        }
        let nth = self.choose(id, false);
        self.mark_turned_off(id, true);
        let settled = self.settle_off(id, read, Ok(()), choosing);
        self.off_settled(id, nth);
        // Registered after the stop was asked for, then looked at: an exit seen in between
        // is found by this look.
        self.0.exits.lock().unwrap().insert(id.into(), on_exit);
        self.exit_seen(id);
        settled
    }

    /// Runs what waits for `id`'s exit, if no instance of it runs or is being started.
    fn exit_seen(&self, id: &str) {
        let run = {
            let mut exits = self.0.exits.lock().unwrap();
            let busy = self.0.launching.lock().unwrap().iter().any(|l| l == id)
                || self.0.live.lock().unwrap().contains_key(id);
            if busy {
                None
            } else {
                exits.remove(id)
            }
        };
        if let Some(run) = run {
            run();
        }
    }

    /// Saves `id` as off, waiting `wait` for a held settings file (`None`: the usual time).
    fn write_off(&self, id: &str, wait: Option<Duration>) -> Result<(), hideout_registry::Failure> {
        // From the environment, so a lab hub's lab modules are known and saved too (#1076).
        Registry::open_from_env(&self.0.home).and_then(|r| {
            let mut r = match wait {
                Some(w) => r.with_hub_wait(w),
                None => r,
            };
            r.set_enabled(id, false)
        })
    }

    /// What follows the save of an Off, under the `choosing` lock it was made under.
    fn settle_off(
        &self,
        id: &str,
        read: u64,
        saved: Result<(), hideout_registry::Failure>,
        choosing: MutexGuard<'_, ()>,
    ) -> Result<(), String> {
        if let Err(e) = &saved {
            log::warn!("supervisor: {id}: off not saved: {e:?}");
        }
        let unsaved = saved
            .as_ref()
            .err()
            .filter(|_| self.file_says_on(id))
            .map(words::OffUnsaved::of);
        if unsaved.is_some() {
            self.note_list(id, read);
        }
        let ev = match unsaved {
            Some(why) => Ev::DisableUnsaved { id: id.into(), why },
            None => Ev::Disable { id: id.into() },
        };
        self.feed_choice(ev, choosing);
        // The user's choice: nothing is left to try again at the next start.
        self.forget_start_hold(id);
        // An app whose manifest can't be used has nothing for the policy to stop, so what it
        // left is ended here too (#1588).
        self.end_retired(id);
        saved.map_err(|e| format!("{e:?}"))
    }

    /// [`Supervisor::turn_off`] for a window's thread (#1553): tried once, without waiting for
    /// the settings file or for another choice being saved. Held: the app is stopped at once,
    /// its Off is [`words::OffUnsaved::Saving`], the saving thread makes the save, and `done`
    /// gets the answer there. `done` isn't called for an answer given now.
    pub fn ask_turn_off(&self, id: &str, done: TurnDone) -> TurnAsk {
        let nth = self.choose(id, false);
        self.mark_turned_off(id, true);
        let Some(choosing) = self.free_to_choose() else {
            return self.hand_off(id, false, nth, None, done);
        };
        let read = list_stamp(&self.0.home);
        let saved = self.write_off(id, Some(Duration::ZERO));
        let busy = held_by_writer(&saved);
        if busy && self.file_says_on(id) {
            return self.hand_off(id, false, nth, Some(choosing), done);
        }
        let settled = self.settle_off(id, read, saved, choosing);
        self.off_settled(id, nth);
        TurnAsk::Now(Turned::of(settled, busy))
    }

    /// [`Supervisor::turn_on`] for a window's thread (#1553), as
    /// [`Supervisor::ask_turn_off`]. Nothing is started before the save is made.
    pub fn ask_turn_on(&self, id: &str, done: TurnDone) -> TurnAsk {
        let nth = self.choose(id, true);
        self.mark_turned_off(id, false);
        if let Some(choosing) = self.free_to_choose() {
            match self.save_on_within(id, Some(Duration::ZERO)) {
                Ok(()) => {
                    return TurnAsk::Now(if self.start_saved(id, choosing) {
                        Turned::Saved
                    } else {
                        Turned::Superseded
                    });
                }
                Err(why) => {
                    if !self.take_on_busy(id) {
                        drop(choosing);
                        self.end_saving(id, nth, false);
                        return TurnAsk::Now(Turned::Refused { why, busy: false });
                    }
                }
            }
        }
        self.hand_off(id, true, nth, None, done)
    }

    /// The choice for `id` that waits for the saving thread: `true` a Turn on.
    pub fn saving(&self, id: &str) -> Option<bool> {
        self.choices().saving.get(id).map(|(_, on)| *on)
    }

    fn choices(&self) -> MutexGuard<'_, Choices> {
        self.0
            .choices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A new choice for `id`: one still waiting from before it does nothing. An Off holds
    /// every start of the app from here until it is settled.
    fn choose(&self, id: &str, on: bool) -> u64 {
        let mut c = self.choices();
        c.saving.remove(id);
        let latest = c.latest.entry(id.into()).or_default();
        *latest += 1;
        let nth = *latest;
        if on {
            c.off.remove(id);
        } else {
            c.off.insert(id.into(), nth);
        }
        nth
    }

    /// The number of the user's latest choice for `id`; 0 before the first one.
    pub fn latest_choice(&self, id: &str) -> u64 {
        self.choices().latest.get(id).copied().unwrap_or(0)
    }

    /// Whether a Turn off of `id` is chosen and not settled yet: nothing starts the app then.
    pub fn off_pending(&self, id: &str) -> bool {
        self.choices().off.contains_key(id)
    }

    fn off_settled(&self, id: &str, nth: u64) {
        let mut c = self.choices();
        if c.off.get(id) == Some(&nth) {
            c.off.remove(id);
        }
    }

    /// Choice `nth` of `id` ended without a save. While it is still the latest, an Off an
    /// earlier choice left "saving" has nobody else to answer it: it is unsaved while the file
    /// says on, and saved otherwise.
    fn end_saving(&self, id: &str, nth: u64, busy: bool) {
        if self.off_unsaved(id) != Some(words::OffUnsaved::Saving) {
            return;
        }
        let read = list_stamp(&self.0.home);
        let on = self.file_says_on(id);
        if on {
            self.note_list(id, read);
        }
        let cmds = {
            let c = self.choices();
            if c.latest.get(id) != Some(&nth) {
                return;
            }
            let mut policy = self.0.policy.lock().unwrap();
            if policy.off_unsaved_why(id) != Some(words::OffUnsaved::Saving) {
                return;
            }
            let ev = if on {
                let why = if busy {
                    words::OffUnsaved::Busy
                } else {
                    words::OffUnsaved::Unsaved
                };
                Ev::DisableUnsaved { id: id.into(), why }
            } else {
                Ev::Disable { id: id.into() }
            };
            policy.handle(ev, Instant::now())
        };
        self.run(cmds);
        self.0.lab.stepped();
    }

    /// Asked right before a launch: an Off chosen since the command was made wins. One the
    /// policy has not heard of yet is told to it here, so the app doesn't stay "starting". It
    /// is told as [`words::OffUnsaved::Saving`], never as Off: nothing is saved yet, and the
    /// save, or a later choice that is refused, ends it.
    fn off_holds_launch(&self, id: &str) -> bool {
        let cmds = {
            let c = self.choices();
            let mut policy = self.0.policy.lock().unwrap();
            if policy.enabled(id) == Some(false) {
                Vec::new()
            } else if c.off.contains_key(id) {
                let ev = Ev::DisableUnsaved {
                    id: id.into(),
                    why: words::OffUnsaved::Saving,
                };
                policy.handle(ev, Instant::now())
            } else {
                return false;
            }
        };
        log::info!("supervisor: {id}: not started: it is turned off");
        self.run(cmds);
        true
    }

    /// The user pressed a `launch` button on the app `id`'s page (§4.11, v1.29): checks the
    /// declared program and starts it apart from the hub ([`crate::launch_button`]). `Err` is
    /// the line the app shows. Only that press may reach this.
    pub fn launch_declared(&self, id: &str, launch: &str) -> Result<(), String> {
        // A `hosted` entry starts kept by the hub, as its row's Start would (v1.37).
        if self.is_hosted(id, launch) {
            return self.host_start(id, launch, hideout_contract::messages::LaunchBy::You);
        }
        let off = {
            let c = self.choices();
            let policy = self.0.policy.lock().unwrap();
            c.off.contains_key(id) || policy.enabled(id) == Some(false)
        };
        crate::launch_button::start_declared(&self.0.home, id, launch, off, &|exe, args| {
            let started = crate::launch_button::spawn_out_of_jobs(exe, args)?;
            log::info!("supervisor: {id}: {launch} started, pid {}", started.pid());
            Ok(())
        })
    }

    /// The `choosing` lock, if it is free now and no choice waits to be saved before this one.
    fn free_to_choose(&self) -> Option<MutexGuard<'_, ()>> {
        if self.choices().queued > 0 {
            return None;
        }
        match self.0.choosing.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Hands a choice to the saving thread, started at the first one.
    fn hand_off(
        &self,
        id: &str,
        on: bool,
        nth: u64,
        choosing: Option<MutexGuard<'_, ()>>,
        done: TurnDone,
    ) -> TurnAsk {
        let (saver, cmds) = {
            let mut c = self.choices();
            c.queued += 1;
            let saver = c.saver.get_or_insert_with(start_saver).clone();
            // A choice made since this one is the one to show; this job then does nothing.
            let latest = c.latest.get(id) == Some(&nth);
            if latest {
                c.saving.insert(id.into(), (nth, on));
            }
            // Under the same lock as a start's check, so no start slips in between (and said
            // before the job is sent, so the answer can't come first).
            let cmds = (latest && !on).then(|| {
                let ev = Ev::DisableUnsaved {
                    id: id.into(),
                    why: words::OffUnsaved::Saving,
                };
                self.0.policy.lock().unwrap().handle(ev, Instant::now())
            });
            (saver, cmds)
        };
        drop(choosing);
        log::info!("supervisor: {id}: turn on={on} waits for the settings file");
        if let Some(cmds) = cmds {
            self.run(cmds);
            self.0.lab.stepped();
        }
        let job = Waiting {
            sup: self.clone(),
            id: id.into(),
            on,
            nth,
            done,
        };
        if let Err(unsent) = saver.send(job) {
            log::error!("supervisor: {id}: the saving thread is gone");
            self.choices().saver = None;
            unsent.0.finish(Turned::Lost);
        }
        TurnAsk::Saving
    }

    /// One waiting choice, on the saving thread.
    fn save_waiting(&self, id: &str, on: bool, nth: u64) -> Turned {
        let choosing = self.choosing();
        // Looked at under the lock: a later choice wins.
        if self.choices().latest.get(id) != Some(&nth) {
            return Turned::Superseded;
        }
        if !on {
            let read = list_stamp(&self.0.home);
            let saved = self.write_off(id, None);
            let busy = held_by_writer(&saved);
            return Turned::of(self.settle_off(id, read, saved, choosing), busy);
        }
        match self.save_on_within(id, None) {
            Ok(()) => {
                if self.start_saved(id, choosing) {
                    Turned::Saved
                } else {
                    Turned::Superseded
                }
            }
            Err(why) => Turned::Refused {
                busy: self.take_on_busy(id),
                why,
            },
        }
    }

    /// Whether the saved settings say `id` is on; settings that can't be read count as on.
    fn file_says_on(&self, id: &str) -> bool {
        Registry::open_from_env(&self.0.home).map_or(true, |r| r.hub.enabled(id))
    }

    /// Why `id`'s Off isn't saved, while it isn't (#1553).
    pub fn off_unsaved(&self, id: &str) -> Option<words::OffUnsaved> {
        self.0.policy.lock().unwrap().off_unsaved_why(id)
    }

    /// `read`: [`list_stamp`] from before the save that failed, so a change made right after
    /// the failure still counts as one.
    fn note_list(&self, id: &str, read: u64) {
        self.0.list_seen.lock().unwrap().insert(id.into(), read);
    }

    /// The `choosing` lock. It guards no data, so a panic under it leaves nothing half done.
    fn choosing(&self) -> MutexGuard<'_, ()> {
        self.0
            .choosing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The inventory watch woke (#1553, #1561). An app saved as off by now no longer has an
    /// unsaved Off. One still saved as on stays stopped, whoever wrote that, and if the app list
    /// changed since the last try its Off is saved once more; a try that fails says nothing new.
    /// An app held for a hand-over is left alone.
    pub fn reread_off(&self) {
        // Taken first: the policy's lock is not held while the hand-overs' is taken.
        let unsaved = self.0.policy.lock().unwrap().off_unsaved();
        for id in unsaved {
            let choosing = self.choosing();
            // Looked at under the lock: a Start again or a Turn off may have settled it.
            // One still waiting for the saving thread is that thread's to answer.
            if matches!(
                self.off_unsaved(&id),
                None | Some(words::OffUnsaved::Saving)
            ) || self.hand_over_held(&id)
            {
                continue;
            }
            if self.file_says_on(&id) {
                let now = list_stamp(&self.0.home);
                if self.0.list_seen.lock().unwrap().insert(id.clone(), now) == Some(now) {
                    continue;
                }
                let saved = Registry::open_from_env(&self.0.home)
                    .and_then(|mut r| r.set_enabled(&id, false));
                if let Err(e) = saved {
                    log::info!("supervisor: {id}: off still not saved: {e:?}");
                    continue;
                }
                log::info!("supervisor: {id}: off saved at a change of the app list");
            }
            self.feed_choice(Ev::SavedBack { id, failed: None }, choosing);
        }
    }

    /// "Remove from Hideout…" (product slice 6): the module is stopped first if it runs, then
    /// the registry forgets it (its permissions, keyboard grant and binding go with the
    /// inventory entry; a hub-installed module's own `modules\<id>` folder goes, an adopted
    /// one's install and settings are never touched), the secrets stored for it in Hideout
    /// are deleted, and the supervisor drops its records. A
    /// running module is removed when its instance ends (no waiting, no polling); `Ok` then
    /// means "stopping, then removed". The page's row goes with the inventory watch's next list.
    ///
    /// It removes the addition listed when it was asked, and no other: an app added again under
    /// the id meanwhile stays listed with its own secrets, the answer is `Err` and
    /// [`Supervisor::take_added_again`] says so.
    ///
    /// `answer` is the user's pick for the app's data: `None` (no one was asked: every caller
    /// but the Apps page) keeps it. [`resolve`] turns the app's `[lifecycle] data` policy and
    /// the answer into Keep or Delete; Delete runs last, after the app is stopped and its
    /// record and secrets are gone. If that delete fails the app stays removed, `Err` is
    /// returned and [`Supervisor::take_data_kept`] says so once.
    pub fn remove(&self, id: &str, answer: Option<DataChoice>) -> Result<(), String> {
        let asked = hideout_registry::secrets_addition(&self.0.home, id);
        // The policy is read before the record goes: after it there is no manifest.
        let policy = self.data_policy_of(id);
        let choice = resolve(policy.flatten(), answer);
        // Only an installed app's policy is written down: a second Remove of an app that is
        // already gone (no record, no manifest) must not wipe what the first one read.
        if let Some(policy) = policy {
            self.0.data_policy.lock().unwrap().insert(id.into(), policy);
        }
        self.0.added_again.lock().unwrap().remove(id);
        self.0.list_busy.lock().unwrap().remove(id);
        self.0.data_kept.lock().unwrap().remove(id);
        self.0.not_checked.lock().unwrap().remove(id);
        // A Delete that was asked for where the rule can't be read keeps the data, and says so
        // when the Remove ends (never a silent Keep).
        if answer == Some(DataChoice::Delete) && policy.flatten().is_none() {
            self.0.unchecked.lock().unwrap().insert(id.into());
        } else {
            self.0.unchecked.lock().unwrap().remove(id);
        }
        if self.0.live.lock().unwrap().contains_key(id) {
            self.0
                .removing
                .lock()
                .unwrap()
                .insert(id.into(), (asked, choice));
            self.feed(Ev::Disable { id: id.into() });
            // It may have ended between the check and the flag.
            if !self.0.live.lock().unwrap().contains_key(id) {
                let waiting = self.0.removing.lock().unwrap().remove(id);
                if let Some((asked, choice)) = waiting {
                    return self.finish_remove(id, asked, choice);
                }
            }
            return Ok(());
        }
        self.finish_remove(id, asked, choice)
    }

    /// The `[lifecycle] data` policy of `id`. `None`: the app has no record (or the registry
    /// can't be read). `Some(None)`: installed, but no readable manifest, or an app whose data
    /// a Remove never deletes (a lab module).
    fn data_policy_of(&self, id: &str) -> Option<Option<DataPolicy>> {
        // Read-only and cheap: this runs for a click on the page.
        let reg = Registry::open_to_read_from_env(&self.0.home).ok()?;
        if !reg.inventory.modules.contains_key(id) {
            return None;
        }
        if reg.is_lab(id) {
            return Some(None);
        }
        Some(reg.manifest(id).map(|m| m.lifecycle_data))
    }

    /// What the Apps page may offer for `id`'s data ([`DataRule`], #1972): a choice, none because
    /// its maker keeps the data, or none because the rule can't be read (the data then stays).
    pub fn data_rule(&self, id: &str) -> DataRule {
        DataRule::of(self.data_policy_of(id).flatten())
    }

    /// Whether the last Remove of `id` kept the data because its rule could not be read, though
    /// a Delete was asked for. Says so once.
    pub fn take_data_not_checked(&self, id: &str) -> bool {
        self.0.not_checked.lock().unwrap().remove(id)
    }

    /// Whether the last Remove or Finish removing of `id` finished except for deleting its
    /// data, which stays. Says so once.
    pub fn take_data_kept(&self, id: &str) -> bool {
        self.0.data_kept.lock().unwrap().remove(id)
    }

    /// Whether the last Remove of `id` ended because the app was added again while it ran. Says
    /// so once.
    pub fn take_added_again(&self, id: &str) -> bool {
        self.0.added_again.lock().unwrap().remove(id)
    }

    /// Whether the last Remove of `id` could not finish because the list of apps was being
    /// saved. Says so once.
    pub fn take_list_busy(&self, id: &str) -> bool {
        self.0.list_busy.lock().unwrap().remove(id)
    }

    /// Runs `f` with what the saved list says of `id` now, holding the router's lock, which
    /// saving a secret and setting one aside need, and `inventory.lock`, which every save of the
    /// list needs: no add moves between what `f` is told and what it deletes. The router's lock
    /// comes first, and `inventory.lock` is not waited for: held elsewhere, the answer is
    /// [`std::io::ErrorKind::WouldBlock`]. `f` saves nothing to the list.
    fn with_list_held<T>(
        &self,
        id: &str,
        f: impl FnOnce(OnList, &mut Router) -> T,
    ) -> std::io::Result<T> {
        let home = &self.0.home;
        let mut answer = Err(std::io::Error::other("the router was not asked"));
        self.0.hub.act(|r| {
            answer =
                Inventory::hold(&home.join("inventory.json")).map(|_held| f(on_list(home, id), r));
            Vec::new()
        });
        answer
    }

    /// Where the end of a waiting Remove is told ([`RemoveDone`]).
    pub fn set_remove_done(&self, f: RemoveDone) {
        *self.0.remove_done.lock().unwrap() = Some(f);
    }

    fn remove_done(&self, id: &str, r: Result<(), String>) {
        let f = self.0.remove_done.lock().unwrap().clone();
        if let Some(f) = f {
            f(id, r);
        }
    }

    /// The registry's own "running" guard can't fire here (this opens a fresh registry; only the
    /// supervisor knows what runs), so the supervisor's `live` map is the guard: nothing is
    /// removed while an instance of the module is live.
    fn finish_remove(&self, id: &str, asked: Asked, choice: DataChoice) -> Result<(), String> {
        let mut busy = false;
        let read = list_stamp(&self.0.home);
        let done = self.remove_ended(id, asked, choice, &mut busy);
        // A Remove that stopped the app and then failed: while the file still says on, it
        // isn't Off (#1553).
        let stopped = self.0.policy.lock().unwrap().state(id) == Some(State::Off);
        if done.is_err() && stopped && !self.not_started_here(id) && self.file_says_on(id) {
            let why = if busy || self.0.list_busy.lock().unwrap().contains(id) {
                words::OffUnsaved::Busy
            } else {
                words::OffUnsaved::Unsaved
            };
            self.note_list(id, read);
            self.feed(Ev::SavedBack {
                id: id.into(),
                failed: Some(why),
            });
        }
        done
    }

    /// `busy` is set when the registry's removal was refused because a file was being saved
    /// (#1553).
    fn remove_ended(
        &self,
        id: &str,
        asked: Asked,
        choice: DataChoice,
        busy: &mut bool,
    ) -> Result<(), String> {
        if self.0.live.lock().unwrap().contains_key(id) {
            return Err(format!("{id} is still running"));
        }
        // Nothing an ended instance left behind outlives the Remove (#1450), nor a program
        // its page kept running.
        self.end_retired(id);
        self.host_end_app(id, Duration::from_secs(5));
        launch_hook(&format!("removing {id}"));
        let mut reg = Registry::open_from_env(&self.0.home).map_err(|e| format!("{e:?}"))?;
        let done = reg
            .remove_if(id, |now| match &asked {
                Ok(addition) => now.addition == *addition,
                Err(NoAddition::NotListed) => false,
                Err(NoAddition::ListNotRead(_)) => true,
            })
            .map_err(|e| {
                // Read from the error itself, before it is text.
                *busy = matches!(words::OffUnsaved::of(&e), words::OffUnsaved::Busy);
                format!("{e:?}")
            });
        launch_hook(&format!("removed {id}"));
        if done.is_ok() {
            self.forget_start_hold(id);
        }
        // What the user stored for it goes with its record, so a later app with this id gets
        // none. The saved list decides, not `done`: the registry takes the record out first and
        // can still fail after that (a file of its copy in use), and a second Remove then finds
        // no record.
        let listed = self
            .with_list_held(id, |listed, r| {
                if listed == OnList::Gone {
                    r.forget_secrets(id);
                }
                listed
            })
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    self.0.list_busy.lock().unwrap().insert(id.into());
                }
                not_held(&e)
            })?;
        let list_gone = listed == OnList::Gone;
        match listed {
            OnList::Gone | OnList::Lab => {}
            OnList::Listed(now) => {
                let another = match &asked {
                    Ok(addition) => *addition != now,
                    Err(NoAddition::NotListed) => true,
                    Err(NoAddition::ListNotRead(_)) => false,
                };
                if another || done == Ok(true) {
                    self.0.added_again.lock().unwrap().insert(id.into());
                    return Err(format!("{id} was added again while it was being removed"));
                }
                done?;
                return Err(format!("{id} is still listed"));
            }
            OnList::NotRead => {
                done?;
                return Err(format!(
                    "{id}: the list of apps can't be read; its saved secrets are kept"
                ));
            }
        }
        done?;
        self.forget(id);
        log::info!("supervisor: {id} removed from Hideout");
        // Last: the app is stopped, its record and its secrets are gone (`OnList::Gone`: an
        // app another record holds, or a lab module, never gets here).
        if choice == DataChoice::Delete && list_gone {
            self.delete_data(id)?;
        }
        if list_gone && self.0.unchecked.lock().unwrap().remove(id) {
            log::warn!("supervisor: {id}: its data rule could not be read; its data was kept");
            self.0.data_kept.lock().unwrap().insert(id.into());
            self.0.not_checked.lock().unwrap().insert(id.into());
            return Err(format!(
                "{id} was removed, but its data was kept: {DATA_NOT_CHECKED}"
            ));
        }
        self.0.data_policy.lock().unwrap().remove(id);
        Ok(())
    }

    /// Deletes what Hideout kept of `id`'s data ([`Registry::delete_app_data`]), under the hold
    /// of the saved list: the delete runs only while that list still says the app is gone (an
    /// app installed again meanwhile keeps its data) and no instance of it is live. A failure,
    /// or a refusal, keeps the data and is remembered for [`Supervisor::take_data_kept`].
    fn delete_data(&self, id: &str) -> Result<(), String> {
        let home = &self.0.home;
        // A test seam, outside the hold: what runs here may change the saved list.
        launch_hook(&format!("deleting data {id}"));
        let done = self
            .with_list_held(id, |listed, _| {
                if listed != OnList::Gone {
                    return Err(format!("{id} was installed again, so its data was kept"));
                }
                if self.0.live.lock().unwrap().contains_key(id) {
                    return Err(format!("{id} is running, so its data was kept"));
                }
                Registry::open_from_env(home)
                    .map_err(|e| format!("{e:?}"))
                    .and_then(|reg| reg.delete_app_data(id).map_err(|e| e.to_string()))
            })
            .map_err(|e| not_held(&e))
            .and_then(|r| r);
        match done {
            Ok(_) => {
                log::info!("supervisor: {id}: its data is deleted");
                Ok(())
            }
            Err(why) => {
                log::warn!("supervisor: {id}: its data was kept ({why})");
                self.0.data_kept.lock().unwrap().insert(id.into());
                Err(format!("{id} was removed, but its data was kept: {why}"))
            }
        }
    }

    /// The question of every secret name saved for `id`: what removing it deletes. Run the
    /// answer on another thread than the page's; Hideout does not look at any value.
    pub fn secret_listing(&self, id: &str) -> hideout_router::secrets::Listing {
        self.0.hub.read(|r| r.secret_listing(id))
    }

    /// "Finish removing": what is left of a Remove that failed after the app's record went
    /// ([`Registry::finish_removal`]). Refused while an instance is live or the app is listed.
    /// `adopted`: what the app was when the user confirmed the Remove. `Ok` only when the
    /// app's saved secrets were deleted too.
    ///
    /// `answer`: the user's pick for the app's data, the one given to the Remove. It is resolved
    /// again against the policy the Remove read ([`resolve`]). A Hideout restarted since has no
    /// policy: it keeps the data and says so ([`NotFinished::DataKept`]). A Delete runs only
    /// once the record and the secrets are gone (the cleanup before it is safe to repeat), and
    /// a failure of it alone is [`NotFinished::DataKept`], so a retry only deletes.
    pub fn finish_removal(
        &self,
        id: &str,
        adopted: bool,
        answer: Option<DataChoice>,
    ) -> Result<(), NotFinished> {
        self.0.data_kept.lock().unwrap().remove(id);
        if self.0.live.lock().unwrap().contains_key(id) {
            return Err(NotFinished::Other(format!("{id} is still running")));
        }
        self.end_retired(id);
        // A Remove that failed may have left the secrets (the list was held or unreadable), so
        // they go first, on the saved list's word that the app is gone.
        let home = &self.0.home;
        let secrets = self
            .with_list_held(id, |listed, r| match listed {
                OnList::NotRead => Err(NotFinished::ListNotRead),
                OnList::Gone => r.try_forget_secrets(id).map_err(NotFinished::SecretsKept),
                OnList::Listed(_) | OnList::Lab => {
                    Err(NotFinished::Other(format!("{id} is listed")))
                }
            })
            .unwrap_or_else(|e| {
                Err(match e.kind() {
                    std::io::ErrorKind::WouldBlock => NotFinished::ListBusy,
                    _ => NotFinished::Other(not_held(&e)),
                })
            });
        // Only a delete that was tried and failed lets the rest of the cleanup go on.
        if !matches!(secrets, Ok(()) | Err(NotFinished::SecretsKept(_))) {
            return secrets;
        }
        let rest = Registry::open_from_env(home)
            .map_err(|e| format!("{e:?}"))
            .and_then(|mut reg| {
                reg.finish_removal(id, adopted)
                    .map_err(|e| format!("{e:?}"))
            });
        if rest.is_ok() {
            self.forget(id);
        }
        if let (Err(_), Err(why)) = (&secrets, &rest) {
            log::warn!("supervisor: {id}: the rest of its removal failed too ({why})");
        }
        secrets?;
        rest.map_err(NotFinished::Other)?;
        let stored = self.0.data_policy.lock().unwrap().get(id).copied();
        if answer == Some(DataChoice::Delete) && stored.flatten().is_none() {
            // No readable policy (this run never saw the Remove, or the manifest could not be
            // read): it can't be checked, so nothing is deleted, and the user is told.
            log::warn!("supervisor: {id}: no readable policy; its data was kept");
            return Err(NotFinished::DataKept(DATA_NOT_CHECKED.into()));
        }
        if resolve(stored.flatten(), answer) == DataChoice::Delete {
            self.delete_data(id).map_err(NotFinished::DataKept)?;
        }
        self.0.data_policy.lock().unwrap().remove(id);
        log::info!("supervisor: {id}: its removal is finished");
        Ok(())
    }

    /// Whether process `pid` may not grant (#1178): it runs inside a module's Job Object (a
    /// module or any child of one; breakaway is not allowed), or can't be inspected (fail
    /// closed).
    pub fn in_module_job(&self, pid: u32) -> bool {
        let Ok(p) = Process::open(pid) else {
            return true;
        };
        self.process_in_module_job(&p)
    }

    /// [`Supervisor::in_module_job`] for a process already opened (one handle for every check
    /// on a caller). Looks at the live instances' jobs and at the retired ones that still hold
    /// processes; empty retired jobs are dropped here.
    pub fn process_in_module_job(&self, p: &Process) -> bool {
        {
            let mut retired = self.0.retired.lock().unwrap();
            retired.retain(|(_, j)| alive(j));
            if retired.iter().any(|(_, j)| j.holds(p).unwrap_or(true)) {
                return true;
            }
        }
        let in_live = {
            let live = self.0.live.lock().unwrap();
            live.values()
                .filter_map(|l| l.job.as_ref())
                .any(|j| j.holds(p).unwrap_or(true))
        };
        // A program an app's page keeps, and what it started (§4.11).
        in_live || self.host_holds(p)
    }

    /// Test hook: jobs kept after their instance ended.
    pub fn retired_jobs(&self) -> usize {
        self.0.retired.lock().unwrap().len()
    }

    /// Ends everything `id` started (#1450): its live instance's job and process, and the jobs
    /// of its ended instances that still hold processes. Nothing of it running: nothing happens.
    fn end_all(&self, id: &str) {
        if let Some(l) = self.0.live.lock().unwrap().get(id) {
            l.kill(1);
        }
        self.end_retired(id);
    }

    /// Ends `id`'s live instance if it is `instance`: one that arrived for a module that may
    /// not run. A later instance, or none, is left as it is.
    fn end_instance(&self, id: &str, instance: u64) {
        let live = self.0.live.lock().unwrap();
        if let Some(l) = live.get(id).filter(|l| l.instance == instance) {
            l.kill(1);
        }
    }

    /// Makes `new` the live instance of `id`. One module has one live instance: an earlier one
    /// still listed (two starts overlapped) is ended here, with everything in its job, and
    /// never left running untracked (#1450). Its job stays listed for the caller check until
    /// it is empty.
    ///
    /// The instance with the higher number stays: one that arrives after a later one is the
    /// one ended. The ended one's job is listed before the `live` lock is let go, so it is
    /// never in neither list (lock order: `live`, then `retired`).
    fn set_live(&self, id: &str, new: Live) {
        let mut live = self.0.live.lock().unwrap();
        let out = match live.get(id) {
            Some(cur) if cur.instance > new.instance => new,
            _ => match live.insert(id.into(), new) {
                Some(old) => old,
                None => return,
            },
        };
        log::warn!(
            "supervisor: {id}: instance {} overlapped another start; ended",
            out.instance
        );
        out.kill(1);
        if let Some(job) = out.job {
            self.retire(id, job);
        }
    }

    /// Lists `job` as one an ended instance of `id` left, if it still holds processes (a job
    /// that can't be asked counts as holding some). Emptied jobs are dropped from the list.
    /// The job's processes are handed the job and written down with it, so that it can be found
    /// again after a hub restart (#1516), and anew when they change (#1588). Listing one
    /// already listed writes its processes down anew.
    fn retire(&self, id: &str, job: Arc<Job>) {
        let listed = Listed {
            id: id.to_string(),
            job: job.name.clone(),
            members: Vec::new(),
        };
        self.list(listed, job);
    }

    /// [`Supervisor::retire`] with what is already written for the job, which stays until its
    /// processes can be listed.
    fn list(&self, mut listed: Listed, job: Arc<Job>) {
        let mut retired = self.0.retired.lock().unwrap();
        if let Some((old, _)) = retired.iter().find(|(l, _)| l.job == job.name) {
            listed.members.clone_from(&old.members);
        }
        retired.retain(|(l, j)| l.job != job.name && alive(j));
        if alive(&job) {
            // Watched before its processes are listed, so none starts unseen in between.
            if let Some(Err(e)) = self.0.watch.as_ref().map(|w| w.0.add(&job)) {
                log::warn!("supervisor: {} not watched: {e}", job.name);
            }
            write_members(&mut listed.members, job.keep_members());
            retired.push((listed, job));
        }
    }

    /// Whether the job of this name is listed for an ended instance.
    fn lists(&self, name: &str) -> bool {
        let retired = self.0.retired.lock().unwrap();
        retired.iter().any(|(l, _)| l.job == name)
    }

    /// Lists again the jobs the last hub still listed (§7.9, #1516): each one that opens and in
    /// which one of its recorded processes still runs. One of an app that is `off` is ended. A
    /// job that can't be told to be the app's is left alone, and the log says so.
    fn list_again(&self, jobs: Vec<Listed>, off: impl Fn(&str) -> bool) {
        for l in jobs {
            let job = self.open_job_of(&l.id, &l.job);
            let ours = |j: &Job| l.members.iter().any(|m| j.runs(m.pid, m.started));
            match job {
                Some(job) if ours(&job) => {
                    let job = Arc::new(job);
                    if off(&l.id) {
                        log::info!(
                            "supervisor: {}: ending what an earlier instance left running",
                            l.id
                        );
                        job.kill(1);
                    }
                    self.list(l, job);
                }
                job => {
                    let runs = |m: &Member| {
                        Process::open_to_check(m.pid)
                            .is_ok_and(|p| p.running() && p.started().is_ok_and(|s| s == m.started))
                    };
                    if job.is_some_and(|j| alive(&j)) || l.members.iter().any(runs) {
                        log::warn!(
                            "supervisor: {}: what an earlier instance left running can't be \
                             identified any more; it is not ended",
                            l.id
                        );
                    }
                }
            }
        }
    }

    /// Ends the jobs `id`'s ended instances left with processes in them. They stay listed for
    /// the caller check until they are empty; the emptied ones are dropped.
    fn end_retired(&self, id: &str) {
        let mut retired = self.0.retired.lock().unwrap();
        for (_, j) in retired.iter().filter(|(l, _)| l.id == id) {
            j.kill(1);
        }
        retired.retain(|(_, j)| alive(j));
    }

    /// [`grant_listed_in`] on this hub's folder and router.
    pub fn grant_listed(
        &self,
        id: &str,
        list_code: &str,
        chosen: &[String],
        declined: &[String],
        by: &str,
    ) -> Result<hideout_registry::permission::Outcome, String> {
        grant_listed_in(
            &self.0.home,
            &self.0.hub,
            id,
            list_code,
            chosen,
            declined,
            by,
        )
    }

    /// The updater vouches for the program now installed for `id` (#1178): only with a
    /// signature-checked release ([`crate::attest::Verified`]), no path, hub-side only.
    pub fn attest_verified_update(
        &self,
        id: &str,
        update: &crate::attest::Verified,
    ) -> Result<(), String> {
        crate::attest::attest_installed(&self.0.home, id, update)
    }

    /// [`revoke_items_in`] on this hub's folder and router, reaching this supervisor's apps.
    pub fn revoke_items(
        &self,
        id: &str,
        items: Option<&[String]>,
    ) -> Result<TurnedOff, NotTurnedOff> {
        turn_off(&self.0.home, &self.0.hub, Some(self), id, items)
    }

    /// A turn-off that changes how `id` is contained could not be recorded (#1451): what runs
    /// of it is stopped and not started again ([`Ev::StopUnapplied`]). Whether it stopped
    /// anything.
    fn stop_unapplied(&self, id: &str) -> bool {
        let cmds = self
            .0
            .policy
            .lock()
            .unwrap()
            .handle(Ev::StopUnapplied { id: id.into() }, Instant::now());
        // It is ended either way; "stopped" is the row saying so (something ran or was due).
        let stopped = cmds
            .iter()
            .any(|c| matches!(c, Cmd::Publish { key, .. } if key.ends_with(".failed")));
        self.run(cmds);
        self.0.lab.stepped();
        stopped
    }

    /// A turn-off changed how `id` is contained (#1451): what runs of it is ended and started
    /// again as it is allowed now, through the policy's own restart ([`Ev::Reapply`]).
    fn apply_turn_off(&self, id: &str) -> Applies {
        let (tx, rx) = mpsc::channel();
        // Listed before the policy hears of it: the answer can come from another thread.
        self.0
            .applying
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .push(tx);
        let tracked = self.0.live.lock().unwrap().contains_key(id);
        let (instance, cmds) = {
            let mut p = self.0.policy.lock().unwrap();
            let instance = p.instance(id);
            let ev = Ev::Reapply {
                id: id.into(),
                instance: None,
            };
            (instance, p.handle(ev, Instant::now()))
        };
        let not_running = cmds.iter().any(|c| {
            matches!(
                c,
                Cmd::Applied {
                    how: Applied::NotRunning,
                    ..
                }
            )
        });
        let ends = cmds.iter().any(|c| matches!(c, Cmd::Kill { .. }));
        self.run(cmds);
        self.0.lab.stepped();
        if not_running {
            return Applies::NotRunning;
        }
        if ends && !tracked {
            // The policy counted an instance this supervisor holds no process of: nothing will
            // report its end, so it is reported here and the restart goes on.
            self.feed(Ev::Exited {
                id: id.into(),
                instance,
                code: 1,
            });
        }
        Applies::Restarting(rx)
    }

    /// **Turn on** from the Modules page: saved as on, then started as `enable` does (§7.4).
    /// A module with permissions still waiting for the permission dialog (§6.4) isn't turned
    /// on here: that dialog isn't built, so it answers why and the caller opens the module. In
    /// safe mode it is saved as on and not started ("On · not started in safe mode").
    pub fn turn_on(&self, id: &str) -> Result<(), String> {
        // The user's later choice: a hand-over under way may start it again.
        let nth = self.choose(id, true);
        self.mark_turned_off(id, false);
        let started = self.save_and_start(id);
        if started.is_err() {
            let busy = self.0.on_busy.lock().unwrap().contains(id);
            self.end_saving(id, nth, busy);
        }
        started.map(|_| ())
    }

    /// The start at the end of a hand-over or of the look for a copy, on its worker. `None`:
    /// the user turned the app off while it was held, or that Off still waits to be saved, so
    /// nothing starts (the later choice wins).
    pub fn start_after_hand_over(&self, id: &str) -> Option<Result<(), String>> {
        if self.turned_off_while_held(id) || self.off_pending(id) {
            return None;
        }
        let started = self.save_and_start(id);
        // A Turn off that came while this start was under way wins all the same.
        if self.turned_off_while_held(id) {
            // An unsaved off is logged by `turn_off`.
            let _ = self.turn_off(id);
            return None;
        }
        match started {
            Ok(false) => None,
            other => Some(other.map(|_| ())),
        }
    }

    /// Whether the last [`Supervisor::turn_on`] of `id` was refused because the settings file
    /// was held. Says so once.
    pub fn take_on_busy(&self, id: &str) -> bool {
        self.0.on_busy.lock().unwrap().remove(id)
    }

    /// The name a line uses for `id` (#1561). `None`: it has none of its own, and a line never
    /// shows the id.
    pub fn name_of(&self, id: &str) -> Option<String> {
        let policy = self.0.policy.lock().unwrap();
        crate::words::app_name(id, policy.name(id)?).map(str::to_owned)
    }

    /// `Ok(false)`: saved, and not started because an Off waits.
    fn save_and_start(&self, id: &str) -> Result<bool, String> {
        let choosing = self.choosing();
        self.save_on(id)?;
        Ok(self.start_saved(id, choosing))
    }

    /// What follows the save of a Turn on, under the `choosing` lock it was made under. False:
    /// an Off chosen since waits, so nothing was done.
    fn start_saved(&self, id: &str, choosing: MutexGuard<'_, ()>) -> bool {
        if self.safe_mode() {
            log::info!("supervisor: {id}: turned on; not started in safe mode");
        }
        let (cmds, dropped) = {
            // The check and the policy's Enable under one lock: an Off chosen later is told to
            // the policy after it, and stops what this starts.
            let c = self.choices();
            if c.off.contains_key(id) {
                return false;
            }
            self.forget_start_hold(id);
            // Turned on again while its Remove waited for it to stop: the Remove is dropped.
            let dropped = self.0.removing.lock().unwrap().remove(id).is_some();
            // The user's Turn on ends an unsaved Off, also when there was nothing to write.
            let ev = Ev::Enable { id: id.into() };
            let cmds = self.0.policy.lock().unwrap().handle(ev, Instant::now());
            (cmds, dropped)
        };
        drop(choosing);
        self.run(cmds);
        self.0.lab.stepped();
        if dropped {
            self.remove_done(id, Err("turned on again".into()));
        }
        // A fact it waits for that was set while it was off starts it now (§4.6, v1.10).
        self.0.hub.act(|r| r.activation_due(Some(id)));
        true
    }

    /// Whether `id` is held for a hand-over that has not ended.
    pub fn hand_over_held(&self, id: &str) -> bool {
        self.0.handing.lock().unwrap().contains_key(id)
    }

    /// Whether a file that says on must not start `id` here: it is held for a hand-over, or
    /// the one at this start did not go.
    fn not_started_here(&self, id: &str) -> bool {
        self.hand_over_held(id) || self.0.from_start.lock().unwrap().contains(id)
    }

    fn forget_start_hold(&self, id: &str) {
        self.0.from_start.lock().unwrap().remove(id);
    }

    fn turned_off_while_held(&self, id: &str) -> bool {
        self.0.handing.lock().unwrap().get(id) == Some(&true)
    }

    /// The user's latest choice for an app held for a hand-over; nothing for any other app.
    fn mark_turned_off(&self, id: &str, off: bool) {
        if let Some(held) = self.0.handing.lock().unwrap().get_mut(id) {
            *held = off;
        }
    }

    /// A hand-over begins: `id` is held (nothing the inventory watch reads starts it) and saved
    /// as on, so a hub that exits mid hand-over starts it at the next start. A save that fails
    /// holds nothing.
    pub fn begin_hand_over(&self, id: &str) -> Result<(), String> {
        // A Turn off still being saved says the app is off: nothing starts it. Looked at
        // before the lock too, so a window's thread doesn't wait behind that save.
        if self.off_pending(id) {
            return Err(OFF_PENDING.into());
        }
        // So no retry of an unsaved Off writes off over this saved on (#1561).
        let _choosing = self.choosing();
        self.0.handing.lock().unwrap().insert(id.to_string(), false);
        // Looked at after the hold: an Off chosen from here on marks the hold.
        if self.off_pending(id) {
            self.0.handing.lock().unwrap().remove(id);
            return Err(OFF_PENDING.into());
        }
        let saved = self.save_on(id);
        if saved.is_err() {
            self.0.handing.lock().unwrap().remove(id);
        } else {
            // The user's own hand-over: one that fails is saved back as off.
            self.forget_start_hold(id);
        }
        saved
    }

    /// A hand-over ended. `went`: the copy has gone, the hold is dropped and the caller starts
    /// the app. Otherwise the copy stays and nothing is started. For a hold of the startup
    /// pass the row stays saved as on, so the next start tries again, and nothing starts the
    /// app in this run until the user chooses. For any other the row is saved back as off
    /// (nothing is stopped), so the app is not started beside the copy at the next start or by
    /// the inventory watch.
    /// `false`: the user turned the app off while it was held, or an Off still waits to be
    /// saved, so the caller starts nothing.
    pub fn end_hand_over(&self, id: &str, went: bool) -> bool {
        let waits = self.off_pending(id);
        // Only a hand-over that began holds the id: a late check or a plain start has nothing
        // to end, and a row saved on by anything else is never turned off here.
        if !self.hand_over_held(id) {
            return !waits;
        }
        if went || self.0.from_start.lock().unwrap().contains(id) {
            if went {
                self.forget_start_hold(id);
            }
            let off = self.0.handing.lock().unwrap().remove(id) == Some(true);
            return !off && !waits;
        }
        let read = list_stamp(&self.0.home);
        let off = Registry::open_from_env(&self.0.home).and_then(|mut r| r.set_enabled(id, false));
        if let Err(e) = &off {
            log::warn!("supervisor: {id}: not saved back as off after a failed hand-over: {e:?}");
        }
        let failed = off
            .as_ref()
            .err()
            .filter(|_| self.file_says_on(id))
            .map(words::OffUnsaved::of);
        if failed.is_some() {
            self.note_list(id, read);
        }
        // Said while the app is still held, so nothing reads it as settled in between.
        self.feed(Ev::SavedBack {
            id: id.into(),
            failed,
        });
        let off = self.0.handing.lock().unwrap().remove(id) == Some(true);
        !off && !waits
    }

    /// Only the saving half of [`Supervisor::turn_on`]: the row is saved as on (the same checks)
    /// and nothing is started. A hand-over saves first, so a hub that restarts before the app
    /// has started brings it up at its own start.
    pub fn save_on(&self, id: &str) -> Result<(), String> {
        self.save_on_within(id, None)
    }

    /// [`Supervisor::save_on`], waiting `wait` for a held settings file (`None`: the usual
    /// time).
    fn save_on_within(&self, id: &str, wait: Option<Duration>) -> Result<(), String> {
        self.0.on_busy.lock().unwrap().remove(id);
        // A withdrawn version is never turned on, however the ask came (#1026).
        let withdrawn = Registry::open_from_env(&self.0.home)
            .ok()
            .and_then(|r| r.revocation_of(id));
        if let Some(w) = withdrawn {
            let e = format!("trust.revoked: {id}@{} was withdrawn", w.version);
            log::warn!("supervisor: {id}: not turned on: {e}");
            return Err(e);
        }
        let saved = Registry::open_from_env(&self.0.home)
            .map_err(|e| format!("{e:?}"))
            .and_then(|r| {
                let mut r = match wait {
                    Some(w) => r.with_hub_wait(w),
                    None => r,
                };
                // A new or moved program file voids its grants first (#1178); then anything
                // still waiting, or a void binding, sends the user to the dialog.
                let _ = r.void_if_changed(id, &hideout_registry::catalogs::now_utc());
                if r.app_file_unreadable(id) {
                    // The page picks its own line by this mark; the text is never shown.
                    return Err(format!("{UNREADABLE}: the app file could not be read"));
                }
                let waits = r
                    .inventory
                    .modules
                    .get(id)
                    .is_some_and(|m| !m.pending_permissions.is_empty())
                    || r.binding_void(id).is_some();
                if waits {
                    return Err("Hideout needs your OK first. Press Turn on… to review.".into());
                }
                // Already saved as on (an app stopped with its Off unsaved, #1553): nothing
                // to write, so a held settings file can't refuse the start.
                if r.hub.enabled(id) && r.inventory.modules.contains_key(id) {
                    return Ok(());
                }
                r.set_enabled(id, true).map_err(|e| {
                    if words::OffUnsaved::of(&e) == words::OffUnsaved::Busy {
                        self.0.on_busy.lock().unwrap().insert(id.into());
                    }
                    format!("{e:?}")
                })
            });
        if let Err(e) = saved {
            log::warn!("supervisor: {id}: not turned on: {e}");
            return Err(e);
        }
        Ok(())
    }

    /// **Start normally** (§7.10, the safe-mode banner and the tray menu): clears `hideout.toml`'s
    /// `safe_mode` flag, turns `hub.safe_mode` off and starts the enabled modules, all in this
    /// hub: no restart. Safe to press twice. The flag not being saved is logged; the modules
    /// start anyway, and the next hub start would be in safe mode again.
    pub fn start_normally(&self) {
        let saved = Registry::open_from_env(&self.0.home)
            .map_err(|e| format!("{e:?}"))
            .and_then(|mut r| r.set_safe_mode(false).map_err(|e| format!("{e:?}")));
        if let Err(e) = saved {
            log::warn!("supervisor: safe mode off not saved: {e}");
        }
        if let Err(e) = crate::closes::clear_safe_mode_cause(&self.0.home) {
            log::warn!("supervisor: run\\hub-run.json not saved: {e}");
        }
        self.0.hub.act(|r| r.set_safe_mode(false));
        let cmds = self
            .0
            .policy
            .lock()
            .unwrap()
            .handle(Ev::StartNormally, Instant::now());
        let starting = cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Launch { .. }))
            .count();
        let what = match starting {
            0 => "no apps to start".to_string(),
            1 => "1 module starting".to_string(),
            n => format!("{n} modules starting"),
        };
        log::info!("supervisor: Start normally: safe mode off, {what} (no hub restart)");
        self.run(cmds);
        // Activation facts set while safe mode held the modules (§4.6, v1.10).
        self.0.hub.act(|r| r.activation_due(None));
    }

    /// Whether the supervisor is in safe mode (nothing starts by itself).
    pub fn safe_mode(&self) -> bool {
        self.0.policy.lock().unwrap().safe_mode
    }

    /// Whether safe mode holds `id` back now ([`Policy::held`]): also asked before an app's
    /// `module.<id>.held` fact exists (one just added).
    pub fn held(&self, id: &str) -> bool {
        self.0.policy.lock().unwrap().held(id)
    }

    /// How an update of the running `id` waits ([`Policy::staged_update`]).
    pub fn staged_update(&self, id: &str) -> Option<Staged> {
        self.0.policy.lock().unwrap().staged_update(id)
    }

    /// A round of finding the module that breaks Hideout (§7.10, #1033): in safe mode only
    /// `on` starts; the modules out of it stop for the session (nothing saved changes). `None`
    /// ends the rounds: nothing runs until Start normally.
    pub fn set_round(&self, on: Option<BTreeSet<String>>) {
        let n = on.as_ref().map_or(0, BTreeSet::len);
        let noun = if n == 1 { "module" } else { "modules" };
        log::info!("supervisor: round: {n} {noun} on");
        self.feed(Ev::Round { on });
    }

    /// The modules Start normally would start (id, name): the search's candidates.
    pub fn startable(&self) -> Vec<(String, String)> {
        self.0.policy.lock().unwrap().startable()
    }

    /// Back to the version kept of `id` (the search's Go back), before Start normally.
    pub fn roll_back(&self, id: &str) {
        self.run(vec![Cmd::RollBack { id: id.into() }]);
    }

    /// The hub folder.
    pub fn home(&self) -> &Path {
        &self.0.home
    }

    /// The text of **Copy diagnostics** for a module (`crate::diagnostics`): ids, exit codes,
    /// crash times, the ladder steps tried, versions and the log tail; the profile folder and
    /// the user name redacted. `hub_version` is hideout.exe's.
    pub fn diagnostics(&self, id: &str, hub_version: &str) -> String {
        use crate::diagnostics::{log_tail, report, Input};
        let (now, wall) = (Instant::now(), SystemTime::now());
        let mut i = Input {
            module: id.into(),
            name: id.into(),
            hub_version: hub_version.into(),
            pid: self.pid(id),
            codes: foxglove_link::diag::report_lines(),
            ..Input::default()
        };
        {
            let p = self.0.policy.lock().unwrap();
            i.state = p.state(id).and_then(|s| s.id()).map(String::from);
            i.crashes_in_window = p.crashes(id, now);
            i.stops = p.stops(id);
            i.history = p
                .history(id)
                .into_iter()
                .map(|(at, what)| (wall - now.saturating_duration_since(at), what))
                .collect();
        }
        let fact = |k: &str| {
            self.0.hub.read(|r| {
                r.fact(&format!("module.{id}.{k}"))
                    .and_then(Value::as_str)
                    .map(String::from)
            })
        };
        i.recovery = fact("recovery");
        i.previous = fact("previous");
        // The kept version as it reads now: the lists may have changed since a withdrawal.
        let mut kept = None;
        if let Ok(reg) = Registry::open_from_env(&self.0.home) {
            if self.0.withdrawals.lock().unwrap().contains_key(id) {
                kept = Some(reg.kept_previous(id));
            }
            i.version = reg.inventory.modules.get(id).map(|m| m.version.clone());
            i.catalog = catalog_line(&reg, id);
            if let Some(m) = reg.manifest(id) {
                i.name = m.name;
            }
        }
        i.log_tail = log_tail(&self.0.home.join("logs").join(format!("{id}.log")));
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let profile = profile.to_string_lossy().into_owned();
            i.hub_under_profile = under(&self.0.home.to_string_lossy(), &profile);
            i.redact.push((profile, "%USERPROFILE%".into()));
        }
        let name = user();
        if name.len() >= 3 {
            i.redact.push((name, "<user>".into()));
        } else if !name.is_empty() {
            // Short names only inside paths and pipe names, never as ordinary words.
            i.redact_words.push(crate::diagnostics::Word {
                from: name,
                to: "<user>".into(),
                in_paths: true,
            });
        }
        if let Some(pc) = std::env::var_os("COMPUTERNAME").filter(|c| !c.is_empty()) {
            i.redact_words.push(crate::diagnostics::Word {
                from: pc.to_string_lossy().into_owned(),
                to: "<computer>".into(),
                in_paths: false,
            });
        }
        i.windows = win::windows_version();
        if let Some(w) = self.0.withdrawals.lock().unwrap().get(id) {
            i.withdrawn = withdrawn_lines(w, kept);
        }
        report(&i)
    }

    /// One event into the policy; carries out what it returns.
    pub fn feed(&self, ev: Ev) {
        let cmds = self.0.policy.lock().unwrap().handle(ev, Instant::now());
        self.run(cmds);
        self.0.lab.stepped();
    }

    /// [`Self::feed`] for a choice made under `choosing`: the policy takes it under the lock,
    /// and what follows runs after.
    fn feed_choice(&self, ev: Ev, choosing: MutexGuard<'_, ()>) {
        let cmds = self.0.policy.lock().unwrap().handle(ev, Instant::now());
        drop(choosing);
        self.run(cmds);
        self.0.lab.stepped();
    }

    fn run(&self, cmds: Vec<Cmd>) {
        self.prune_prepared();
        for c in cmds {
            match c {
                Cmd::Launch { id } => {
                    if self.0.host.ending.load(Ordering::SeqCst) {
                        // Windows is ending the session (#1746): nothing starts again.
                        log::info!("supervisor: {id}: not started: the session is ending");
                        continue;
                    }
                    let _launching = Launching::new(self, &id);
                    // The pin taken before the stop is out of the map before anything can refuse
                    // this launch, and it is dropped (the file unlocked) on every path out.
                    let prepared = self.take_prepared(&id);
                    // The shallow verify refuses a revoked version (§12.5): it reads
                    // Withdrawn, not Couldn't start.
                    if let Some((reg, r)) = Registry::open_from_env(&self.0.home)
                        .ok()
                        .and_then(|reg| reg.revocation_of(&id).map(|r| (reg, r)))
                    {
                        self.withdraw(&reg, &id, r);
                        continue;
                    }
                    // An Off chosen since the command was made: nothing starts (#1553).
                    if self.off_holds_launch(&id) {
                        continue;
                    }
                    // Read now, so a later stop offers only what can be gone back to (§7.8).
                    if let Ok(reg) = Registry::open_from_env(&self.0.home) {
                        self.feed_kept(&reg, &id);
                    }
                    let launched = self.launch(&id, prepared);
                    self.host_after_launch(&id, launched.is_ok());
                    match launched {
                        Ok(()) => {}
                        Err(r) if r == NEEDS_HUB => {
                            log::warn!("supervisor: {id} not started: needs a newer hub");
                            self.feed(Ev::NeedsHub { id });
                        }
                        Err(r) if r == NOT_LISTED => {
                            log::warn!(
                                "supervisor: {id} not started: its source no longer lists its \
                                 version"
                            );
                            self.feed(Ev::LaunchFailed {
                                id,
                                reason: words::NOT_LISTED.into(),
                            });
                        }
                        Err(r) if r == NOT_CHECKED => {
                            log::warn!(
                                "supervisor: {id} not started: its source's list isn't loaded"
                            );
                            self.feed(Ev::LaunchFailed {
                                id,
                                reason: words::NOT_CHECKED.into(),
                            });
                        }
                        Err(r) if r == NEEDS_OK => {
                            log::warn!("supervisor: {id} not started: waits for the user's OK");
                            self.feed(Ev::NeedsOk { id });
                        }
                        Err(r) if r == UNREADABLE => {
                            log::warn!(
                                "supervisor: {id} not started: its app file could not be read; \
                                 the user's OK is kept"
                            );
                            self.feed(Ev::LaunchFailed {
                                id,
                                reason: words::CANT_READ_APP_FILE.into(),
                            });
                        }
                        Err(r) if r.starts_with(NO_SANDBOX) => {
                            log::warn!("supervisor: {id} not started: {r}");
                            self.feed(Ev::LaunchFailed {
                                id,
                                reason: words::NO_SANDBOX.into(),
                            });
                        }
                        Err(r) if r.starts_with(NOT_INSTALLED) => {
                            log::warn!("supervisor: {id} not started: {r}");
                            self.feed(Ev::NotInstalled {
                                id,
                                path: r[NOT_INSTALLED.len()..].to_string(),
                            });
                        }
                        Err(reason) => {
                            log::warn!("supervisor: {id} not started: {reason}");
                            self.feed(Ev::LaunchFailed {
                                id,
                                reason: words::DIDNT_START.into(),
                            });
                        }
                    }
                }
                Cmd::Drain { id, force } => {
                    let reason = if force { "force" } else { "update" };
                    self.call(
                        &id,
                        "module.drain",
                        serde_json::json!({ "reason": reason }),
                        true,
                    );
                }
                Cmd::Exit { id } => self.call(&id, "module.exit", serde_json::json!({}), false),
                Cmd::Kill { id } => self.end_all(&id),
                Cmd::KillInstance { id, instance } => self.end_instance(&id, instance),
                Cmd::Applied { id, how } => {
                    let waiting = self.0.applying.lock().unwrap().remove(&id);
                    for tx in waiting.unwrap_or_default() {
                        match how {
                            // Answered where the turn-off was fed.
                            Applied::NotRunning => {}
                            Applied::Restarted => drop(tx.send(true)),
                            Applied::Stopped => drop(tx.send(false)),
                        }
                    }
                }
                // The policy has no clock: a `rebuilt` true becomes the local time of day. So
                // does a `restarted` (#1451), `relaunched` (#1534) or `hand_restarted` (the
                // user's Restart) true, which stays `true`
                // when the time is not known: the row then names no time.
                Cmd::Publish { key, value } => {
                    let value = if value != Value::Bool(true) {
                        value
                    } else if key.ends_with(".rebuilt") {
                        Value::String(local_clock())
                    } else if key.ends_with(".restarted")
                        || key.ends_with(".relaunched")
                        || key.ends_with(".hand_restarted")
                    {
                        Some(local_clock())
                            .filter(|t| !t.is_empty())
                            .map_or(value, Value::String)
                    } else {
                        value
                    };
                    self.0.hub.act(|r| r.publish(&key, value))
                }
                Cmd::Notify {
                    id,
                    title,
                    body,
                    actions,
                } => {
                    log::info!("supervisor: notify {id}: {title} / {body}");
                    match self.0.notifier.lock().unwrap().as_mut() {
                        Some(n) => n(&id, &title, &body, &actions),
                        None => {
                            let mut early = self.0.early.lock().unwrap();
                            if early.len() < EARLY_NOTES {
                                early.push((id, title, body, actions));
                            }
                        }
                    }
                }
                Cmd::ResetSettings { id } => self.reset_settings(&id),
                Cmd::CheckUpdates { id } => self.run_check(&id),
                Cmd::CheckEarlier { id } => self.check_earlier(&id),
                Cmd::RememberNotified { id, version } => {
                    let mut set = load_notified(&self.0.home);
                    set.insert(format!("{id}@{version}"));
                    if let Err(e) = save_notified(&self.0.home, &set) {
                        log::warn!("supervisor: run\\withdrawn-notified.json not written: {e}");
                    }
                }
                Cmd::RollBack { id } => {
                    let done = Registry::open_from_env(&self.0.home)
                        .map_err(|e| format!("{e:?}"))
                        .and_then(|mut r| r.roll_back(&id).map_err(|e| format!("{e:?}")));
                    let ok = done.is_ok();
                    match done {
                        Ok(v) => log::info!("supervisor: {id} went back to {v}"),
                        Err(e) => {
                            // Read again: the card says when a version is no longer listed.
                            let reg = Registry::open_from_env(&self.0.home).ok();
                            match reg.as_ref().and_then(|r| r.kept_previous(&id)) {
                                Some(Kept::Unlisted(prev)) => log::warn!(
                                    "supervisor: {id} rollback refused: its source no longer \
                                     lists {prev}"
                                ),
                                Some(Kept::Unchecked(_)) => log::warn!(
                                    "supervisor: {id} rollback refused: its source's list isn't \
                                     loaded"
                                ),
                                _ => log::warn!("supervisor: {id} rollback failed: {e}"),
                            }
                            if let Some(reg) = &reg {
                                self.feed_kept(reg, &id);
                            }
                        }
                    }
                    self.feed(Ev::RolledBack { id, ok });
                }
            }
        }
        self.host_sweep();
        let _ = self.0.nudge.lock().unwrap().send(());
    }

    /// The settings folder becomes `settings.bad-<time>` (§7.8); the hub never reads it.
    fn reset_settings(&self, id: &str) {
        let Ok(reg) = Registry::open_from_env(&self.0.home) else {
            return;
        };
        let Some(m) = reg.inventory.modules.get(id) else {
            return;
        };
        let dir = reg.module_dir(id, &m.version);
        let from = dir.join("settings");
        if from.exists() {
            let to = dir.join(format!("settings.bad-{}", unix_ms() / 1000));
            if let Err(e) = std::fs::rename(&from, &to) {
                log::warn!("supervisor: {id}: settings not renamed: {e}");
            }
        }
    }

    /// The file check, then the exe in a new Job Object with the launch token (§7.5).
    /// A recorded keyboard grant (#1155-B) that no longer matches the program about to start is
    /// voided: never reset, never revived by putting the old file back. The router then closes
    /// the areas at once.
    fn check_keyboard(&self, id: &str, canon: &str, sha256: &str) {
        // Noted before the read: a keyboard Allow after this count is newer than what is read
        // below, so the router keeps it (#1575).
        let allow_seq = self.0.hub.read(|r| r.allow_seq());
        let Ok(mut reg) = Registry::open_from_env(&self.0.home) else {
            return;
        };
        let Some(g) = reg
            .inventory
            .modules
            .get(id)
            .and_then(|m| m.keyboard.clone())
        else {
            return;
        };
        if g.state != hideout_registry::keyboard::GrantState::On || g.allows(canon, sha256) {
            // The file may hold a kept build's moved record the router doesn't know yet (#1267).
            // A dev-folder move whose chain no longer holds is voided on disk first, so the
            // file never says `on` for a build the router refuses.
            let voided = reg.void_unchained_dev_keyboards(&crate::now_utc());
            let moves = reg.attested_keyboard_moves();
            if !moves.is_empty() || !voided.is_empty() {
                let grants = keyboard_grants(&reg).into_iter().collect();
                self.0.hub.act(|r| {
                    let mut out = r.adopt_keyboard_moves(&moves);
                    out.extend(r.narrow_keyboard_grants_read_at(&grants, allow_seq));
                    out
                });
            }
            return;
        }
        let reason = if hideout_registry::keyboard::same_path(&g.path, canon) {
            hideout_registry::keyboard::VoidReason::Changed
        } else {
            hideout_registry::keyboard::VoidReason::Moved
        };
        match reg.void_keyboard(id, reason, &crate::now_utc()) {
            Ok(()) => {
                log::warn!("supervisor: {id}: the program changed; its keyboard grant is void");
                let grants = keyboard_grants(&reg).into_iter().collect();
                self.0
                    .hub
                    .act(|r| r.narrow_keyboard_grants_read_at(&grants, allow_seq));
            }
            Err(e) => {
                // The file could not be written (inventory.lock busy): the router drops the
                // grant in memory all the same, so the launch never runs on a stale `on`.
                log::warn!("supervisor: {id}: grant not voided on disk: {e:?}; dropped in memory");
                self.0
                    .hub
                    .act(|r| r.drop_keyboard_grant_read_at(id, allow_seq));
            }
        }
    }

    /// Gives the router what the installed copy's own catalog entry says now, for `only` one
    /// app or for every installed one: before each start, once its check passed, and after
    /// each accepted source list (#1640).
    fn follow_catalog(&self, only: Option<&str>) {
        let _one = self
            .0
            .catalog_view
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let reg = match Registry::open_from_env(&self.0.home) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("supervisor: registry not read for the apps' catalog entries ({e:?})");
                return;
            }
        };
        let entries: Vec<ModuleEntry> = reg
            .inventory
            .modules
            .keys()
            .filter(|id| only.is_none_or(|o| o == id.as_str()))
            .filter_map(|id| ModuleEntry::from_registry(&reg, id))
            .collect();
        self.0
            .hub
            .act(|r| entries.iter().flat_map(|e| r.set_catalog(e)).collect());
    }

    /// Narrows the router's in-memory grants to what the file holds, for every module, and in
    /// the same step tells it what each app asks for (#1534): a start is never judged by an
    /// older list than the file's.
    fn narrow_router_to(&self, reg: &Registry, allow_seq: u64, asked_seq: u64) {
        let files: HashMap<String, Vec<String>> = reg
            .inventory
            .modules
            .iter()
            .map(|(k, m)| (k.clone(), m.granted.clone()))
            .collect();
        let asked = hideout_router::Asked::read(reg);
        launch_hook("asked-read");
        self.0.hub.act(|r| {
            r.set_asked(asked, asked_seq);
            r.narrow_module_grants_read_at(&files, allow_seq)
        });
    }

    /// Starts `id`. A pinned check that finds new bytes under a follow-folder grant (they landed
    /// after the first keep step) runs the keep step and the check once more, on the new bytes.
    fn launch(&self, id: &str, prepared: Option<Prepared>) -> Result<(), String> {
        match self.launch_once(id, prepared) {
            Err(e) if e == RETRY_KEPT => self.launch_once_final(id),
            other => other,
        }
    }

    fn launch_once_final(&self, id: &str) -> Result<(), String> {
        self.launch_checked(id, None, false)
    }

    fn launch_once(&self, id: &str, prepared: Option<Prepared>) -> Result<(), String> {
        self.launch_checked(id, prepared, true)
    }

    fn launch_checked(
        &self,
        id: &str,
        prepared: Option<Prepared>,
        may_retry: bool,
    ) -> Result<(), String> {
        // The policy starts nothing beside an earlier copy (#1534), and such a copy's record is
        // never written over.
        let left = self
            .0
            .records
            .lock()
            .unwrap()
            .modules
            .get(id)
            .is_some_and(|r| r.earlier.is_some());
        if left {
            return Err("an earlier copy is on record".into());
        }
        // A new build a follow-folder grant keeps is recorded (history, keyboard record) before
        // the check; any other change is left to the check, which refuses it.
        //
        // The same step counts this start for an app whose OK is for one run (#1452). Only a
        // count that was read and written down makes this the start that OK is for: when the
        // registry can't be opened or the step fails, `counted` stays false and the check below
        // refuses such an app (it asks again), so one OK never covers a second start.
        let mut counted = false;
        match Registry::open_from_env(&self.0.home) {
            Ok(mut r) => {
                launch_hook("before-count");
                match r.keep_followed(id, &crate::now_utc()) {
                    Ok(true) => log::info!("supervisor: {id}: new build kept by the folder grant"),
                    Ok(false) => {}
                    Err(e) => {
                        log::warn!("supervisor: {id}: the start could not be recorded: {e:?}")
                    }
                }
                counted = r.start_counted(id);
            }
            Err(e) => log::warn!("supervisor: {id}: the registry can't be read: {e:?}"),
        }
        // Noted before the read: a newer asked list the router takes meanwhile is only added
        // to, and what a later Allow gave is not narrowed away.
        let (allow_seq, asked_seq) = self.0.hub.read(|r| (r.allow_seq(), r.asked_seq()));
        let reg = Registry::open_from_env(&self.0.home).map_err(|e| format!("{e:?}"))?;
        // What the router holds in memory follows the file after the keep step: items the step
        // moved to waiting must not stay live in the router (#1465).
        self.narrow_router_to(&reg, allow_seq, asked_seq);
        let l = reg.pre_launch(id).map_err(|e| match e.id() {
            Some(NEEDS_HUB) => NEEDS_HUB.to_string(),
            // The file is there but this read failed: refused, and not a wait for the OK (the
            // OK was not withdrawn).
            Some("trust.mismatch") if reg.app_file_unreadable(id) => UNREADABLE.to_string(),
            // Only a refusal because the app file is new or moved since the user allowed it
            // waits for the OK; every other refusal keeps its own wording.
            Some("trust.mismatch")
                if reg.binding_void(id).is_some()
                    && reg
                        .inventory
                        .modules
                        .get(id)
                        .is_some_and(|m| m.source == hideout_registry::inventory::ADOPTED) =>
            {
                NEEDS_OK.to_string()
            }
            Some(NOT_LISTED) if reg.list_not_loaded(id) => NOT_CHECKED.to_string(),
            Some(NOT_LISTED) => NOT_LISTED.to_string(),
            _ => format!("{e:?}"),
        })?;
        // The copy passed its check: the router holds what its own entry lists, whatever it
        // held before (a list not usable at the hub's start, or the copy gone back from).
        self.follow_catalog(Some(id));
        let run = l.run.clone().ok_or("no run in the manifest")?;
        let exe = program_of(&l.dir, &run[0]);
        // An adopted module (absolute run[0]) runs from its own install folder, not the hub's
        // record folder, so its relative paths resolve as they do outside the hub (#1115).
        let cwd = match exe.parent() {
            Some(d) if PathBuf::from(&run[0]).is_absolute() => d.to_path_buf(),
            _ => l.dir.clone(),
        };
        // The program isn't there (an adopted install that was moved or uninstalled): one plain
        // line naming where it was registered from, not a generic failure.
        if !exe.exists() {
            return Err(format!("{NOT_INSTALLED}{}", exe.display()));
        }
        // The program is pinned (write-locked) and hashed through that one handle, which stays
        // open until the instance is gone (#1155-B).
        launch_hook("before-pin");
        // Rename sharing only for an app enrolled in a listed dev folder, decided now from the
        // registry; anything else (installed, signed, adopted outside a dev folder) is strict.
        let dev = rebuild_gate(&reg, id, None, "").is_ok();
        let pin = match prepared
            .filter(|p| prepared_usable(p, &exe, Instant::now()))
            .filter(|p| dev || !p.pin.renamable())
        {
            // The build checked before the stop (R3); the checks below still run on it.
            Some(p) => p.pin,
            None if dev => Arc::new(
                crate::pin::Pin::open_dev(&exe).map_err(|e| format!("{}: {e}", exe.display()))?,
            ),
            None => Arc::new(
                crate::pin::Pin::open(&exe).map_err(|e| format!("{}: {e}", exe.display()))?,
            ),
        };
        let sha256 = pin.sha256.clone();
        // The binding is checked against the pinned bytes, not the earlier by-name read: a file
        // swapped between `pre_launch` and the pin no longer matches and is not started (S7, F4).
        // It is checked with the arguments this launch passes to the process (`run[1..]` below).
        if let Some(why) = reg.binding_void_launch(id, &pin.path, &sha256, &run[1..], counted) {
            if may_retry
                && why == hideout_registry::keyboard::VoidReason::Changed
                && reg
                    .inventory
                    .modules
                    .get(id)
                    .and_then(|m| m.bound.as_ref())
                    .is_some_and(|b| b.follow.is_some() || b.keyed.is_some())
            {
                // The pin is dropped on return; the caller runs the keep step again.
                return Err(RETRY_KEPT.to_string());
            }
            log::warn!("supervisor: {id}: the program changed before it started ({why:?})");
            return Err(NEEDS_OK.to_string());
        }
        if let Some(why) = reg.pinned_files_void(id, &pin.path, &sha256) {
            log::warn!("supervisor: {id}: the program is not the checked file: {why}");
            return Err(format!("{}: {why}", pin.path));
        }
        self.check_keyboard(id, &pin.path, &sha256);
        launch_hook("pinned");
        // The process is spawned BY NAME from the pinned handle's own canonical path, so a
        // junction or link retargeted after the pin cannot run other bytes (S7). A dev-folder
        // pin allows a rename, so its name is held still by a second strict handle (the same
        // file id, or the launch is refused) until the process is running: nothing can be put
        // at the name between the hash and the start. A strict pin needs no lock.
        let _name_lock = pin.lock_name().map_err(|e| {
            log::warn!("supervisor: {id}: the program changed before it started ({e})");
            format!("{}: {e}", pin.path)
        })?;
        let exe = PathBuf::from(&pin.path);
        let instance = self.0.next_instance.fetch_add(1, Ordering::Relaxed);
        let caps = self.caps_of(Some(&reg), id);
        let job = Arc::new(
            Job::create_free(&self.job_user(), id, instance, |name| {
                Job::create(name, caps)
            })
            .map_err(|e| format!("job: {e}"))?,
        );
        // The module's data root (contract §7.5, v1.48): made before the start, for the current
        // user only, and handed in `HIDEOUT_DATA_ROOT` to a module that talks to the hub (not to
        // the legacy stdio bridge). A root that can't be made or isn't a plain path is not
        // handed: the module reads it as absent, as on an older hub, and starts all the same.
        let data_root = if l.stdio {
            None
        } else {
            reg.ensure_app_data_dir(id)
                .map_err(|e| log::warn!("supervisor: {id}: no data root: {e}"))
                .ok()
        };
        // An AppContainer when the hub's setting asks for one (§7.7), planned from what the
        // user GRANTED: a granted `net` or `files` runs outside (its permission line said so);
        // everything else, stdio modules included (#1092), is contained; a plan that can't be
        // made or a container that can't be set up fails the launch. A module never runs
        // uncontained without a word.
        let container = if reg.hub.appcontainer() {
            self.container_for(id, &l.dir, &l.granted, l.stdio, data_root.as_deref())?
        } else {
            None
        };
        // `pre_launch` refused a revoked version, so a revocation of another one doesn't reach
        // the new process.
        self.0.hub.act(|r| {
            r.revocation_ends_at_start(id, &l.version);
            Vec::new()
        });
        let mut token = String::new();
        let child = if let (Some(c), true) = (&container, l.stdio) {
            // The bridge (§8.2) in its container (#1092): stdin and stdout are anonymous pipes
            // the hub made, given in the handle list, attached before it runs.
            let env = [("HIDEOUT_INSTANCE", instance.to_string())];
            let (s, to_child, from_child) = c
                .spawn_stdio(&job, &exe, &run[1..], &cwd, &env, self.piped_log(id))
                .map_err(|e| format!("AppContainer start: {e}"))?;
            self.0.hub.attach_in(
                hideout_router::Origin::Bridged(id.into()),
                Some(s.pid),
                Some(&c.sid_string),
                from_child,
                to_child,
            );
            let (p, _) = s.resume().map_err(|e| format!("AppContainer start: {e}"))?;
            Child::Contained(p)
        } else if let Some(c) = &container {
            self.0.hub.act(|r| {
                token = r.issue_token(id);
                Vec::new()
            });
            let mut env = vec![
                ("HIDEOUT_PIPE", self.0.hub.router_pipe()),
                ("HIDEOUT_TOKEN", token.clone()),
                ("HIDEOUT_INSTANCE", instance.to_string()),
                ("HIDEOUT_HUB_PID", std::process::id().to_string()),
            ];
            if let Some(root) = &data_root {
                env.push((DATA_ROOT_VAR, root.display().to_string()));
            }
            let (p, _) = c
                .spawn(&job, &exe, &run[1..], &cwd, &env, self.log_file(id))
                .and_then(|s| s.resume())
                .map_err(|e| format!("AppContainer start: {e}"))?;
            Child::Contained(p)
        } else if l.stdio {
            let mut cmd = Command::new(&exe);
            cmd.args(&run[1..])
                .current_dir(&cwd)
                .stderr(or_null(self.piped_log(id)));
            // The legacy bridge (§8.2): stdin and stdout are the router connection.
            cmd.env("HIDEOUT_INSTANCE", instance.to_string());
            set_data_root(&mut cmd, None);
            let hub = self.0.hub.clone();
            Child::Plain(
                job.spawn_with(cmd, |c| hub.spawn_stdio(id, c))
                    .map_err(|e| format!("{e}"))?,
            )
        } else {
            self.0.hub.act(|r| {
                token = r.issue_token(id);
                Vec::new()
            });
            let mut cmd = Command::new(&exe);
            cmd.args(&run[1..])
                .current_dir(&cwd)
                .stderr(or_null(self.log_file(id)));
            cmd.env("HIDEOUT_PIPE", self.0.hub.router_pipe())
                .env("HIDEOUT_TOKEN", &token)
                .env("HIDEOUT_INSTANCE", instance.to_string())
                .env("HIDEOUT_HUB_PID", std::process::id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            set_data_root(&mut cmd, data_root.as_deref());
            Child::Plain(job.spawn(cmd).map_err(|e| format!("{e}"))?)
        };
        let pid = child.id();
        let started = child
            .started()
            .map_err(|e| log::warn!("supervisor: {id}: start time of pid {pid}: {e}"))
            .ok();
        let image = child
            .image()
            .map_err(|e| log::warn!("supervisor: {id}: program path of pid {pid}: {e}"))
            .ok();
        self.0
            .last_started
            .lock()
            .unwrap()
            .insert(id.into(), sha256.clone());
        self.0.expected.lock().unwrap().insert(
            id.into(),
            Expected {
                pid,
                exe: exe.clone(),
                sha256: sha256.clone(),
                canon: pin.path.clone(),
                pin: Some(pin.clone()),
            },
        );
        self.set_live(
            id,
            Live {
                instance,
                pid,
                job: Some(job.clone()),
                process: None,
            },
        );
        {
            // Both under one lock: a save between them would drop what was handed.
            let mut records = self.0.records.lock().unwrap();
            records.handed.insert(job.name.clone(), job.handed());
            records.modules.insert(
                id.into(),
                Record {
                    instance,
                    pid,
                    started,
                    token,
                    exe,
                    sha256,
                    job: job.name.clone(),
                    image,
                    earlier: None,
                    version: Some(l.version.clone()),
                },
            );
        }
        self.save_records();
        log::info!(
            "supervisor: started {id} {} (pid {pid}){}",
            l.version,
            container.as_ref().map_or(String::new(), |c| format!(
                " in AppContainer {}",
                c.sid_string
            ))
        );
        self.feed(Ev::Started {
            id: id.into(),
            instance,
        });
        let me = Arc::downgrade(&self.0);
        let id = id.to_string();
        let mut child = child;
        std::thread::Builder::new()
            .name(format!("hideout-supervisor-{id}"))
            .spawn({
                let id = id.clone();
                move || {
                    let code = child.wait();
                    ended(me, &id, instance, code);
                }
            })
            .map_err(|e| format!("{e}"))?;
        // This start read what the app is allowed before it ran. Something turned off since
        // (#1451) that changes how it is contained: this instance is ended and the next start
        // applies it. An app is never left running as it was allowed before.
        if reg.hub.appcontainer() {
            let now = Registry::open_from_env(&self.0.home)
                .ok()
                .and_then(|r| r.inventory.modules.get(&id).map(|m| m.granted.clone()));
            let same = now.is_some_and(|now| {
                crate::contain::plan_for(&l.granted)
                    .same_containment(&crate::contain::plan_for(&now))
            });
            if !same {
                log::info!("supervisor: {id}: what it is allowed changed as it started");
                self.feed(Ev::Reapply {
                    id,
                    instance: Some(instance),
                });
            }
        }
        Ok(())
    }

    /// Module `id`'s Job Object caps (§7.7): its manifest's `[limits]` against the hub's
    /// default. A memory ask up to [`Caps::MEMORY_ASK_MAX`] is honoured; a larger or malformed
    /// one is refused and the default kept; CPU over the default is clamped. Each is logged once
    /// per launch.
    fn caps_of(&self, reg: Option<&Registry>, id: &str) -> Caps {
        let limits = reg.and_then(|r| r.manifest(id)).and_then(|m| m.limits);
        let default = self.0.caps;
        let caps = Caps::for_module(limits.as_ref(), default);
        if let Some(l) = limits {
            match MemoryAsk::of(l.memory_mb, default.memory) {
                MemoryAsk::TooLarge(mb) => log::warn!(
                    "supervisor: {id}: [limits] memory_mb = {mb} is over the most an app may ask \
                     ({} MiB); refused, the default {} MiB holds",
                    Caps::MEMORY_ASK_MAX >> 20,
                    default.memory >> 20
                ),
                MemoryAsk::Malformed(mb) => log::warn!(
                    "supervisor: {id}: [limits] memory_mb = {mb} is not a size an app can run \
                     in; refused, the default {} MiB holds",
                    default.memory >> 20
                ),
                MemoryAsk::Honoured(b) if b > default.memory => log::info!(
                    "supervisor: {id}: [limits] asks {} MiB, over the default {} MiB; honoured",
                    b >> 20,
                    default.memory >> 20
                ),
                _ => {}
            }
            if l.cpu_percent
                .is_some_and(|c| c.saturating_mul(100) > default.cpu_rate)
            {
                log::info!(
                    "supervisor: {id}: [limits] cpu_percent over the hub's maximum; clamped to {} %",
                    caps.cpu_rate / 100
                );
            }
        }
        caps
    }

    /// Takes back a module the last hub started (§7.9), positively identified by the caller
    /// ([`instances::identify`]): its program is still the recorded one, byte for byte; then its
    /// own Job Object ([`Supervisor::own_job`]), which holds everything it started (#1516), or
    /// else a fresh one nested in it, or none if Windows refuses; and its original token for the
    /// reconnect. An error leaves nothing of it taken back.
    fn adopt(&self, id: &str, rec: &Record, p: Arc<Process>) -> Result<(), String> {
        let image = p
            .image()
            .map_err(|e| format!("pid {}: image unknown ({e})", rec.pid))?;
        if !same_path(&image, &rec.exe) {
            return Err(format!("pid {} runs {}", rec.pid, image.display()));
        }
        match sha256_file(&image) {
            Ok(h) if h == rec.sha256 => {}
            Ok(_) => return Err(format!("exe hash of {} changed", image.display())),
            Err(e) => return Err(format!("hash of {}: {e}", image.display())),
        }
        let reg = Registry::open_from_env(&self.0.home).ok();
        let caps = self.caps_of(reg.as_ref(), id);
        let job = match self.own_job(id, rec, &p) {
            Some(j) => {
                if let Err(e) = j.set_caps(caps) {
                    log::warn!("supervisor: {id}: caps not set again on its job: {e}");
                }
                // Handed again to what runs in it: the next hub opens it only while one of
                // them holds it.
                j.keep_members();
                Some(Arc::new(j))
            }
            None => {
                log::warn!(
                    "supervisor: {id} (pid {}): its job can't be opened; what it started before \
                     this hub can't be identified, and a stop won't end it",
                    rec.pid
                );
                // A name of its own: the old one may still be held.
                let n = self.0.next_instance.fetch_add(1, Ordering::Relaxed);
                let nested = Job::create_free(&self.job_user(), id, n, |name| {
                    Job::create_nested(name, caps)
                })
                .and_then(|j| j.assign(&p).map(|()| j));
                match nested {
                    Ok(j) => {
                        // Handed to it, so that the next hub opens this one.
                        j.keep_members();
                        Some(Arc::new(j))
                    }
                    Err(e) => {
                        log::warn!(
                            "supervisor: {id} (pid {}) taken back without a Job Object ({e}); its first job's caps still hold",
                            rec.pid
                        );
                        None
                    }
                }
            }
        };
        // A contained survivor keeps its AppContainer: this hub's pipe lets its SID in before
        // it reconnects (§7.7, §7.9).
        let mut let_in = None;
        match crate::sandbox::container_sid(&p) {
            // Its own profile's container only: a survivor in any other container isn't
            // let in (its token can't be spoofed, but its record could be another's).
            Ok(Some(sid)) if crate::sandbox::profile_sid(id).as_deref() != Some(sid.as_str()) => {
                return Err(format!(
                    "pid {} runs in another AppContainer ({sid})",
                    rec.pid
                ));
            }
            Ok(Some(sid)) => {
                self.0
                    .hub
                    .allow_pipe_client(&sid)
                    .map_err(|e| format!("router pipe for its AppContainer: {e}"))?;
                let_in = Some(sid);
            }
            Ok(None) => {}
            Err(e) => log::warn!(
                "supervisor: {id}: AppContainer of pid {} unknown: {e}",
                rec.pid
            ),
        }
        let mut rec = rec.clone();
        rec.job = job.as_ref().map(|j| j.name.clone()).unwrap_or_default();
        let_back_in(&self.0.hub, reg.as_ref(), &self.0.home, id, &rec);
        self.0
            .last_started
            .lock()
            .unwrap()
            .insert(id.into(), rec.sha256.clone());
        self.0.expected.lock().unwrap().insert(
            id.into(),
            Expected {
                pid: rec.pid,
                exe: rec.exe.clone(),
                sha256: rec.sha256.clone(),
                // A taken-back instance has no verified identity: this hub did not launch it,
                // so it gets the keyboard grant at its next restart (#1155-B review L2).
                canon: String::new(),
                pin: crate::pin::Pin::open(&rec.exe)
                    .ok()
                    .filter(|p| p.sha256 == rec.sha256)
                    .map(Arc::new),
            },
        );
        let handed = job.as_ref().map(|j| (j.name.clone(), j.handed()));
        self.set_live(
            id,
            Live {
                instance: rec.instance,
                pid: rec.pid,
                job,
                process: Some(p.clone()),
            },
        );
        {
            let mut records = self.0.records.lock().unwrap();
            records.handed.extend(handed);
            records.modules.insert(id.into(), rec.clone());
        }
        let me = Arc::downgrade(&self.0);
        let (tid, instance) = (id.to_string(), rec.instance);
        let waits = std::thread::Builder::new()
            .name(format!("hideout-supervisor-{id}"))
            .spawn(move || {
                let code = p.wait().unwrap_or(1);
                ended(me, &tid, instance, code);
            });
        if let Err(e) = waits {
            // Nothing half taken back is left behind.
            self.0.live.lock().unwrap().remove(id);
            self.0.expected.lock().unwrap().remove(id);
            self.0.last_started.lock().unwrap().remove(id);
            if let Some(sid) = let_in {
                if let Err(e) = self.0.hub.disallow_pipe_client(&sid) {
                    log::warn!("supervisor: {id}: AppContainer not taken off the router pipe: {e}");
                }
            }
            return Err(e.to_string());
        }
        log::info!("supervisor: taking back {id} (pid {})", rec.pid);
        Ok(())
    }

    /// A stdio module's stderr: a pipe drained into its log, held to the cap while it runs
    /// (#1830, [`crate::stderr_cap`]). The log itself where no pipe or thread is to be had.
    fn piped_log(&self, id: &str) -> Option<std::fs::File> {
        let file = self.log_file(id)?;
        let path = self.0.home.join("logs").join(format!("{id}.log"));
        match crate::stderr_cap::start(path, crate::host::MODULE_LOG_CAP) {
            Ok((pipe, _)) => Some(pipe),
            Err(e) => {
                log::warn!("supervisor: {id}: log not capped while it runs: {e}");
                Some(file)
            }
        }
    }

    /// The module's log: stderr appended to `logs\<id>.log` (§7.7), rotated to `.log.1` at each
    /// start once it holds `MODULE_LOG_CAP` (#1830).
    fn log_file(&self, id: &str) -> Option<std::fs::File> {
        let dir = self.0.home.join("logs");
        let _ = std::fs::create_dir_all(&dir);
        crate::host::open_module_log(&dir.join(format!("{id}.log")), crate::host::MODULE_LOG_CAP)
    }

    /// Module `id`'s AppContainer (§7.7), set up: its version folder readable, `settings\`
    /// and `data\` writable, the router pipe open to it. `None` when its grants keep it outside
    /// (logged); an error starting with [`NO_SANDBOX`] when it may not run at all.
    fn container_for(
        &self,
        id: &str,
        dir: &Path,
        granted: &[String],
        stdio: bool,
        data_root: Option<&Path>,
    ) -> Result<Option<crate::sandbox::Container>, String> {
        use crate::contain::Plan;
        let caps = match crate::contain::plan_for(granted) {
            Plan::Contained(c) => c,
            Plan::Outside(why) => {
                log::info!("supervisor: {id} runs outside an AppContainer: {why}");
                return Ok(None);
            }
            Plan::Refused(why) => return Err(format!("{NO_SANDBOX}: {why}")),
        };
        let set_up = || -> std::io::Result<crate::sandbox::Container> {
            let c = crate::sandbox::Container::for_module(id, &caps)?;
            c.grant(dir, false)?;
            for sub in ["settings", hideout_registry::DATA_DIR] {
                let d = dir.join(sub);
                std::fs::create_dir_all(&d)?;
                c.grant(&d, true)?;
            }
            // The data root (v1.48) is the module's to write, like its `data\`.
            if let Some(root) = data_root {
                c.grant(root, true)?;
            }
            // A stdio module never opens the router pipe: it isn't let in, and the pipe keeps
            // its Medium label for it (#1092).
            if !stdio {
                self.0.hub.allow_pipe_client(&c.sid_string)?;
            }
            Ok(c)
        };
        set_up()
            .map(Some)
            .map_err(|e| format!("AppContainer for {id}: {e}"))
    }

    /// Writes `run\instances.json`, with the listed jobs' processes as they are now. The jobs
    /// are asked without `retired`, which the caller check needs (#1588).
    fn save_records(&self) {
        // Lock order: `saving`, then `retired`, then `records`.
        let _saving = self.0.saving.lock().unwrap();
        let listed: Vec<Arc<Job>> = {
            let retired = self.0.retired.lock().unwrap();
            let kept = retired.iter().filter(|(_, j)| alive(j));
            kept.map(|(_, j)| j.clone()).collect()
        };
        let looked: Vec<_> = listed.into_iter().map(|j| (j.keep_members(), j)).collect();
        let mut retired = self.0.retired.lock().unwrap();
        let mut records = self.0.records.lock().unwrap();
        let mut jobs = Vec::new();
        for (l, j) in retired.iter_mut().filter(|(_, j)| alive(j)) {
            // One listed since the look keeps what it was listed with; a save follows that.
            if let Some((now, _)) = looked.iter().find(|(_, k)| Arc::ptr_eq(k, j)) {
                write_members(&mut l.members, now.clone());
            }
            records.handed.insert(l.job.clone(), j.handed());
            jobs.push(l.clone());
        }
        records.jobs = jobs;
        drop(retired);
        records.prune_handed();
        if let Err(e) = records.save(&self.0.home) {
            log::warn!("supervisor: run\\instances.json not written: {e}");
        }
    }
}

/// Copy diagnostics' catalog line (#1049): the source a catalog module came from, with the
/// sequence and accepted time of the catalog stored for it. `None` for a sideload or lab module.
fn catalog_line(reg: &Registry, id: &str) -> Option<String> {
    let m = reg.inventory.modules.get(id)?;
    if m.source == hideout_registry::inventory::SIDELOAD
        || m.source == hideout_registry::inventory::LAB
    {
        return None;
    }
    Some(match reg.stored_catalog(&m.source) {
        Some(s) => format!(
            "source {}, sequence {}, accepted {}",
            m.source, s.sequence, s.accepted
        ),
        None => format!("source {}, no catalog accepted yet", m.source),
    })
}

/// Copy diagnostics' withdrawn lines (#1026): ids and the note as written, escaped. `kept`:
/// [`Registry::kept_previous`] read now, `None` when the registry couldn't be read.
fn withdrawn_lines(w: &Withdrawal, kept: Option<Option<Kept>>) -> Vec<(String, String)> {
    let at = |t: SystemTime| {
        t.duration_since(UNIX_EPOCH)
            .map(|d| format!("{} (unix s)", d.as_secs()))
            .unwrap_or_default()
    };
    let mut v = vec![
        ("state".into(), "revoked".into()),
        ("withdrawn version".into(), w.version.clone()),
        (
            "previous version".into(),
            match kept {
                None => "not read".into(),
                Some(None) => "none kept".into(),
                Some(Some(Kept::Usable(p))) => format!("{p} (not withdrawn; Go back offered)"),
                Some(Some(Kept::Unlisted(p))) => {
                    format!("{p} (not listed by its source; not offered)")
                }
                Some(Some(Kept::Unchecked(p))) => {
                    format!("{p} (its source's list isn't loaded; not offered)")
                }
                Some(Some(Kept::Unusable(p))) => {
                    format!("{p} (withdrawn or its folder is gone; not offered)")
                }
            },
        ),
        ("source".into(), w.source.clone()),
        ("revocation action".into(), "revoke".into()),
        (
            "publisher's reason".into(),
            if w.reason.is_empty() {
                "(none given)".into()
            } else {
                format!("\"{}\"", words::escape_note(&w.reason))
            },
        ),
        (
            "leases ended with \"revoked\"".into(),
            w.leases_ended.to_string(),
        ),
    ];
    if let Some(t) = w.at {
        v.push(("stopped at".into(), at(t)));
    }
    v.push((
        "last check for updates".into(),
        w.last_check
            .as_ref()
            .map_or("not yet".into(), |(t, o)| format!("{}: {o}", at(*t))),
    ));
    v
}

/// Same file as Windows names it: either slash, case folded, no verbatim prefix (#1178: a
/// `run[0]` written with forward slashes made the launch and owner check refuse).
fn same_path(a: &Path, b: &Path) -> bool {
    hideout_registry::keyboard::same_path(&a.to_string_lossy(), &b.to_string_lossy())
}

/// A started instance's process: a plain child, or one in an AppContainer.
enum Child {
    Plain(std::process::Child),
    Contained(Process),
}

impl Child {
    fn id(&self) -> u32 {
        match self {
            Child::Plain(c) => c.id(),
            Child::Contained(p) => p.pid(),
        }
    }

    fn started(&self) -> std::io::Result<u64> {
        match self {
            Child::Plain(c) => win::child_started(c),
            Child::Contained(p) => p.started(),
        }
    }

    /// Its program path at device level ([`Record::image`]).
    fn image(&self) -> std::io::Result<String> {
        match self {
            Child::Plain(c) => win::child_image(c),
            Child::Contained(p) => p.native_image(),
        }
    }

    /// Blocks until it ends; its exit code (1 when it can't be read).
    fn wait(&mut self) -> i64 {
        match self {
            Child::Plain(c) => c.wait().ok().and_then(|s| s.code()).map_or(1, |c| c as i64),
            Child::Contained(p) => p.wait().unwrap_or(1),
        }
    }
}

/// A launch under way, from its first check until it has an instance listed or has failed.
struct Launching<'a>(&'a Supervisor, String);

impl<'a> Launching<'a> {
    fn new(sup: &'a Supervisor, id: &str) -> Launching<'a> {
        sup.0.launching.lock().unwrap().push(id.into());
        Launching(sup, id.into())
    }
}

impl Drop for Launching<'_> {
    fn drop(&mut self) {
        {
            let mut launching = self.0 .0.launching.lock().unwrap();
            if let Some(at) = launching.iter().position(|l| *l == self.1) {
                launching.remove(at);
            }
        }
        // Not while unwinding: what waits is not run for a launch that panicked.
        if !std::thread::panicking() {
            self.0.exit_seen(&self.1);
        }
    }
}

/// A child's stderr: `log`, or nowhere without one.
fn or_null(log: Option<std::fs::File>) -> Stdio {
    log.map(Stdio::from).unwrap_or_else(Stdio::null)
}

/// An instance's process ended: forget it, then tell the policy.
fn ended(me: Weak<Inner>, id: &str, instance: u64, code: i64) {
    let Some(inner) = me.upgrade() else { return };
    let sup = Supervisor(inner);
    // A planned exit's job, if processes the module started still run in it (the update
    // installer's helper, #1159): the restart waits for them.
    let mut helper_job = None;
    {
        let mut live = sup.0.live.lock().unwrap();
        if live.get(id).is_some_and(|l| l.instance == instance) {
            if code == i64::from(crate::policy::PLANNED_EXIT_CODE) {
                helper_job = live
                    .get(id)
                    .and_then(|l| l.job.clone())
                    .filter(|j| j.active_processes().is_ok_and(|n| n > 0));
            }
            if let Some(gone) = live.remove(id) {
                if let Some(job) = gone.job {
                    // The instance has ended: what it left in its job ends with it (#1450),
                    // except a planned exit's helper, which the policy may hold the restart
                    // for (decided below, once the policy has seen the exit).
                    if helper_job.is_none() {
                        job.kill(1);
                    } else {
                        // One helper job per module: what an earlier ended instance still
                        // has running ends when a new helper job is kept.
                        sup.end_retired(id);
                    }
                    // Listed for the caller check for as long as anything in it still lives.
                    sup.retire(id, job);
                }
            }
            sup.0.expected.lock().unwrap().remove(id);
            sup.0.records.lock().unwrap().modules.remove(id);
        }
    }
    sup.save_records();
    log::info!("supervisor: {id} ended with {code}");
    let planned = code == i64::from(crate::policy::PLANNED_EXIT_CODE);
    if planned && helper_job.is_none() {
        keep_grant_across_update(&sup, id, instance);
    }
    sup.feed(Ev::Exited {
        id: id.into(),
        instance,
        code,
    });
    sup.exit_seen(id);
    if let Some(job) = helper_job {
        // Waits here, on the instance's own thread, only after a planned exit that left
        // something running; bounded by the policy's cap (which restarts anyway).
        sup.feed(Ev::HelperRunning {
            id: id.into(),
            instance,
        });
        // The helper runs on only while the policy holds this instance's restart for it. No
        // hold (the module was stopped, the exit counted as a crash, another start is already
        // due): the job is ended now.
        let held = sup.0.policy.lock().unwrap().helper_held(id, instance);
        if held {
            log::info!("supervisor: {id}: restart held for its installer helper");
        } else {
            log::info!("supervisor: {id}: no restart is held for what it left running; ended");
            job.kill(1);
        }
        // A stop during the hold ends the job through `Cmd::Kill`, which ends this wait too.
        // The job is listed with the module's ended instances' jobs for as long as it holds
        // anything.
        let give_up = Instant::now() + crate::policy::HELPER_WAIT_CAP;
        while Instant::now() < give_up && job.active_processes().is_ok_and(|n| n > 0) {
            std::thread::sleep(Duration::from_millis(100));
        }
        // What runs in it now may not be what ran when it was listed: written down anew, so a
        // restarted hub finds it (#1516).
        sup.retire(id, job.clone());
        sup.save_records();
        // The helper finished, or the wait gave up. Giving up ends nothing: an installer that
        // takes longer than the cap runs on, and its job stays listed as this module's, so a
        // later stop or Remove ends it (`end_all`, `finish_remove`).
        // The installer has finished (or the wait gave up): the new program file is in place
        // before the module starts again, so the grant is carried over first (#1179).
        if planned {
            keep_grant_across_update(&sup, id, instance);
        }
        sup.feed(Ev::HelperDone {
            id: id.into(),
            instance,
        });
    }
    // A Remove from Hideout asked while it ran: it has stopped, now it goes.
    let removing = sup.0.removing.lock().unwrap().remove(id);
    if let Some((asked, choice)) = removing {
        if !sup.0.live.lock().unwrap().contains_key(id) {
            let done = sup.finish_remove(id, asked, choice);
            if let Err(e) = &done {
                log::warn!("supervisor: {id}: not removed after it stopped: {e}");
            }
            sup.remove_done(id, done);
        }
    }
}

/// #1179: after the legacy Foxglove module's planned exit, the updater's signed hand-off (if
/// the app left one) lets the registry keep the module's permission grant for the new program.
/// Only that module: another module's planned exit never reads the app's hand-off.
fn keep_grant_across_update(sup: &Supervisor, id: &str, instance: u64) {
    if id != hideout_registry::keyboard::LEGACY_MODULE {
        return;
    }
    let (Some(dir), Some(key)) = (
        foxglove_update::handoff::default_dir(),
        crate::attest::update_key(),
    ) else {
        return;
    };
    // An instance id is the clock (ms) at its start: the hand-off must be newer than that
    // (less a little slack for clock steps).
    let started = std::time::UNIX_EPOCH + Duration::from_millis(instance.saturating_sub(5_000));
    let _ = crate::attest::attest_from_handoff(&sup.0.home, &dir, id, &key, Some(started));
}

/// Sleeps until the policy's next deadline, or until nudged after any change.
fn timer(me: Weak<Inner>, wake: Receiver<()>) {
    loop {
        let Some(inner) = me.upgrade() else { return };
        let deadline = [
            inner.policy.lock().unwrap().next_deadline(),
            next_expiry(&inner.prepared.lock().unwrap()),
        ]
        .into_iter()
        .flatten()
        .min();
        drop(inner);
        let got = match deadline {
            None => wake.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(d) => wake.recv_timeout(d.saturating_duration_since(Instant::now())),
        };
        match got {
            Ok(()) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                let Some(inner) = me.upgrade() else { return };
                let sup = Supervisor(inner);
                let cmds = sup.0.policy.lock().unwrap().tick(Instant::now());
                sup.run(cmds);
            }
        }
    }
}

/// The user's Allow for the list with code `list_code` (the dialog, or the control pipe's
/// handler after its caller check; nothing else calls this, #1178). Records the grant and
/// binding in `inventory.json`, then widens the router to what the file now says. Items that
/// can't be allowed come back as refused.
pub fn grant_listed_in(
    home: &Path,
    hub: &Hub,
    id: &str,
    list_code: &str,
    chosen: &[String],
    declined: &[String],
    by: &str,
) -> Result<hideout_registry::permission::Outcome, String> {
    // Neither the control pipe nor any other caller of this function can set a follow-folder
    // grant: `keep` is false here, and the registry refuses a follow from any `by` but the
    // dialog.
    grant_listed_inner(home, hub, id, list_code, chosen, declined, by, false, false)
}

/// A Deny against the shown list: `declined` is recorded as declined and nothing is granted
/// ([`Registry::deny_listed`]). Unlike an Allow with nothing chosen it is no OK for a run of an
/// app whose OK is for one run (#1452).
pub fn deny_listed_in(
    home: &Path,
    hub: &Hub,
    id: &str,
    list_code: &str,
    declined: &[String],
    by: &str,
) -> Result<hideout_registry::permission::Outcome, String> {
    grant_listed_inner(home, hub, id, list_code, &[], declined, by, false, true)
}

/// [`grant_listed_in`] for the hub's own dialog only (`by` is `dialog`): `keep` is the dialog's
/// "Keep my OK after updates in this folder", checked and confirmed. The Modules page's
/// confirm calls it with nothing chosen and nothing declined, so the grants stay as they are.
pub fn grant_listed_dialog_in(
    home: &Path,
    hub: &Hub,
    id: &str,
    list_code: &str,
    chosen: &[String],
    declined: &[String],
    keep: bool,
) -> Result<hideout_registry::permission::Outcome, String> {
    grant_listed_inner(
        home, hub, id, list_code, chosen, declined, "dialog", keep, false,
    )
}

/// Turn off "Keep my OK after updates in this folder": clears only the follow
/// ([`Registry::stop_keeping`]). Narrows, so it needs no list code and never asks.
pub fn stop_keeping_in(home: &Path, id: &str) -> Result<bool, String> {
    let mut reg = Registry::open_with(home, hideout_registry::DevFlags::from_env())
        .map_err(|e| format!("{e:?}"))?;
    let was = reg.stop_keeping(id).map_err(|e| format!("{e:?}"))?;
    log::info!("permissions: {id}: keeping the OK for the folder turned off by user");
    Ok(was)
}

/// "Turn on" of Keep my OK for new builds: the identity key for an app already allowed, against
/// the list whose code is `list_code` ([`Registry::keep_keyed`]). Widens nothing the user has
/// not allowed; the router's grants stay as they are.
pub fn keep_keyed_in(home: &Path, id: &str, list_code: &str) -> Result<bool, String> {
    let mut reg = Registry::open_with(home, hideout_registry::DevFlags::from_env())
        .map_err(|e| format!("{e:?}"))?;
    let now = hideout_registry::catalogs::now_utc();
    let on = reg
        .keep_keyed(id, list_code, &now, "dialog")
        .map_err(|e| e.id().map_or_else(|| format!("{e:?}"), String::from))?;
    log::info!("permissions: {id}: keeping the OK for new builds turned on by user");
    Ok(on)
}

/// Which permission list module `id` shows in the registry (its code, as the dialog gives it):
/// an Allow kept for a module the router hasn't learnt applies only to that list, so a module
/// removed and added again under the same id (another manifest or program) never inherits it.
fn grant_tag(reg: &Registry, id: &str) -> String {
    reg.permission_list(id)
        .map_or_else(|_| String::new(), |l| l.code().to_string())
}

#[allow(clippy::too_many_arguments)]
fn grant_listed_inner(
    home: &Path,
    hub: &Hub,
    id: &str,
    list_code: &str,
    chosen: &[String],
    declined: &[String],
    by: &str,
    follow: bool,
    deny: bool,
) -> Result<hideout_registry::permission::Outcome, String> {
    // Noted before the read: a newer asked list the router takes meanwhile is only added to.
    let asked_seq = hub.read(|r| r.asked_seq());
    let mut reg = Registry::open_with(home, hideout_registry::DevFlags::from_env())
        .map_err(|e| format!("{e:?}"))?;
    let now = hideout_registry::catalogs::now_utc();
    let out = if deny {
        reg.deny_listed(id, list_code, declined, &now, by)
    } else {
        reg.approve_listed(id, list_code, chosen, declined, &now, by, follow)
    };
    let out = out.map_err(|e| e.id().map_or_else(|| format!("{e:?}"), String::from))?;
    for (item, e) in &out.refused {
        log::warn!("supervisor: {id}: not granted: {item}: {e}");
    }
    log::info!(
        "permissions: {id}: allowed {}, declined {}, refused {} by {by}; bound {}",
        out.granted.len(),
        out.declined.len(),
        out.refused.len(),
        out.bound_path
    );
    // Widens only by what this Allow granted: the router's own holdings plus `out.granted`,
    // never the whole list read back from `inventory.json` (a file anyone running as the user
    // can write). Narrowing to the file happens elsewhere (`narrow_module_grants`).
    let new = out.granted.clone();
    // The list the user answered: what the router matches the module's entry against later.
    let tag = list_code.to_string();
    // First narrow the router to the file (what the keep step or a revoke left), so an item the
    // file no longer grants cannot ride along with this Allow.
    let file_grants: HashMap<String, Vec<String>> = reg
        .inventory
        .modules
        .iter()
        .map(|(k, m)| (k.clone(), m.granted.clone()))
        .collect();
    // What each app asks for comes from the same read (#1534).
    let asked = hideout_router::Asked::read(&reg);
    launch_hook("allow-read");
    hub.act(|r| {
        r.set_asked(asked, asked_seq);
        r.narrow_module_grants(&file_grants)
    });
    hub.act(|r| {
        // A running instance takes the wider grant only if it is this very program.
        r.bind_module_grants(id, &out.bound_path, &out.bound_sha256);
        let mut now = r.module_grants(id);
        now.extend(new);
        now.sort();
        now.dedup();
        r.set_module_grants_for(id, now, &tag)
    });
    Ok(out)
}

/// The supervisors of this process, by hub folder: a turn-off made without one in hand (the
/// Access page, the Apps page) still reaches the app that runs ([`revoke_items_in`]). A caller
/// that holds its supervisor uses [`Supervisor::revoke_items`] instead.
static SUPERVISORS: Mutex<Vec<(PathBuf, Weak<Inner>)>> = Mutex::new(Vec::new());

/// The supervisor last started on the hub folder `home`, if it still lives.
fn supervisor_of(home: &Path) -> Option<Supervisor> {
    SUPERVISORS
        .lock()
        .unwrap()
        .iter()
        .rev()
        .filter(|(h, _)| same_path(h, home))
        .find_map(|(_, w)| w.upgrade())
        .map(Supervisor)
}

/// What a turn-off left ([`revoke_items_in`]).
#[derive(Debug)]
pub struct TurnedOff {
    /// What is still allowed.
    pub left: Vec<String>,
    /// Of what was turned off, what the turn-off doesn't limit, and why (#1529).
    pub not_limited: Vec<(String, Open)>,
    /// What the turn-off means for the app that runs now.
    pub applies: Applies,
    /// Saved secrets were turned off while the app runs contained and nothing restarts it:
    /// it keeps what it already read until it stops (#1534). Never set for an app whose
    /// switch for them is marked as not limited.
    pub keeps_read: bool,
}

/// How a turn-off reaches the running app (#1451).
#[derive(Debug)]
pub enum Applies {
    /// The app is contained as before: nothing restarts.
    Unchanged,
    /// The app's containment changes and nothing of it runs: its next start applies it.
    NotRunning,
    /// The app's containment changes and it ran: it was ended and is started again. The
    /// receiver answers once: `true` when the new instance runs, `false` (or a closed channel)
    /// when it could not be started and is stopped.
    Restarting(Receiver<bool>),
    /// The app's containment changes and no supervisor was found to say whether it runs: it
    /// may still run as it was allowed before, and the caller must not say otherwise.
    Unreached,
}

/// How long the control pipe waits for a restart's outcome ([`Applies::pipe_line`]). The policy
/// answers well within it (an end not reported in [`crate::policy::EXIT_AFTER_PIPE`] counts as
/// stopped); this bounds the wait whatever else happens.
pub const APPLY_WAIT: Duration = Duration::from_secs(15);

/// A turn-off that could not be recorded.
#[derive(Debug)]
pub struct NotTurnedOff {
    /// The registry's error.
    pub why: String,
    /// The running app was stopped, so it doesn't keep running as it was allowed before.
    pub stopped: bool,
    /// The named items that weren't allowed. When there are any, the request was refused and
    /// nothing changed (#1586).
    pub not_allowed: Vec<String>,
    /// [`TurnedOff::keeps_read`] for a turn-off that holds only until Hideout restarts. Never
    /// set when the app was stopped.
    pub keeps_read: bool,
}

impl std::fmt::Display for NotTurnedOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl Applies {
    /// Whether a restart was started.
    pub fn restarts(&self) -> bool {
        matches!(self, Applies::Restarting(_))
    }

    /// Whether nothing could tell if the app runs.
    pub fn unreached(&self) -> bool {
        matches!(self, Applies::Unreached)
    }

    /// The control pipe's line for a turn-off that changes containment; waits for a restart's
    /// outcome, at most [`APPLY_WAIT`]. `None` when containment did not change.
    pub fn pipe_line(self) -> Option<&'static str> {
        self.pipe_line_within(APPLY_WAIT)
    }

    /// [`Applies::pipe_line`] with its wait. It says stopped only when that is known: the
    /// policy said so, or the app was removed while it restarted.
    pub fn pipe_line_within(self, wait: Duration) -> Option<&'static str> {
        match self {
            Applies::Unchanged => None,
            Applies::NotRunning => Some(words::PIPE_NOT_RUNNING),
            Applies::Unreached => Some(words::PIPE_UNREACHED),
            Applies::Restarting(rx) => Some(match rx.recv_timeout(wait) {
                Ok(true) => words::PIPE_RESTARTED,
                Ok(false) | Err(RecvTimeoutError::Disconnected) => words::PIPE_STOPPED,
                Err(RecvTimeoutError::Timeout) => words::PIPE_STILL_RESTARTING,
            }),
        }
    }
}

/// Turn off: the router drops the items first (routes go, leases end `revoked`), then the file
/// is written; a failed write is reported and never undoes the router's change. `None` turns
/// off every item that has a switch; one with none stays as saved (#1534). Returns what is
/// still allowed.
///
/// A turn-off that changes how the app is contained (network or files access, #1451) applies to
/// the app that runs now: it is ended and started again as it is allowed now, and one that
/// can't be started again is stopped. When the turn-off can't be recorded and would change how
/// the app is contained, the running app is stopped and the error says so. Otherwise the
/// router's drop holds until Hideout restarts and the app keeps running, refused what was
/// turned off.
///
/// A named item that the app doesn't hold and the record doesn't allow was never on: a request
/// that names one is refused whole, and nothing is dropped, written or restarted (#1586).
///
/// The supervisor is the one started on `home` in this process; a caller that holds it uses
/// [`Supervisor::revoke_items`].
pub fn revoke_items_in(
    home: &Path,
    hub: &Hub,
    id: &str,
    items: Option<&[String]>,
) -> Result<TurnedOff, NotTurnedOff> {
    turn_off(home, hub, supervisor_of(home).as_ref(), id, items)
}

fn turn_off(
    home: &Path,
    hub: &Hub,
    sup: Option<&Supervisor>,
    id: &str,
    items: Option<&[String]>,
) -> Result<TurnedOff, NotTurnedOff> {
    let owned = items.map(<[String]>::to_vec);
    // What the router held before the drop: a record narrowed before this turn-off no longer
    // says the app had it.
    let routed = hub.read(|r| r.module_grants(id));
    let open = || Registry::open_with(home, hideout_registry::DevFlags::from_env());
    // The record is read first only when a named item isn't held. One that can't be read is
    // handled below, fail closed.
    if let Some(named) = items.filter(|n| n.iter().any(|i| !routed.contains(i))) {
        let off = open().ok().and_then(|r| {
            let m = r.inventory.modules.get(id)?;
            let off = named
                .iter()
                .filter(|i| !routed.contains(i) && !m.granted.contains(i));
            Some(off.cloned().collect::<Vec<_>>())
        });
        if let Some(not_allowed) = off.filter(|o| !o.is_empty()) {
            return Err(NotTurnedOff {
                why: format!("not allowed: {}", not_allowed.join(", ")),
                stopped: false,
                not_allowed,
                keeps_read: false,
            });
        }
    }
    hub.act(|r| r.drop_module_grants(id, owned.as_deref()));
    // Not recorded: the app must not keep running as it was allowed before, and nothing can
    // start it as it is allowed now. What runs of it is stopped.
    let not_recorded = |why: String, stop: bool, keeps_read: bool| {
        let stopped = stop && sup.is_some_and(|s| s.stop_unapplied(id));
        if stop && sup.is_none() {
            log::warn!("permissions: {id}: turn-off not recorded and no supervisor to stop it");
        }
        log::warn!("permissions: {id}: turn-off not recorded ({why}); stopped: {stopped}");
        NotTurnedOff {
            why,
            stopped,
            not_allowed: Vec::new(),
            keeps_read: keeps_read && !stopped,
        }
    };
    let mut reg = match open() {
        Ok(r) => r,
        // Nothing says what was recorded: the containment counts as changed, and of what the
        // app held only the router's grants are known.
        Err(e) => {
            let after = left_by(&routed, items);
            let contains = matches!(
                HubConfig::load(&home.join("hideout.toml")),
                Ok(Ok(c)) if c.appcontainer()
            );
            let had = [Some(&routed), None];
            // Asked before the app is stopped for it.
            let keeps = keeps_read_unsaved(home, hub, id, contains, had, &after);
            return Err(not_recorded(format!("{e:?}"), true, keeps));
        }
    };
    let mut before = reg.inventory.modules.get(id).map(|m| m.granted.clone());
    // A named item the app held that the record no longer allows counts as allowed: it is
    // dropped above, and there is nothing of it to record.
    let mut held_only: Vec<String> = Vec::new();
    for i in items.unwrap_or_default() {
        let unrecorded = before.as_ref().is_some_and(|b| !b.contains(i));
        if unrecorded && routed.contains(i) && !held_only.contains(i) {
            held_only.push(i.clone());
        }
    }
    let recorded = items.map(|named| {
        let named = named.iter().filter(|i| !held_only.contains(i));
        named.cloned().collect::<Vec<_>>()
    });
    if let Some(b) = before.as_mut() {
        b.extend(held_only);
    }
    let contains = reg.hub.appcontainer();
    let differs = |b: &[String], after: &[String]| {
        !crate::contain::plan_for(b).same_containment(&crate::contain::plan_for(after))
    };
    let left = match reg.revoke_items(id, recorded.as_deref()) {
        Ok(left) => left,
        Err(e) => {
            // What would have been left, had it been recorded.
            let after = left_by(before.as_deref().unwrap_or_default(), items);
            let changes = contains && before.as_ref().is_none_or(|b| differs(b, &after));
            let had = [Some(&routed), before.as_ref()];
            // Asked before the app may be stopped for it.
            let keeps = keeps_read_unsaved(home, hub, id, contains, had, &after);
            return Err(not_recorded(format!("{e:?}"), changes, keeps));
        }
    };
    log::info!("permissions: {id}: turned off {items:?} by user");
    let changed = contains && before.as_ref().is_some_and(|b| differs(b, &left));
    let applies = if !changed {
        Applies::Unchanged
    } else {
        match sup {
            Some(sup) => sup.apply_turn_off(id),
            None => {
                log::warn!(
                    "permissions: {id}: no supervisor for this folder; if the app runs it keeps its containment until it is restarted"
                );
                Applies::Unreached
            }
        }
    };
    // A copy from before may run even when this hub runs none (#1534).
    let now = mode_after_turn_off(
        contains,
        applies.restarts(),
        || instances::left_unread(home),
        || instances::running_as(home, id),
    );
    let held = Held::of(contains, &left).as_run(now);
    // With an earlier copy that may run, or no check of that, "not running" is not said.
    let applies = match applies {
        Applies::NotRunning if matches!(now, RunMode::Earlier | RunMode::Unknown) => {
            Applies::Unchanged
        }
        applies => applies,
    };
    let had = [Some(&routed), before.as_ref()];
    let keeps_read =
        !applies.restarts() && keeps_read(hub, id, had, &left, !held.not_limited("secrets"));
    let not_limited = before
        .into_iter()
        .flatten()
        .filter(|g| !left.contains(g))
        .filter_map(|g| held.open(&g).map(|why| (g, why)))
        .collect();
    Ok(TurnedOff {
        left,
        not_limited,
        applies,
        keeps_read,
    })
}

/// What turning off `items` leaves of `held`; `None` is every item that has a switch.
fn left_by(held: &[String], items: Option<&[String]>) -> Vec<String> {
    held.iter()
        .filter(|g| match items {
            Some(off) => !off.contains(g),
            None => !has_switch(g),
        })
        .cloned()
        .collect()
}

/// [`keeps_read`] for a turn-off that could not be recorded: `after` is what it would have
/// left, and the app runs on as it does now.
fn keeps_read_unsaved(
    home: &Path,
    hub: &Hub,
    id: &str,
    contains: bool,
    had: [Option<&Vec<String>>; 2],
    after: &[String],
) -> bool {
    let running = || instances::running_as(home, id);
    let now = mode_after_turn_off(contains, false, || false, running);
    let held = Held::of(contains, after).as_run(now);
    keeps_read(hub, id, had, after, !held.not_limited("secrets"))
}

/// How an app counts for the reply to a turn-off; nothing is asked while the containment
/// setting is off. While a restart is changing the app, its own process says nothing about how
/// it will run, but a copy that no record accounts for may still run (#1534).
fn mode_after_turn_off(
    contains: bool,
    restarts: bool,
    unread: impl FnOnce() -> bool,
    running: impl FnOnce() -> RunMode,
) -> RunMode {
    if !contains {
        RunMode::NotRunning
    } else if !restarts {
        running()
    } else if unread() {
        RunMode::Unknown
    } else {
        RunMode::NotRunning
    }
}

/// Whether a turn-off leaves a running app with saved secrets it may have read (#1534): they
/// were allowed (`had`: what the router held and what was recorded) and aren't in `left`. Said
/// only where the switch `limits` the app: one marked as not limited says that instead.
fn keeps_read(
    hub: &Hub,
    id: &str,
    had: [Option<&Vec<String>>; 2],
    left: &[String],
    limits: bool,
) -> bool {
    let secrets = |list: &[String]| list.iter().any(|g| g == "secrets");
    had.into_iter().flatten().any(|list| secrets(list))
        && !secrets(left)
        && limits
        && runs_by_state(hub.read(|r| r.fact(&format!("module.{id}.state")).cloned()))
}

/// Whether the app's `module.<id>.state` fact says a copy of it runs. No fact, or a state this
/// does not know, is not running.
fn runs_by_state(state: Option<serde_json::Value>) -> bool {
    matches!(
        state.as_ref().and_then(serde_json::Value::as_str),
        Some("starting" | "running" | "waiting" | "updating" | "update-busy" | "update-waiting")
    )
}

/// The PC's local time of day as "20:41", for the row's "Rebuilt and restarted at" line.
#[cfg(windows)]
fn local_clock() -> String {
    let mut t = std::mem::MaybeUninit::<windows_sys::Win32::Foundation::SYSTEMTIME>::zeroed();
    // SAFETY: GetLocalTime fills the struct it is given and cannot fail.
    let t = unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(t.as_mut_ptr());
        t.assume_init()
    };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

#[cfg(not(windows))]
fn local_clock() -> String {
    String::new()
}

#[cfg(test)]
mod state_tests {
    use super::runs_by_state;
    use serde_json::json;

    /// #1534: only a state that says a copy runs counts.
    #[test]
    fn only_a_running_state_counts_as_running() {
        for s in [
            "starting",
            "running",
            "waiting",
            "updating",
            "update-busy",
            "update-waiting",
        ] {
            assert!(runs_by_state(Some(json!(s))), "{s}");
        }
        for s in [
            "off",
            "restarting",
            "crash-stopped",
            "install-failed",
            "revoked",
            "needs-hub",
            "quarantined",
            "something new",
        ] {
            assert!(!runs_by_state(Some(json!(s))), "{s}");
        }
        assert!(!runs_by_state(Some(json!(true))));
        assert!(!runs_by_state(None));
    }
}

#[cfg(test)]
mod path_tests {
    use super::same_path;
    use std::path::Path;

    #[test]
    fn exe_paths_compare_by_place_not_spelling() {
        let p = |a: &str, b: &str| same_path(Path::new(a), Path::new(b));
        assert!(p("C:/Apps/Fox/fox.exe", r"c:\apps\fox\FOX.exe"));
        assert!(p(r"\\?\C:\Apps\fox.exe", r"C:\Apps\fox.exe"));
        assert!(p(r"\\?\UNC\h\s\f.exe", r"\\h\s\f.exe"));
        assert!(!p(r"C:\Apps\fox.exe", r"C:\Other\fox.exe"));
        assert!(!p("", ""));
    }
}

/// #1558: what an Allow for a running bridged app is compared with.
#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn only_the_pid_the_hub_holds_with_a_known_program_is_identified() {
        const EXE: &str = r"C:\test\example.exe";
        let held = |canon: &str| {
            Mutex::new(BTreeMap::from([(
                "example.app".to_string(),
                Expected {
                    pid: 41,
                    exe: PathBuf::from(EXE),
                    sha256: "a".repeat(64),
                    canon: canon.to_string(),
                    pin: None,
                },
            )]))
        };
        let known = held(EXE);
        let who = |id: &str, pid| identity_of(&known, id, pid);
        assert_eq!(
            who("example.app", Some(41)),
            Some((EXE.to_string(), "a".repeat(64)))
        );
        assert_eq!(who("example.app", Some(42)), None);
        assert_eq!(who("example.app", None), None);
        assert_eq!(who("example.other", Some(41)), None);
        assert_eq!(identity_of(&held(""), "example.app", Some(41)), None);
    }
}

/// #1534: settling the last hub's records, and starting beside an earlier copy. The processes
/// are made up: nothing is started, looked at or ended.
#[cfg(test)]
mod left_tests {
    use super::*;

    /// A turn-off that restarts the app claims no limit while apps left running couldn't be
    /// looked for.
    #[test]
    fn a_restart_claims_no_limit_while_apps_are_unread() {
        let not_asked = || -> RunMode { panic!("a restarting app's process isn't asked") };
        let after = |unread: bool| mode_after_turn_off(true, true, || unread, not_asked);
        assert_eq!(after(true), RunMode::Unknown);
        assert_eq!(after(false), RunMode::NotRunning);
        let held = |mode| Held::of(true, &[]).as_run(mode);
        assert_eq!(
            held(after(true)).open("net"),
            Some(crate::contain::Open::Unchecked)
        );
        assert_eq!(held(after(false)).open("net"), None);
        // Without a restart, how the app runs is the answer.
        for mode in [RunMode::Ordinary, RunMode::Contained, RunMode::Earlier] {
            let got = mode_after_turn_off(true, false, || panic!("not needed"), || mode);
            assert_eq!(got, mode);
        }
        // The setting off: nothing is asked.
        for restarts in [false, true] {
            let got = mode_after_turn_off(false, restarts, || panic!("not needed"), not_asked);
            assert_eq!(got, RunMode::NotRunning);
        }
    }
    use crate::instances::Running;

    const BOOT: u64 = 133_000_000_000_000_000;
    const START: u64 = BOOT + 1_000;
    const IMAGE: &str = r"\Device\HarddiskVolume3\m\a.exe";

    fn record(pid: u32) -> Record {
        Record {
            instance: u64::from(pid),
            pid,
            started: Some(START),
            token: "t".into(),
            exe: "C:/m/a.exe".into(),
            sha256: "00".into(),
            job: String::new(),
            image: Some(IMAGE.into()),
            earlier: None,
            version: None,
        }
    }

    fn left(pid: u32) -> Record {
        let mut r = record(pid);
        r.leave(Left::Unchecked, START);
        r
    }

    /// The recorded process itself.
    fn same() -> Seen {
        Seen::Running(Running {
            started: Some(START),
            image: Some(IMAGE.into()),
            path: None,
            contained: Some(true),
        })
    }

    /// The recorded pid and start time, running another program.
    fn alike() -> Seen {
        Seen::Running(Running {
            started: Some(START),
            image: Some(r"\Device\HarddiskVolume3\other\a.exe".into()),
            path: None,
            contained: Some(false),
        })
    }

    /// A handle is the pid it was made for.
    #[derive(Default)]
    struct Fake<'a> {
        seen: BTreeMap<u32, Seen>,
        /// Pids that give no handle to end them with.
        closed: BTreeSet<u32>,
        /// Pids that don't end when ended.
        stays: BTreeSet<u32>,
        looked: Vec<u32>,
        ended: Vec<u32>,
        /// Run while a process is being ended.
        meanwhile: Option<Box<dyn FnMut() + 'a>>,
    }

    impl<'a> Fake<'a> {
        fn of(seen: impl IntoIterator<Item = (u32, Seen)>) -> Fake<'a> {
            Fake {
                seen: seen.into_iter().collect(),
                ..Fake::default()
            }
        }
    }

    impl Processes for Fake<'_> {
        type Handle = u32;

        fn booted(&self) -> Option<u64> {
            Some(BOOT)
        }

        fn look(&mut self, pid: u32) -> (Seen, Option<u32>) {
            self.looked.push(pid);
            let seen = self.seen[&pid].clone();
            let handle = (seen != Seen::Gone && !self.closed.contains(&pid)).then_some(pid);
            (seen, handle)
        }

        fn end(&mut self, _: &str, _: &Record, p: Option<&u32>) -> TakeBack {
            let pid = *p.expect("only a process with a handle is ended");
            self.ended.push(pid);
            if let Some(f) = &mut self.meanwhile {
                f();
            }
            instances::after_end(!self.stays.contains(&pid))
        }
    }

    fn on_file(all: &[(&str, Record)]) -> (Mutex<Instances>, BTreeMap<String, Record>) {
        let modules: BTreeMap<String, Record> = all
            .iter()
            .map(|(id, r)| (id.to_string(), r.clone()))
            .collect();
        let records = Instances {
            modules: modules.clone(),
            ..Instances::default()
        };
        (Mutex::new(records), modules)
    }

    fn why(records: &Mutex<Instances>, id: &str) -> Option<Left> {
        let records = records.lock().unwrap();
        records
            .modules
            .get(id)
            .and_then(|r| r.earlier)
            .map(|e| e.why)
    }

    fn earlier(id: &str, why: Left) -> Ev {
        Ev::Earlier {
            id: id.into(),
            why: Some(why),
        }
    }

    /// #1588: a listed job whose processes can't be listed, or in which none is found, keeps
    /// what was written for it.
    #[test]
    fn what_is_written_for_a_listed_job_is_only_replaced_by_processes_found() {
        let was = Member { pid: 1, started: 2 };
        let mut written = vec![was];
        write_members(&mut written, None);
        write_members(&mut written, Some(Vec::new()));
        assert_eq!(written, [was]);
        write_members(&mut written, Some(vec![(3, 4)]));
        assert_eq!(written, [Member { pid: 3, started: 4 }]);
    }

    #[test]
    fn a_copy_that_cant_be_settled_keeps_its_record_marked_and_is_told() {
        let (records, all) = on_file(&[
            ("a.adopt", record(1)),
            ("b.alike", record(2)),
            ("c.closed", record(3)),
            ("d.stays", record(4)),
            ("e.ends", record(5)),
            ("f.gone", record(6)),
            ("g.silent", record(7)),
            ("h.refused", record(8)),
        ]);
        let mut procs = Fake::of([
            (1, same()),
            (2, alike()),
            (3, same()),
            (4, same()),
            (5, same()),
            (6, Seen::Gone),
            (7, Seen::Unanswered),
            (8, same()),
        ]);
        procs.closed.insert(3);
        procs.stays.insert(4);
        let runnable: BTreeSet<String> =
            ["a.adopt", "b.alike", "h.refused"].map(String::from).into();
        let mut asked = Vec::new();
        let (adopted, told) = settle_left(&records, all, &runnable, &mut procs, |id, _, pid| {
            asked.push((id.to_string(), *pid));
            match id {
                "a.adopt" => Ok(()),
                _ => Err("not this one".into()),
            }
        });
        // Only a positively identified process is taken back or ended.
        assert_eq!(
            asked,
            [("a.adopt".to_string(), 1), ("h.refused".to_string(), 8)]
        );
        assert_eq!(procs.ended, [4, 5, 8]);
        assert_eq!(
            adopted,
            [Ev::Adopted {
                id: "a.adopt".into(),
                instance: 1
            }]
        );
        assert_eq!(
            told,
            [
                earlier("b.alike", Left::Unidentified),
                earlier("c.closed", Left::NotEnded),
                earlier("d.stays", Left::NotEnded),
                earlier("g.silent", Left::Unchecked),
                Ev::Relaunched {
                    id: "h.refused".into()
                },
            ]
        );
        assert_eq!(why(&records, "b.alike"), Some(Left::Unidentified));
        assert_eq!(why(&records, "c.closed"), Some(Left::NotEnded));
        assert_eq!(why(&records, "d.stays"), Some(Left::NotEnded));
        assert_eq!(why(&records, "g.silent"), Some(Left::Unchecked));
        let kept: Vec<String> = records.lock().unwrap().modules.keys().cloned().collect();
        assert_eq!(
            kept,
            ["a.adopt", "b.alike", "c.closed", "d.stays", "g.silent"]
        );
    }

    #[test]
    fn looking_again_ends_only_the_identified_copy() {
        let again = |seen: Seen, closed: bool, stays: bool| {
            let (records, _) = on_file(&[("a.b", left(9))]);
            let mut procs = Fake::of([(9, seen)]);
            if closed {
                procs.closed.insert(9);
            }
            if stays {
                procs.stays.insert(9);
            }
            let answer = look_again(&records, "a.b", &mut procs);
            assert_eq!(answer, why(&records, "a.b"), "the record says the answer");
            (answer, procs.ended)
        };
        assert_eq!(again(same(), false, false), (None, vec![9]));
        assert_eq!(again(Seen::Gone, false, false), (None, vec![]));
        assert_eq!(
            again(alike(), false, false),
            (Some(Left::Unidentified), vec![])
        );
        assert_eq!(
            again(Seen::Unanswered, false, false),
            (Some(Left::Unchecked), vec![])
        );
        assert_eq!(again(same(), true, false), (Some(Left::NotEnded), vec![]));
        assert_eq!(again(same(), false, true), (Some(Left::NotEnded), vec![9]));
    }

    #[test]
    fn looking_again_leaves_other_records_alone() {
        // One that wasn't left behind is not even looked at.
        let (records, all) = on_file(&[("a.b", record(9))]);
        let mut procs = Fake::default();
        assert_eq!(look_again(&records, "a.b", &mut procs), None);
        assert_eq!(look_again(&records, "a.absent", &mut procs), None);
        assert!(procs.looked.is_empty() && procs.ended.is_empty());
        assert_eq!(records.lock().unwrap().modules, all);
        // One written while the copy was being ended stays as written.
        for stays in [false, true] {
            let (records, _) = on_file(&[("a.b", left(9))]);
            let mut procs = Fake::of([(9, same())]);
            if stays {
                procs.stays.insert(9);
            }
            procs.meanwhile = Some(Box::new(|| {
                let mut all = records.lock().unwrap();
                all.modules.insert("a.b".into(), record(10));
            }));
            look_again(&records, "a.b", &mut procs);
            drop(procs);
            assert_eq!(records.lock().unwrap().modules["a.b"], record(10));
        }
    }

    #[test]
    fn nothing_is_launched_beside_an_earlier_copy() {
        let home = crate::scratch::temp_dir().join(format!("hideout-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let router = hideout_router::Router::new(Default::default(), Box::new(|_, a| a.to_vec()));
        let (events, _rx) = mpsc::channel();
        let sup = Supervisor::start(&home, Hub::new(router, events));
        let id = "example.lab.left";
        sup.0
            .records
            .lock()
            .unwrap()
            .modules
            .insert(id.into(), left(9));
        assert_eq!(
            sup.launch_checked(id, None, true),
            Err("an earlier copy is on record".into())
        );
        assert_eq!(sup.0.records.lock().unwrap().modules[id], left(9));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// #1588: while a save asks a listed job for its processes, the caller check still answers.
    #[test]
    fn the_caller_check_does_not_wait_for_a_save_to_look_at_listed_jobs() {
        let home = crate::scratch::temp_dir().join(format!("hideout-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let router = hideout_router::Router::new(Default::default(), Box::new(|_, a| a.to_vec()));
        let (events, _rx) = mpsc::channel();
        let sup = Supervisor::start(&home, Hub::new(router, events));
        let name = Job::name_for("test", "look", u64::from(std::process::id()));
        let job = Arc::new(Job::create(&name, Caps::default()).unwrap());
        let mut ping = Command::new("ping");
        ping.args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null());
        let mut child = job.spawn(ping).unwrap();
        sup.retire("example.lab.look", job.clone());
        let process = Process::open(child.id()).unwrap();
        // Holds up the look at the job. Nothing is asserted until it is let go.
        let held = job.lock_handed();
        let (under_way, answered) = std::thread::scope(|s| {
            s.spawn(|| sup.save_records());
            let end = Instant::now() + Duration::from_secs(10);
            while sup.0.saving.try_lock().is_ok() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            // Time to get from there to the job.
            std::thread::sleep(Duration::from_millis(200));
            let under_way = sup.0.saving.try_lock().is_err();
            let (tx, rx) = mpsc::channel();
            let (sup, process) = (&sup, &process);
            s.spawn(move || tx.send(sup.process_in_module_job(process)));
            let answered = rx.recv_timeout(Duration::from_secs(10));
            drop(held);
            (under_way, answered)
        });
        job.kill(1);
        child.wait().unwrap();
        assert!(under_way, "no save under way");
        assert_eq!(answered, Ok(true), "the caller check waited for the save");
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
#[path = "driver_narrow_tests.rs"]
mod narrow_tests;

#[cfg(test)]
#[path = "driver_withdrawn_tests.rs"]
mod withdrawn_tests;

#[cfg(test)]
#[path = "driver_own_entry_tests.rs"]
mod own_entry_tests;

#[cfg(test)]
mod prepared_tests {
    use super::*;

    fn prepared(path: &Path, at: Instant) -> Prepared {
        let pin = crate::pin::Pin::open(path).unwrap();
        Prepared {
            pin: Arc::new(pin),
            at,
        }
    }

    fn file(name: &str) -> PathBuf {
        let d = crate::scratch::temp_dir().join(format!("hideout-prepared-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, name.as_bytes()).unwrap();
        p
    }

    #[test]
    fn a_young_pin_of_the_same_file_is_used_and_any_other_is_not() {
        let (a, b) = (file("a.exe"), file("b.exe"));
        let t = Instant::now();
        let p = prepared(&a, t);
        assert!(prepared_usable(&p, &a, t + Duration::from_secs(1)));
        // The launch resolved another program than the one checked (folder changed).
        assert!(!prepared_usable(&p, &b, t));
    }

    #[test]
    fn a_pin_older_than_the_limit_is_not_used() {
        let a = file("c.exe");
        let t = Instant::now();
        let p = prepared(&a, t);
        assert!(prepared_usable(
            &p,
            &a,
            t + PREPARED_TTL - Duration::from_millis(1)
        ));
        assert!(!prepared_usable(&p, &a, t + PREPARED_TTL));
    }

    #[test]
    fn an_expired_pin_is_dropped_and_its_file_is_writable_again() {
        let a = file("d.exe");
        let t = Instant::now();
        let mut map = BTreeMap::new();
        map.insert("x".to_string(), prepared(&a, t));
        assert_eq!(next_expiry(&map), Some(t + PREPARED_TTL));
        prune_expired(&mut map, t + PREPARED_TTL - Duration::from_millis(1));
        assert_eq!(map.len(), 1, "not yet");
        #[cfg(windows)]
        assert!(
            std::fs::OpenOptions::new().write(true).open(&a).is_err(),
            "locked while held"
        );
        prune_expired(&mut map, t + PREPARED_TTL);
        assert!(map.is_empty());
        assert_eq!(next_expiry(&map), None);
        std::fs::OpenOptions::new().write(true).open(&a).unwrap();
    }
}

#[cfg(test)]
mod data_root_env_tests {
    use super::*;
    use std::os::windows::process::CommandExt as _;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn quiet() -> Command {
        let mut c = Command::new("x");
        c.creation_flags(CREATE_NO_WINDOW);
        c
    }

    fn env_of(cmd: &Command, name: &str) -> Option<Option<String>> {
        cmd.get_envs()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    /// The plain launch path and the legacy bridge: the child carries the root when one was
    /// made, and is told to drop the hub's own value of the name when not.
    #[test]
    fn a_child_gets_the_data_root_or_loses_the_hubs_value() {
        let mut with = quiet();
        set_data_root(&mut with, Some(Path::new(r"C:\h\app-data\a.b")));
        assert_eq!(
            env_of(&with, DATA_ROOT_VAR),
            Some(Some(r"C:\h\app-data\a.b".to_string()))
        );
        let mut without = quiet();
        without.env(DATA_ROOT_VAR, "stale");
        set_data_root(&mut without, None);
        assert_eq!(
            env_of(&without, DATA_ROOT_VAR),
            Some(None),
            "removed, not set"
        );
    }
}
