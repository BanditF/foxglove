// SPDX-License-Identifier: MIT
//! Hideout's side of the host strip and the ribbon's In progress group (slice 8 F15,
//! [`hideout_shell::host_strip`]): it implements the shell's [`HostControl`] over the hub's
//! folder.
//!
//! **Add to ribbon** and **Start with Hideout** are saved here, and only here, for the user's
//! click on the strip or an Apps row: [`Save::run`] is the one place either choice is written,
//! through the registry's own setters (`crates/hideout-registry/tests/app_switches.rs` lists the
//! lines). The choices are never kept in the shell's preferences: after every save the next read
//! takes them from disk again.
//!
//! Starting and stopping is the [`HostEngine`]'s (the supervisor's hosting): without one the
//! strip shows its stage line only. Nothing here polls: the registry is read again when an app
//! is asked for that the last read didn't know, after a save, or on a frame that comes anyway
//! once the last read is a few seconds old. The engine's rows and logs are asked again only after
//! its waker told of a change.
#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hideout_acl::HUB_FILE_WAIT;
use hideout_contract::messages::LaunchBy;
use hideout_contract::module::LaunchAddress;
use hideout_registry::dev_folder::path_within;
use hideout_registry::{DevFlags, Failure, Registry};
use hideout_shell::host_strip::{
    self as words, HostApps, HostClick, HostControl, HostNotes, Note, Waker,
};
use hideout_shell::settings_writer::Unfinished;
use hideout_supervisor::driver::Supervisor;

/// A read older than this is taken again on the next frame that comes anyway.
const FRESH: Duration = Duration::from_secs(5);
/// A line that is not a refusal is gone after this; a refusal stays until the row's next press
/// or its next phase.
const NOTE_LIFE: Duration = Duration::from_secs(30);
/// The name of a thread that makes a save which found the settings file held, or a start.
const WRITER: &str = "hideout-host-writer";

/// Starts and stops the programs an app's page keeps running (the supervisor's hosting, F14).
/// Its calls may block: [`RegistryHost`] makes them off the window's thread.
pub trait HostEngine: Send + Sync {
    /// The user's **Start**; `Err` is the line that says why nothing started and what to do.
    fn start(&self, id: &str, entry: &str) -> Result<(), String>;
    fn stop(&self, id: &str, entry: &str);
    fn restart(&self, id: &str, entry: &str) -> Result<(), String>;
    /// What the row needs beyond the fact: whether there is a log, and why the latest start
    /// (the user's or Hideout's own) started nothing.
    fn view(&self, id: &str, entry: &str) -> EngineRow;
    /// The last lines, oldest first.
    fn log(&self, id: &str, entry: &str) -> Vec<String>;
    /// The entry's log file, for **Open log file**.
    fn log_path(&self, id: &str, entry: &str) -> PathBuf;
    /// Called when a row or a log changes.
    fn set_waker(&self, wake: Waker);
}

/// [`HostEngine::view`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineRow {
    pub has_log: bool,
    /// The row's line ("A new build of hello is waiting. Restart hello in Apps, then press
    /// Start."); `None` once a start goes ahead.
    pub refusal: Option<String>,
}

/// The supervisor's hosting (F14) as the strip's engine. The ids it is handed are the ones
/// [`RegistryHost`] kept from the app file, never text from facts, logs or an app.
pub struct SupervisorEngine(pub Supervisor);

impl HostEngine for SupervisorEngine {
    fn start(&self, id: &str, entry: &str) -> Result<(), String> {
        self.0.host_start(id, entry, LaunchBy::You)
    }
    fn stop(&self, id: &str, entry: &str) {
        self.0.host_stop(id, entry);
    }
    fn restart(&self, id: &str, entry: &str) -> Result<(), String> {
        self.0.host_restart(id, entry)
    }
    fn view(&self, id: &str, entry: &str) -> EngineRow {
        let v = self.0.host_view(id, entry);
        EngineRow {
            has_log: v.has_log,
            refusal: v.refusal,
        }
    }
    fn log(&self, id: &str, entry: &str) -> Vec<String> {
        self.0.host_log(id, entry)
    }
    fn log_path(&self, id: &str, entry: &str) -> PathBuf {
        self.0.host_log_path(id, entry)
    }
    fn set_waker(&self, wake: Waker) {
        self.0.set_host_waker(wake);
    }
}

