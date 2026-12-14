// SPDX-License-Identifier: MIT
//! Programs an app's page keeps running (§4.11, `hosted`, v1.37): started by the user's press,
//! by the app's switch when Hideout starts, or again after a rebuild restarted the app; each
//! start through the same check as a `launch` button ([`crate::launch_button::hold_declared`]),
//! with the policy's say on top: an app that is off, held by safe mode, withdrawn or waiting for
//! its new build to start starts nothing, and the lab hub starts nothing from here.
//!
//! Each program runs in a job of its own ([`crate::launch_button::spawn_hosted`]) that ends it
//! and everything it started on Stop, when its app is turned off, removed or withdrawn, and when
//! the hub ends. Two threads per running program block on its output and its end; nothing
//! polls and no timer runs. What it writes goes to `logs\<id>.<entry>.log` and the last lines
//! in memory ([`crate::host::Output`]).
//!
//! What the window reads: [`Supervisor::host_view`], [`Supervisor::host_log`],
//! [`Supervisor::take_host_said`], told by the [`HostWaker`]; and the fact
//! `module.<id>.launch.<entry>`, published only for entries of installed apps.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::AtomicUsize;
use std::sync::Condvar;

use hideout_contract::messages::{LaunchBy, LaunchFact, LaunchState};

use super::*;
use crate::host::{self, HostRefusal, HostView, Output};
use crate::launch_button::{self, HostedChild, NotHeld};

/// Told when an entry's row or log changes. Called with no lock of the supervisor held.
pub type HostWaker = Arc<dyn Fn() + Send + Sync>;
/// Whether the hub is under lab control now: nothing starts from a page then.
pub type HostGate = Arc<dyn Fn() -> bool + Send + Sync>;

/// A second press this soon after a start is the same press.
const SAME_PRESS: Duration = Duration::from_secs(1);
/// How long a stop waits for the program and what it started to end.
const STOP_WAIT: Duration = Duration::from_secs(10);
/// How long the end waits for the last of the output after the job is empty.
const OUTPUT_WAIT: Duration = Duration::from_secs(5);
/// Lines said once, kept until the window takes them.
const SAID_KEPT: usize = 16;

type Key = (String, String);

/// Why an entry ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// On its own, with this exit code.
    Exited(u32),
    /// The user pressed Stop or Restart.
    ByUser,
    /// Its app was turned off.
    AppOff,
    /// Its app was removed, withdrawn, held by safe mode or restarted for a new build.
    Quiet,
}

enum Phase {
    Idle,
    Starting,
    Running(Arc<HostedChild>),
}

struct Slot {
    /// Which start the threads belong to: an end of an earlier one changes nothing.
    gen: u64,
    phase: Phase,
    by: LaunchBy,
    /// The local time of day it started.
    since: String,
    /// When and why it last ended.
    end: Option<(String, Why)>,
    refusal: Option<HostRefusal>,
    pressed: Option<Instant>,
    /// A stop asked of the running (or starting) program, and why.
    stop: Option<Why>,
    /// Ended, but its end is not yet said and published: [`Supervisor::host_wait_stopped`]
    /// does not return before both, so what it returns to reads the new state.
    ending: bool,
    output: Arc<Mutex<Output>>,
    /// The row's name and the app's.
    label: String,
    app: String,
}

impl Slot {
    /// Something of it still runs, or its end is not yet said and published.
    fn runs(&self) -> bool {
        self.ending || !matches!(self.phase, Phase::Idle)
    }
}