/// Opens things for the user: the address in the browser, a log file, the Apps page. The first
/// two say whether Windows took it.
pub trait Opener {
    fn address(&self, a: &LaunchAddress) -> bool;
    fn file(&self, path: &Path) -> bool;
    fn apps_page(&self);
}

/// The installed Hideout's [`Opener`].
#[cfg(windows)]
pub struct WindowsOpener;

#[cfg(windows)]
impl Opener for WindowsOpener {
    fn address(&self, a: &LaunchAddress) -> bool {
        hideout_shell::host_strip::open_in_browser(a)
    }

    fn file(&self, path: &Path) -> bool {
        hideout_shell::open_hub_file(path)
    }

    fn apps_page(&self) {
        hideout_shell::open_module(crate::modules_page::ID);
    }
}

pub struct RegistryHost {
    home: PathBuf,
    /// Tests: the dev switches the registry is opened with (none: the environment's).
    mode: Option<DevFlags>,
    engine: Option<Arc<dyn HostEngine>>,
    opener: Box<dyn Opener>,
    /// The last read: the ids it covers (the installed apps then, and every id asked for since),
    /// what it found, and when. One read serves every caller, whatever list each passes.
    read: Option<(BTreeSet<String>, HostApps, Instant)>,
    /// Registry reads made, for tests.
    reads: usize,
    /// Lines per app: the stage line's, and each row's.
    stage: BTreeMap<String, (Note, Instant)>,
    rows: BTreeMap<(String, String), (Note, Instant)>,
    /// Saves and starts on their way, each with where its answer comes.
    waiting: Vec<Waiting>,
    wake: Waker,
    /// What the engine last said of an entry and its log, each with the change count it was
    /// asked at: asked again only once the engine told of a change, not on every frame.
    views: BTreeMap<(String, String), (u64, EngineRow)>,
    logs: BTreeMap<(String, String), (u64, Vec<String>)>,
    /// Counts the engine's changes (its waker).
    changes: Arc<AtomicU64>,
}

/// A save the strip asked for: the user's click.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Save {
    Ribbon { id: String, on: bool },
    StartWith { id: String, entry: String, on: bool },
}

/// What is on its way off the window's thread.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Job {
    Save(Save),
    Start(String, String),
    Restart(String, String),
}

struct Waiting {
    job: Job,
    answered: Receiver<Answer>,
}

/// How a save or a start ended: the line to say (none: nothing), and whether it belongs to the
/// stage line (else the row of the job's entry).
struct Answer {
    note: Option<Note>,
}

/// Asks for a frame when dropped.
struct WakeOnDrop(Waker);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        (self.0)();
    }
}

fn note(text: impl Into<String>, error: bool) -> Option<Note> {
    Some(Note {
        text: text.into(),
        error,
    })
}

/// A save refused because the settings file was held: nothing was written.
fn busy(f: &Failure) -> bool {
    matches!(f, Failure::Io(e) if e.kind() == ErrorKind::WouldBlock)
}

impl RegistryHost {
    pub fn new(home: PathBuf, opener: Box<dyn Opener>) -> Self {
        Self {
            home,
            mode: None,
            engine: None,
            opener,
            read: None,
            reads: 0,
            stage: BTreeMap::new(),
            rows: BTreeMap::new(),
            waiting: Vec::new(),
            wake: Arc::new(|| {}),
            views: BTreeMap::new(),
            logs: BTreeMap::new(),
            changes: Arc::default(),
        }
    }

    /// What starts and stops the programs: the supervisor's hosting ([`SupervisorEngine`]).
    pub fn with_engine(mut self, e: Arc<dyn HostEngine>) -> Self {
        self.engine = Some(e);
        self
    }

    #[cfg(test)]
    fn with_mode(mut self, on: bool) -> Self {
        self.mode = Some(DevFlags::both(on));
        self
    }

    fn open(home: &Path, mode: Option<DevFlags>) -> Option<Registry> {
        let r = match mode {
            Some(flags) => Registry::open_with(home, flags),
            None => Registry::open_from_env(home),
        };
        r.map_err(|e| log::warn!("host strip: registry not read ({e:?})"))
            .ok()
    }

    /// The saved choices and the dev-folder apps, read now, with the ids read (the installed
    /// apps). An unreadable registry has none.
    fn read_apps(&mut self) -> (HostApps, BTreeSet<String>) {
        self.reads += 1;
        let Some(reg) = Self::open(&self.home, self.mode) else {
            return (HostApps::default(), BTreeSet::new());
        };
        let mut apps = HostApps {
            added: reg.ribbon_added(),
            ..HostApps::default()
        };
        for id in reg.inventory.modules.keys() {
            let start = reg.starts_with_hideout(id);
            if !start.is_empty() {
                apps.start_with.insert(id.clone(), start);
            }
            let kept: Vec<(String, String)> = reg
                .manifest(id)
                .map(|m| {
                    m.launches
                        .iter()
                        .filter(|l| l.hosted)
                        .map(|l| (l.id.clone(), words::row_name(l)))
                        .collect()
                })
                .unwrap_or_default();
            if !kept.is_empty() {
                apps.hosted.insert(id.clone(), kept);
            }
            let Some(dev) = reg.dev_folder_of(id) else {
                continue;
            };
            let exe = reg.permission_view(id).ok().map(|v| v.listing.exe_path);
            let folder = exe
                .as_deref()
                .and_then(|e| app_folder(Path::new(e), &dev))
                .unwrap_or(dev);
            apps.dev.insert(id.clone(), folder);
        }
        let ids = reg.inventory.modules.keys().cloned().collect();
        (apps, ids)
    }

    /// The last read, taken again when it is older than [`FRESH`], after a save, or when `ids`
    /// has an app it didn't cover.
    fn fresh_apps(&mut self, ids: &[String]) -> HostApps {
        if let Some((known, apps, at)) = &mut self.read {
            if at.elapsed() < FRESH && ids.iter().all(|i| known.contains(i)) {
                return apps.clone();
            }
        }
        let (apps, mut known) = self.read_apps();
        // Every id asked for before stays covered: two callers never take turns reading.
        if let Some((was, _, _)) = self.read.take() {
            known.extend(was);
        }
        known.extend(ids.iter().cloned());
        self.read = Some((known, apps.clone(), Instant::now()));
        apps
    }

    /// What the engine says of the entry, asked again only after a change it told of.
    fn engine_row(&mut self, id: &str, entry: &str) -> EngineRow {
        let now = self.changes.load(Ordering::Acquire);
        let k = (id.to_string(), entry.to_string());
        if let Some((at, row)) = self.views.get(&k) {
            if *at == now {
                return row.clone();
            }
        }
        if !self.kept(id, entry) {
            return EngineRow::default();
        }
        let Some(e) = &self.engine else {
            return EngineRow::default();
        };
        let mut row = e.view(id, entry);
        // A log once there stays there.
        row.has_log |= self.views.get(&k).is_some_and(|(_, r)| r.has_log);
        self.views.insert(k, (now, row.clone()));
        row
    }

    /// Makes `job` off the window's thread; its answer is taken on a later frame.
    fn spawn(&mut self, job: Job) {
        let (answer, answered) = mpsc::channel();
        let (home, mode, engine, wake) = (
            self.home.clone(),
            self.mode,
            self.engine.clone(),
            self.wake.clone(),
        );
        // Quitting waits for a save.
        let unfinished = matches!(job, Job::Save(_)).then(|| Unfinished::process().begin());
        let run = job.clone();
        let spawned = std::thread::Builder::new()
            .name(WRITER.into())
            .spawn(move || {
                let _unfinished = unfinished;
                let _wake = WakeOnDrop(wake);
                let answer = answer;
                let a = match run {
                    Job::Save(s) => Answer {
                        note: s.run(&home, mode, HUB_FILE_WAIT).0,
                    },
                    Job::Start(id, entry) => started(engine.as_deref(), |e| e.start(&id, &entry)),
                    Job::Restart(id, entry) => {
                        started(engine.as_deref(), |e| e.restart(&id, &entry))
                    }
                };
                let _ = answer.send(a);
            });
        match spawned {
            Ok(_) => self.waiting.push(Waiting { job, answered }),
            Err(e) => {
                log::warn!("host strip: no thread: {e}");
                self.say(&job, note(words::FAILED, true));
            }
        }
    }