/// The supervisor's hosted programs ([`Inner`]).
#[derive(Default)]
pub(super) struct Hosting {
    slots: Mutex<BTreeMap<Key, Slot>>,
    /// Signalled whenever an entry ends.
    changed: Condvar,
    waker: Mutex<Option<HostWaker>>,
    gate: Mutex<Option<HostGate>>,
    said: Mutex<VecDeque<String>>,
    /// Held through one start: starts happen one at a time.
    starting: Mutex<()>,
    /// Held from reading an entry's state to publishing it: an older look never lands last.
    publishing: Mutex<()>,
    next: AtomicU64,
    /// Entries stopped for a rebuild restart of their app, started again once it runs.
    pending: Mutex<BTreeMap<String, Vec<String>>>,
    threads: Arc<AtomicUsize>,
    /// Windows is ending the session (#1746): nothing starts from here or from the policy.
    pub(super) ending: std::sync::atomic::AtomicBool,
}

impl Drop for Hosting {
    fn drop(&mut self) {
        // The jobs would end with their last handle anyway; an exit thread holds one.
        let slots = self.slots.get_mut().unwrap_or_else(|e| e.into_inner());
        for s in slots.values() {
            if let Phase::Running(child) = &s.phase {
                child.kill();
            }
        }
    }
}

/// Counts a thread of [`Hosting`] while it runs.
struct Counted(Arc<AtomicUsize>);