    /// Puts `n` where `job`'s line goes.
    fn say(&mut self, job: &Job, n: Option<Note>) {
        let now = Instant::now();
        match job {
            Job::Save(Save::Ribbon { id, .. }) => match n {
                Some(n) => {
                    self.stage.insert(id.clone(), (n, now));
                }
                None => {
                    self.stage.remove(id);
                }
            },
            Job::Save(Save::StartWith { id, entry, .. })
            | Job::Start(id, entry)
            | Job::Restart(id, entry) => {
                let k = (id.clone(), entry.clone());
                match n {
                    Some(n) => {
                        self.rows.insert(k, (n, now));
                    }
                    None => {
                        self.rows.remove(&k);
                    }
                }
            }
        }
    }

    /// Takes the answers that have come.
    fn take_answers(&mut self) {
        let mut done = Vec::new();
        self.waiting.retain(|w| match w.answered.try_recv() {
            Ok(a) => {
                done.push((w.job.clone(), a.note));
                false
            }
            Err(TryRecvError::Empty) => true,
            // The thread died with no answer: nothing is claimed.
            Err(TryRecvError::Disconnected) => {
                done.push((w.job.clone(), note(words::FAILED, true)));
                false
            }
        });
        for (job, n) in done {
            if matches!(job, Job::Save(_)) {
                // What the file says now, not what this hub thinks it wrote.
                self.read = None;
            }
            self.say(&job, n);
        }
    }

    fn busy_with(&self, job: &Job) -> bool {
        self.waiting.iter().any(|w| &w.job == job)
    }

    fn save(&mut self, save: Save) {
        // One save of a choice at a time: its control is off while one is on its way.
        if self
            .waiting
            .iter()
            .any(|w| matches!(&w.job, Job::Save(s) if s.same_choice(&save)))
        {
            return;
        }
        let job = Job::Save(save.clone());
        let (n, held) = save.run(&self.home, self.mode, Duration::ZERO);
        if held {
            self.say(&job, None);
            return self.spawn(job);
        }
        self.read = None;
        self.say(&job, n);
    }
}

/// A start's answer.
fn started(
    engine: Option<&dyn HostEngine>,
    go: impl FnOnce(&dyn HostEngine) -> Result<(), String>,
) -> Answer {
    match engine {
        None => Answer {
            note: note(words::START_LATER, true),
        },
        Some(e) => match go(e) {
            Ok(()) => Answer { note: None },
            Err(why) => Answer {
                note: note(why, true),
            },
        },
    }
}

impl Save {
    fn same_choice(&self, other: &Save) -> bool {
        match (self, other) {
            (Save::Ribbon { id: a, .. }, Save::Ribbon { id: b, .. }) => a == b,
            (
                Save::StartWith {
                    id: a, entry: x, ..
                },
                Save::StartWith {
                    id: b, entry: y, ..
                },
            ) => a == b && x == y,
            _ => false,
        }
    }

    /// Makes the save, waiting at most `wait` for a held settings file: (the line to say,
    /// whether a held file stopped it before anything was written). The two calls below are
    /// the only ones in Hideout that write either choice.
    fn run(&self, home: &Path, mode: Option<DevFlags>, wait: Duration) -> (Option<Note>, bool) {
        let Some(reg) = RegistryHost::open(home, mode) else {
            return (note(words::FAILED, true), false);
        };
        let mut reg = reg.with_hub_wait(wait);
        let (saved, busy_line, done) = match self {
            Save::Ribbon { id, on } => {
                let name = reg
                    .manifest(id)
                    .map(|m| m.name)
                    .unwrap_or_else(|| id.clone());
                let done = if *on {
                    words::on_ribbon(&name)
                } else {
                    words::in_progress_again(&name)
                };
                (
                    reg.set_ribbon_added(id, *on),
                    words::ribbon_busy(&name),
                    note(done, false),
                )
            }
            Save::StartWith { id, entry, on } => (
                reg.set_start_with_hideout(id, entry, *on),
                words::START_WITH_BUSY.to_string(),
                None,
            ),
        };
        match saved {
            Ok(()) => {
                log::info!("host strip: {self:?} saved for the user's click");
                (done, false)
            }
            Err(e) if busy(&e) => (note(busy_line, true), wait.is_zero()),
            Err(e) => {
                log::warn!("host strip: {self:?} not saved: {e:?}");
                let line = match e {
                    // The registry's own refusal says what to do next.
                    Failure::Io(io) if io.kind() == ErrorKind::InvalidInput => io.to_string(),
                    _ => words::FAILED.to_string(),
                };
                (note(line, true), false)
            }
        }
    }
}