impl Counted {
    fn new(n: &Arc<AtomicUsize>) -> Counted {
        n.fetch_add(1, Ordering::SeqCst);
        Counted(n.clone())
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn key(id: &str, entry: &str) -> Key {
    (id.to_string(), entry.to_string())
}

impl Supervisor {
    fn slots(&self) -> MutexGuard<'_, BTreeMap<Key, Slot>> {
        self.0.host.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where a change of an entry's row or log is told ([`HostWaker`]).
    pub fn set_host_waker(&self, f: HostWaker) {
        *self.0.host.waker.lock().unwrap() = Some(f);
    }

    /// Where the hub asks whether lab control runs ([`HostGate`]). Without one, it doesn't.
    pub fn set_host_gate(&self, f: HostGate) {
        *self.0.host.gate.lock().unwrap() = Some(f);
    }

    fn host_wake(&self) {
        let w = self.0.host.waker.lock().unwrap().clone();
        if let Some(w) = w {
            w();
        }
    }

    fn host_say(&self, line: String) {
        let mut said = self.0.host.said.lock().unwrap();
        if said.len() == SAID_KEPT {
            said.pop_front();
        }
        said.push_back(line);
    }

    /// What to say once, politely, since the last call ("Web page running"): for a screen
    /// reader, never as a notification.
    pub fn take_host_said(&self) -> Vec<String> {
        self.0.host.said.lock().unwrap().drain(..).collect()
    }

    /// Threads the hosted programs use now: two per running program, none once all ended.
    pub fn host_threads(&self) -> usize {
        self.0.host.threads.load(Ordering::SeqCst)
    }

    /// `module.<id>.launch.<entry>` as the slot says now; `null` without one.
    fn host_publish(&self, id: &str, entry: &str) {
        let _order = self.0.host.publishing.lock().unwrap();
        let value = {
            let slots = self.slots();
            slots.get(&key(id, entry)).and_then(|s| {
                let fact = match (&s.phase, &s.end) {
                    (Phase::Idle, None) => return None,
                    (Phase::Idle, Some((at, why))) => LaunchFact {
                        state: LaunchState::Stopped,
                        since: at.clone(),
                        exit: match why {
                            Why::Exited(c) => Some(*c),
                            _ => None,
                        },
                        by: s.by,
                    },
                    (Phase::Starting, _) => LaunchFact {
                        state: LaunchState::Starting,
                        since: s.since.clone(),
                        exit: None,
                        by: s.by,
                    },
                    (Phase::Running(_), _) => LaunchFact {
                        state: LaunchState::Running,
                        since: s.since.clone(),
                        exit: None,
                        by: s.by,
                    },
                };
                serde_json::to_value(fact).ok()
            })
        };
        let k = format!("module.{id}.launch.{entry}");
        self.0
            .hub
            .act(|r| r.publish(&k, value.unwrap_or(Value::Null)));
    }

    /// Starts the hosted entry `entry` of the app `id`, if every check passes: the user pressed
    /// Start (`by` [`LaunchBy::You`]), the app's switch at Hideout's start, or the app's restart
    /// after a rebuild ([`LaunchBy::Hideout`]). Blocks for the check (it reads and hashes the
    /// program): call it off the window's thread. `Err` is the short line for a button; the row
    /// says more ([`Supervisor::host_view`]).
    pub fn host_start(&self, id: &str, entry: &str, by: LaunchBy) -> Result<(), String> {
        let h = &self.0.host;
        if h.ending.load(Ordering::SeqCst) {
            return Err(launch_button::FAILED.into());
        }
        let _one = h.starting.lock().unwrap_or_else(|e| e.into_inner());
        let k = key(id, entry);
        // One that runs, or one just started, is this press's.
        let stopping = {
            let slots = self.slots();
            match slots.get(&k) {
                Some(s) if s.pressed.is_some_and(|t| t.elapsed() < SAME_PRESS) => return Ok(()),
                Some(s) if matches!(s.phase, Phase::Running(_)) && s.stop.is_none() => {
                    return Ok(())
                }
                Some(s) => !matches!(s.phase, Phase::Idle),
                None => false,
            }
        };
        if stopping && !self.host_wait_stopped(id, entry, STOP_WAIT) {
            return Err(launch_button::FAILED.into());
        }
        // A fresh read of the app list: only an entry of an installed app, declared now and
        // hosted, has a row.
        let reg = Registry::open_from_env(&self.0.home).map_err(|e| {
            log::warn!("supervisor: {id}: {entry}: app list not read: {e:?}");
            launch_button::FAILED.to_string()
        })?;
        let Some(m) = reg.manifest(id) else {
            log::info!("supervisor: {id}: {entry} not started: not installed");
            return Err(launch_button::GONE.into());
        };
        let Some(decl) = m.launches.iter().find(|l| l.id == entry && l.hosted) else {
            log::info!("supervisor: {id}: {entry} not started: no such kept program");
            return Err(launch_button::NO_ENTRY.into());
        };
        let label = decl
            .label
            .clone()
            .unwrap_or_else(|| words::HOST_PROGRAM.to_string());
        {
            let mut slots = self.slots();
            let s = slots.entry(k.clone()).or_insert_with(|| Slot {
                gen: 0,
                phase: Phase::Idle,
                by,
                since: String::new(),
                end: None,
                refusal: None,
                pressed: None,
                stop: None,
                ending: false,
                output: Arc::new(Mutex::new(Output::new(host::log_path(
                    &self.0.home,
                    id,
                    entry,
                )))),
                label: label.clone(),
                app: m.name.clone(),
            });
            s.label = label.clone();
            s.app = m.name.clone();
        }
        if let Some(r) = self.host_refusal(id) {
            return Err(self.host_refused(id, entry, r));
        }
        // The running copy's build: a start never runs ahead of it.
        let running = {
            let live = self.0.live.lock().unwrap().contains_key(id);
            live.then(|| self.0.last_started.lock().unwrap().get(id).cloned())
                .flatten()
        };
        if self.0.prepared.lock().unwrap().contains_key(id) {
            return Err(self.host_refused(id, entry, HostRefusal::NewBuild));
        }
        let gen = h.next.fetch_add(1, Ordering::SeqCst) + 1;
        let output = {
            let mut slots = self.slots();
            let s = slots.get_mut(&k).expect("made above");
            s.gen = gen;
            s.phase = Phase::Starting;
            s.ending = false;
            s.by = by;
            s.since = local_clock();
            s.stop = None;
            s.refusal = None;
            s.output.clone()
        };
        self.host_publish(id, entry);
        self.host_wake();
        let held = launch_button::hold_declared(&reg, id, entry, running.as_deref());
        drop(reg);
        let (d, pin) = match held {
            Ok(h) => h,
            Err(NotHeld::Refused(line)) => {
                return Err(self.host_refused(id, entry, HostRefusal::Line(line)))
            }
            Err(NotHeld::NewBuild) => {
                return Err(self.host_refused(id, entry, HostRefusal::NewBuild))
            }
        };
        let program = PathBuf::from(&pin.path);
        let dir = host::app_folder(&program, id);
        let waiting = launch_button::spawn_hosted(&program, &d.args, &dir);
        drop(pin);
        let waiting = match waiting {
            Ok(w) => w,
            Err(e) => {
                log::warn!("supervisor: {id}: {entry} not started: {e}");
                let line = if e.kind() == std::io::ErrorKind::PermissionDenied {
                    launch_button::HELD
                } else {
                    launch_button::FAILED
                };
                return Err(self.host_refused(id, entry, HostRefusal::Line(line)));
            }
        };
        // Asked again before its first instruction: what changed meanwhile wins. Dropped,
        // the waiting program ends with its job.
        if let Some(r) = self.host_refusal(id) {
            drop(waiting);
            return Err(self.host_refused(id, entry, r));
        }
        let asked = self.slots().get(&k).and_then(|s| s.stop);
        if let Some(why) = asked {
            drop(waiting);
            self.host_ended(&k, gen, why);
            return Ok(());
        }
        let (child, read) = match waiting.run() {
            Ok(r) => r,
            Err(e) => {
                log::warn!("supervisor: {id}: {entry} not started: {e}");
                return Err(self.host_refused(id, entry, HostRefusal::Line(launch_button::FAILED)));
            }
        };
        let child = Arc::new(child);
        log::info!(
            "supervisor: {id}: {entry} started, pid {}, by {}",
            child.pid(),
            if by == LaunchBy::You {
                "you"
            } else {
                "hideout"
            }
        );
        // A stop asked while it was starting (off, removed, withdrawn) found nothing to kill:
        // it is carried out once the program is watched.
        let stop_now = {
            let mut slots = self.slots();
            let s = slots.get_mut(&k).expect("made above");
            s.phase = Phase::Running(child.clone());
            s.since = local_clock();
            s.end = None;
            s.pressed = Some(Instant::now());
            s.stop.is_some()
        };
        if let Err(e) = self.host_threads_for(k.clone(), gen, child.clone(), read, output) {
            log::warn!("supervisor: {id}: {entry}: not watched, so ended: {e}");
            child.kill();
            self.host_ended(&k, gen, Why::Quiet);
            return Err(launch_button::FAILED.into());
        }
        if stop_now {
            child.kill();
        }
        self.host_say(words::host_said_running(&label));
        self.host_publish(id, entry);
        self.host_wake();
        Ok(())
    }

    /// Why nothing of `id` may start now, as the policy and the lab say.
    fn host_refusal(&self, id: &str) -> Option<HostRefusal> {
        let gate = self.0.host.gate.lock().unwrap().clone();
        if gate.is_some_and(|lab| lab()) {
            return Some(HostRefusal::Lab);
        }
        let c = self.choices();
        let policy = self.0.policy.lock().unwrap();
        if c.off.contains_key(id) || policy.enabled(id) == Some(false) {
            Some(HostRefusal::Line(launch_button::OFF))
        } else if policy.held(id) {
            Some(HostRefusal::SafeMode)
        } else if policy.withdrawn(id).is_some() {
            Some(HostRefusal::Line(launch_button::WITHDRAWN))
        } else {
            None
        }
    }

    /// A try that started nothing: the row says why, what ran before stays said.
    fn host_refused(&self, id: &str, entry: &str, r: HostRefusal) -> String {
        log::info!("supervisor: {id}: {entry} not started: {}", r.short());
        if let Some(s) = self.slots().get_mut(&key(id, entry)) {
            if matches!(s.phase, Phase::Starting) {
                s.phase = Phase::Idle;
            }
            s.refusal = Some(r);
        }
        self.host_publish(id, entry);
        self.host_wake();
        r.short().to_string()
    }

    /// The reader and the end of one start.
    fn host_threads_for(
        &self,
        k: Key,
        gen: u64,
        child: Arc<HostedChild>,
        mut read: std::fs::File,
        output: Arc<Mutex<Output>>,
    ) -> std::io::Result<()> {
        let (done, read_done) = mpsc::channel::<()>();
        let weak = Arc::downgrade(&self.0);
        let counted = Counted::new(&self.0.host.threads);
        let reader = std::thread::Builder::new()
            .name("hosted-output".into())
            .spawn(move || {
                let mut buf = vec![0u8; 8192];
                // Blocks until the program writes or every write end is closed.
                while let Ok(n) = read.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let added = output.lock().unwrap().feed(&buf[..n]);
                    if added {
                        if let Some(inner) = weak.upgrade() {
                            Supervisor(inner).host_wake();
                        }
                    }
                }
                if output.lock().unwrap().finish() {
                    if let Some(inner) = weak.upgrade() {
                        Supervisor(inner).host_wake();
                    }
                }
                // Uncounted before the end hears of it.
                drop(counted);
                drop(done);
            });
        reader?;
        let weak = Arc::downgrade(&self.0);
        let counted = Counted::new(&self.0.host.threads);
        std::thread::Builder::new()
            .name("hosted-end".into())
            .spawn(move || {
                let code = child.wait();
                // What it started ends with it.
                child.kill();
                if !child.wait_empty(STOP_WAIT) {
                    log::warn!("supervisor: {}: {}: its job did not empty", k.0, k.1);
                }
                let _ = read_done.recv_timeout(OUTPUT_WAIT);
                drop(child);
                // Uncounted before the row says it ended.
                drop(counted);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let why = match code {
                    Ok(c) => Why::Exited(c),
                    Err(e) => {
                        log::warn!("supervisor: {}: {}: exit not read: {e}", k.0, k.1);
                        Why::Quiet
                    }
                };
                Supervisor(inner).host_ended(&k, gen, why);
            })
            .map(drop)
    }

    /// Start `gen` of `k` ended: a stop asked for says why, else how it exited.
    fn host_ended(&self, k: &Key, gen: u64, exited: Why) {
        let said = {
            let mut slots = self.slots();
            let Some(s) = slots.get_mut(k) else {
                return;
            };
            if s.gen != gen {
                return;
            }
            let why = s.stop.take().unwrap_or(exited);
            let was_running = matches!(s.phase, Phase::Running(_));
            s.phase = Phase::Idle;
            s.ending = true;
            s.end = Some((local_clock(), why));
            log::info!("supervisor: {}: {} ended: {why:?}", k.0, k.1);
            was_running.then(|| {
                words::host_said_stopped(
                    &s.label,
                    match why {
                        Why::Exited(c) if c != 0 => Some(c),
                        _ => None,
                    },
                )
            })
        };
        if let Some(line) = said {
            self.host_say(line);
        }
        self.host_publish(&k.0, &k.1);
        // Told to a waiter only now: the state it wakes to is already published.
        if let Some(s) = self.slots().get_mut(k) {
            if s.gen == gen {
                s.ending = false;
            }
        }
        self.0.host.changed.notify_all();
        self.host_wake();
    }

    /// Asks the entry to end, with what it started; does not wait ([`Self::host_wait_stopped`]).
    fn host_stop_with(&self, k: &Key, why: Why) {
        let mut slots = self.slots();
        let Some(s) = slots.get_mut(k) else {
            return;
        };
        match &s.phase {
            Phase::Idle => {}
            Phase::Starting => {
                s.stop.get_or_insert(why);
            }
            Phase::Running(child) => {
                s.stop.get_or_insert(why);
                child.kill();
            }
        }
    }

    /// **Stop** on the entry's row: ends it and everything it started. Returns at once; the
    /// row says Stopped when it has ended.
    pub fn host_stop(&self, id: &str, entry: &str) {
        let k = key(id, entry);
        if let Some(s) = self.slots().get_mut(&k) {
            s.pressed = None;
        }
        if let Some(list) = self.0.host.pending.lock().unwrap().get_mut(id) {
            list.retain(|e| e != entry);
        }
        self.host_stop_with(&k, Why::ByUser);
    }

    /// Waits, on the entry's end, at most `within` for nothing of it to run; whether it does.
    pub fn host_wait_stopped(&self, id: &str, entry: &str, within: Duration) -> bool {
        let k = key(id, entry);
        let slots = self.slots();
        let (slots, _) = self
            .0
            .host
            .changed
            .wait_timeout_while(slots, within, |s| s.get(&k).is_some_and(Slot::runs))
            .unwrap_or_else(|e| e.into_inner());
        !slots.get(&k).is_some_and(Slot::runs)
    }

    /// **Restart** on the entry's row: stops it, waits for it to end, then starts it through
    /// the whole check again. Blocks: call it off the window's thread.
    pub fn host_restart(&self, id: &str, entry: &str) -> Result<(), String> {
        self.host_stop(id, entry);
        if !self.host_wait_stopped(id, entry, STOP_WAIT) {
            return Err(launch_button::FAILED.into());
        }
        self.host_start(id, entry, LaunchBy::You)
    }

    /// Where the entry stands, for its row.
    pub fn host_view(&self, id: &str, entry: &str) -> HostView {
        let k = key(id, entry);
        let (mut view, app, off_end) = {
            let slots = self.slots();
            let Some(s) = slots.get(&k) else {
                return HostView {
                    state: LaunchState::Stopped,
                    since: None,
                    exit: None,
                    by: LaunchBy::You,
                    words: words::HOST_STOPPED.into(),
                    attention: false,
                    refusal: None,
                    off: false,
                    has_log: host::log_path(&self.0.home, id, entry).exists(),
                };
            };
            let has_log = s.output.lock().unwrap().serial() > 0
                || host::log_path(&self.0.home, id, entry).exists();
            let by_hideout = s.by == LaunchBy::Hideout;
            let (state, since, exit, words, attention, off_end) = match (&s.phase, &s.end) {
                (Phase::Starting, _) => (
                    LaunchState::Starting,
                    Some(s.since.clone()),
                    None,
                    words::HOST_STARTING.to_string(),
                    false,
                    false,
                ),
                (Phase::Running(_), _) => (
                    LaunchState::Running,
                    Some(s.since.clone()),
                    None,
                    words::host_running(&s.since, by_hideout),
                    false,
                    false,
                ),
                (Phase::Idle, None) => (
                    LaunchState::Stopped,
                    None,
                    None,
                    words::HOST_STOPPED.to_string(),
                    false,
                    false,
                ),
                (Phase::Idle, Some((at, why))) => {
                    let failed = match why {
                        Why::Exited(c) if *c != 0 => Some(*c),
                        _ => None,
                    };
                    let exit = match why {
                        Why::Exited(c) => Some(*c),
                        _ => None,
                    };
                    (
                        LaunchState::Stopped,
                        Some(at.clone()),
                        exit,
                        words::host_stopped_at(at, failed),
                        failed.is_some(),
                        *why == Why::AppOff,
                    )
                }
            };
            let view = HostView {
                state,
                since,
                exit,
                by: s.by,
                words,
                attention,
                refusal: s.refusal.map(|r| r.row(&s.app)),
                off: false,
                has_log,
            };
            (view, s.app.clone(), off_end)
        };
        if off_end {
            let c = self.choices();
            let policy = self.0.policy.lock().unwrap();
            if c.off.contains_key(id) || policy.enabled(id) == Some(false) {
                view.words = words::host_stopped_off(&app);
                view.off = true;
            }
        }
        view
    }

    /// Lines kept of what the entry wrote, oldest first: at most [`host::RING_LINES`]. For an
    /// entry nothing started in this run, the end of its log file.
    pub fn host_log(&self, id: &str, entry: &str) -> Vec<String> {
        let output = self.slots().get(&key(id, entry)).map(|s| s.output.clone());
        match output {
            Some(o) if o.lock().unwrap().serial() > 0 => o.lock().unwrap().lines(),
            _ => host::tail(&host::log_path(&self.0.home, id, entry)),
        }
    }

    /// Changes whenever a line is added to [`Self::host_log`].
    pub fn host_log_serial(&self, id: &str, entry: &str) -> u64 {
        self.slots()
            .get(&key(id, entry))
            .map_or(0, |s| s.output.lock().unwrap().serial())
    }

    /// The entry's log file, for **Open log file**.
    pub fn host_log_path(&self, id: &str, entry: &str) -> PathBuf {
        host::log_path(&self.0.home, id, entry)
    }

    /// The switch pass when Hideout starts: each entry the saved settings name, of each
    /// installed app, starts as a press would, `by` [`LaunchBy::Hideout`]. The settings are read
    /// from disk now and each name is only a wish: [`Self::host_start`] checks it like any
    /// press. A refusal is on the row and in the log, never a notification. Nothing in safe
    /// mode. Blocks: call it off the window's thread, after the supervisor knows its apps.
    pub fn host_at_start(&self) {
        if self.safe_mode() {
            log::info!("supervisor: safe mode: no kept program starts with Hideout");
            return;
        }
        let reg = match Registry::open_from_env(&self.0.home) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("supervisor: kept programs not started: app list not read: {e:?}");
                return;
            }
        };
        let wished: Vec<(String, String)> = reg
            .inventory
            .modules
            .keys()
            .flat_map(|id| {
                reg.starts_with_hideout(id)
                    .into_iter()
                    .map(move |e| (id.clone(), e))
            })
            .collect();
        drop(reg);
        for (id, entry) in wished {
            if let Err(line) = self.host_start(&id, &entry, LaunchBy::Hideout) {
                log::info!("supervisor: {id}: {entry} did not start with Hideout: {line}");
            }
        }
    }

    /// Whether `p` runs in the job of a program the hub keeps: a kept program is its app's own
    /// code, so for the caller checks it counts as the app's (#1178). `true` when Windows won't
    /// say.
    pub(super) fn host_holds(&self, p: &Process) -> bool {
        self.slots().values().any(|s| match &s.phase {
            Phase::Running(child) => child.holds(p.raw()).unwrap_or(true),
            _ => false,
        })
    }

    /// Whether `entry` of `id` is one the hub keeps (a `hosted` entry of the installed app).
    pub(super) fn is_hosted(&self, id: &str, entry: &str) -> bool {
        Registry::open_from_env(&self.0.home)
            .ok()
            .and_then(|r| r.manifest(id))
            .is_some_and(|m| m.launches.iter().any(|l| l.id == entry && l.hosted))
    }

    /// The entries of `id` that run or are starting.
    fn host_running_of(&self, id: &str) -> Vec<String> {
        self.slots()
            .iter()
            .filter(|((a, _), s)| a == id && !matches!(s.phase, Phase::Idle))
            .map(|((_, e), _)| e.clone())
            .collect()
    }

    /// Windows is ending the session (#1746): nothing starts any more, every hosted program is
    /// ended with what it started, and this waits at most `within` for all of them together.
    /// It never waits on an app's reply: a job ends its processes without asking. Whether all
    /// ended in time. The apps the hub talks to get Windows' own end, and the hub doesn't wait
    /// on them.
    pub fn session_end(&self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        self.0.host.ending.store(true, Ordering::SeqCst);
        let running: Vec<Key> = self
            .slots()
            .iter()
            .filter(|(_, s)| !matches!(s.phase, Phase::Idle))
            .map(|(k, _)| k.clone())
            .collect();
        for k in &running {
            self.host_stop_with(k, Why::Quiet);
        }
        let mut all = true;
        for (id, entry) in &running {
            let left = deadline.saturating_duration_since(Instant::now());
            if !self.host_wait_stopped(id, entry, left) {
                log::warn!("session end: {id}: {entry} still runs; left to Windows");
                all = false;
            }
        }
        all
    }

    /// Ends every entry of `id` and waits at most `within` for each.
    pub(super) fn host_end_app(&self, id: &str, within: Duration) {
        let entries = self.host_running_of(id);
        for e in &entries {
            self.host_stop_with(&key(id, e), Why::Quiet);
        }
        for e in &entries {
            if !self.host_wait_stopped(id, e, within) {
                log::warn!("supervisor: {id}: {e} still runs");
            }
        }
    }

    /// `id` left the app list: its entries end and their rows and facts go.
    pub(super) fn host_forget(&self, id: &str) {
        self.0.host.pending.lock().unwrap().remove(id);
        let entries: Vec<String> = self
            .slots()
            .keys()
            .filter(|(a, _)| a == id)
            .map(|(_, e)| e.clone())
            .collect();
        if entries.is_empty() {
            return;
        }
        self.host_end_app(id, STOP_WAIT);
        self.slots().retain(|(a, _), _| a != id);
        for e in &entries {
            self.host_publish(id, e);
        }
        self.host_wake();
    }

    /// A rebuild restart of `id` was taken: its running entries stop now, so the new build's
    /// files can be moved into place, and start again once the app runs.
    pub(super) fn host_rebuild_taken(&self, id: &str) {
        let entries = self.host_running_of(id);
        if entries.is_empty() {
            return;
        }
        self.0
            .host
            .pending
            .lock()
            .unwrap()
            .insert(id.to_string(), entries);
        self.host_end_app(id, STOP_WAIT);
    }

    /// The app's launch ended: on a start, the entries a rebuild stopped start again, through
    /// the same check, on a thread of their own.
    pub(super) fn host_after_launch(&self, id: &str, started: bool) {
        let Some(entries) = self.0.host.pending.lock().unwrap().remove(id) else {
            return;
        };
        if !started || entries.is_empty() {
            log::info!("supervisor: {id}: kept programs not started again: the app didn't start");
            return;
        }
        let me = self.clone();
        let app = id.to_string();
        let counted = Counted::new(&self.0.host.threads);
        let spawned = std::thread::Builder::new()
            .name("hosted-restart".into())
            .spawn(move || {
                let _counted = counted;
                for e in entries {
                    if let Err(line) = me.host_start(&app, &e, LaunchBy::Hideout) {
                        log::info!("supervisor: {app}: {e} not started again: {line}");
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("supervisor: {id}: kept programs not started again: {e}");
        }
    }

    /// After every policy step: entries of an app that is off, held by safe mode or withdrawn
    /// end.
    /// A rebuild restart waiting for such an app is dropped too.
    pub(super) fn host_sweep(&self) {
        let mut apps: BTreeSet<String> = self
            .slots()
            .iter()
            .filter(|(_, s)| !matches!(s.phase, Phase::Idle))
            .map(|((a, _), _)| a.clone())
            .collect();
        apps.extend(self.0.host.pending.lock().unwrap().keys().cloned());
        for id in apps {
            let why = {
                let c = self.choices();
                let policy = self.0.policy.lock().unwrap();
                if c.off.contains_key(&id) || policy.enabled(&id) == Some(false) {
                    Some(Why::AppOff)
                } else if policy.held(&id) || policy.withdrawn(&id).is_some() {
                    Some(Why::Quiet)
                } else {
                    None
                }
            };
            if let Some(why) = why {
                if self.0.host.pending.lock().unwrap().remove(&id).is_some() {
                    log::info!("supervisor: {id}: kept programs not started again: it can't run");
                }
                for e in self.host_running_of(&id) {
                    self.host_stop_with(&key(&id, &e), why);
                }
            }
        }
    }
}