/// The folder an app runs from, for its stage line: the nearest folder above its program,
/// inside the dev folder `dev`, that holds an app file, else the program's own folder.
fn app_folder(exe: &Path, dev: &str) -> Option<String> {
    let mut at = exe.parent()?;
    loop {
        let shown = at.display().to_string();
        if !path_within(dev, &shown) {
            break;
        }
        if at.join("module.toml").is_file() {
            return Some(shown);
        }
        match at.parent() {
            Some(p) => at = p,
            None => break,
        }
    }
    Some(exe.parent()?.display().to_string())
}

impl RegistryHost {
    /// Whether `entry` is a `hosted` entry of the installed app `id`, as the registry's current
    /// app file says (the last read): the only ids handed to the engine.
    fn kept(&mut self, id: &str, entry: &str) -> bool {
        if self.read.is_none() {
            self.fresh_apps(&[]);
        }
        self.read.as_ref().is_some_and(|(_, apps, _)| {
            apps.hosted
                .get(id)
                .is_some_and(|l| l.iter().any(|(e, _)| e == entry))
        })
    }
}

impl HostControl for RegistryHost {
    fn apps(&mut self, ids: &[String]) -> HostApps {
        self.take_answers();
        self.fresh_apps(ids)
    }

    fn notes(&mut self, id: &str) -> HostNotes {
        self.take_answers();
        let keep = |(n, at): &(Note, Instant)| n.error || at.elapsed() < NOTE_LIFE;
        self.stage.retain(|_, v| keep(v));
        self.rows.retain(|_, v| keep(v));
        let mut n = HostNotes {
            stage: self.stage.get(id).map(|(n, _)| n.clone()),
            ..HostNotes::default()
        };
        for ((app, entry), (note, _)) in &self.rows {
            if app == id {
                n.rows.insert(entry.clone(), note.clone());
            }
        }
        for w in &self.waiting {
            match &w.job {
                Job::Save(Save::Ribbon { id: a, .. }) if a == id => n.stage_saving = true,
                Job::Save(Save::StartWith { id: a, entry, .. }) if a == id => {
                    n.saving.insert(entry.clone());
                }
                _ => {}
            }
        }
        n
    }

    fn can_start(&self) -> bool {
        self.engine.is_some()
    }

    fn has_log(&mut self, id: &str, entry: &str) -> bool {
        self.engine_row(id, entry).has_log
    }

    fn refusal(&mut self, id: &str, entry: &str) -> Option<String> {
        self.engine_row(id, entry).refusal
    }

    fn log(&mut self, id: &str, entry: &str) -> Vec<String> {
        let now = self.changes.load(Ordering::Acquire);
        let k = (id.to_string(), entry.to_string());
        if let Some((at, lines)) = self.logs.get(&k) {
            if *at == now {
                return lines.clone();
            }
        }
        if !self.kept(id, entry) {
            return Vec::new();
        }
        let lines = self
            .engine
            .as_ref()
            .map(|e| e.log(id, entry))
            .unwrap_or_default();
        self.logs.insert(k, (now, lines.clone()));
        lines
    }

    fn phase_changed(&mut self, id: &str, entry: &str) {
        let k = (id.to_string(), entry.to_string());
        // A line a press on its way will leave still comes.
        let waiting = self.waiting.iter().any(|w| match &w.job {
            Job::Start(a, e) | Job::Restart(a, e) => a == id && e == entry,
            _ => false,
        });
        if !waiting {
            self.rows.remove(&k);
        }
    }

    fn click(&mut self, c: HostClick) {
        self.take_answers();
        // Only an installed app's hosted entries, as the registry has them now, reach the
        // engine: never ids from facts, log text or an app's message.
        let entry_of = |c: &HostClick| match c {
            HostClick::Start { id, entry }
            | HostClick::Stop { id, entry }
            | HostClick::Restart { id, entry }
            | HostClick::OpenLogFile { id, entry } => Some((id.clone(), entry.clone())),
            _ => None,
        };
        if let Some((id, entry)) = entry_of(&c) {
            if !self.kept(&id, &entry) {
                log::warn!("host strip: {id}: {entry} is not an entry Hideout keeps: ignored");
                return;
            }
        }
        match c {
            HostClick::AddToRibbon(id) => self.save(Save::Ribbon { id, on: true }),
            HostClick::MoveToInProgress(id) => self.save(Save::Ribbon { id, on: false }),
            HostClick::StartWith { id, entry, on } => self.save(Save::StartWith { id, entry, on }),
            HostClick::Start { id, entry } => {
                let job = Job::Start(id, entry);
                // A second press while one is on its way is the same press.
                if !self.busy_with(&job) {
                    self.say(&job, None);
                    self.spawn(job);
                }
            }
            HostClick::Restart { id, entry } => {
                let job = Job::Restart(id, entry);
                if !self.busy_with(&job) {
                    self.say(&job, None);
                    self.spawn(job);
                }
            }
            HostClick::Stop { id, entry } => {
                self.say(&Job::Start(id.clone(), entry.clone()), None);
                if let Some(e) = &self.engine {
                    e.stop(&id, &entry);
                }
            }
            HostClick::OpenLogFile { id, entry } => {
                // The engine's own name for the file, never anything from the log's text.
                let Some(path) = self.engine.as_ref().map(|e| e.log_path(&id, &entry)) else {
                    return;
                };
                let job = Job::Start(id, entry);
                if !path.is_file() {
                    self.say(&job, note(words::NO_LOG_FILE, false));
                } else if !self.opener.file(&path) {
                    self.say(&job, note(words::OPEN_LOG_FAILED, true));
                }
            }
            HostClick::OpenApps => self.opener.apps_page(),
        }
    }

    fn open_address(&mut self, id: &str, entry: &str, a: &LaunchAddress) {
        if !self.opener.address(a) {
            let job = Job::Start(id.to_string(), entry.to_string());
            self.say(&job, note(words::OPEN_ADDRESS_FAILED, true));
        }
    }

    fn on_answer(&mut self, wake: Waker) {
        if let Some(e) = &self.engine {
            // Only counts the change and asks for a frame: it never calls back into the engine.
            let (changes, then) = (self.changes.clone(), wake.clone());
            e.set_waker(Arc::new(move || {
                changes.fetch_add(1, Ordering::AcqRel);
                then();
            }));
        }
        self.wake = wake;
    }
}

/// One [`RegistryHost`] for the strip and the Apps page's row menus, on the window's thread.
#[derive(Clone)]
pub struct SharedHost(std::rc::Rc<std::cell::RefCell<RegistryHost>>);

impl SharedHost {
    pub fn new(h: RegistryHost) -> Self {
        Self(std::rc::Rc::new(std::cell::RefCell::new(h)))
    }
}

impl HostControl for SharedHost {
    fn apps(&mut self, ids: &[String]) -> HostApps {
        self.0.borrow_mut().apps(ids)
    }
    fn notes(&mut self, id: &str) -> HostNotes {
        self.0.borrow_mut().notes(id)
    }
    fn can_start(&self) -> bool {
        self.0.borrow().can_start()
    }
    fn has_log(&mut self, id: &str, entry: &str) -> bool {
        self.0.borrow_mut().has_log(id, entry)
    }
    fn refusal(&mut self, id: &str, entry: &str) -> Option<String> {
        self.0.borrow_mut().refusal(id, entry)
    }
    fn phase_changed(&mut self, id: &str, entry: &str) {
        self.0.borrow_mut().phase_changed(id, entry)
    }
    fn log(&mut self, id: &str, entry: &str) -> Vec<String> {
        self.0.borrow_mut().log(id, entry)
    }
    fn click(&mut self, c: HostClick) {
        self.0.borrow_mut().click(c)
    }
    fn open_address(&mut self, id: &str, entry: &str, a: &LaunchAddress) {
        self.0.borrow_mut().open_address(id, entry, a)
    }
    fn on_answer(&mut self, wake: Waker) {
        self.0.borrow_mut().on_answer(wake)
    }
}

/// The ids in `notes` with a line, for tests.
#[cfg(test)]
fn row_lines(n: &HostNotes) -> std::collections::BTreeSet<String> {
    n.rows.values().map(|n| n.text.clone()).collect()
}

#[cfg(test)]
#[path = "host_ui_tests.rs"]
mod tests;
