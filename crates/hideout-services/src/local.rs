// SPDX-License-Identifier: MIT
//! Local services (contract §8.13, v1.39): the hub starts a program on this PC that an app uses
//! but doesn't own, such as a model server, and stops it only if it started it.
//!
//! - **Only what the app declared.** The router checked the call: the caller is an app, the
//!   service is one of its manifest's `[[local_service]]`, and the user allowed
//!   `local.service:<id>`. The params are `{module, service}`, `service` the declaration
//!   itself, so nothing here reads a manifest and the app never names a program.
//! - **Outside every job.** Each command starts apart from the hub and every app's job, hidden,
//!   with no handle inherited ([`Runner::spawn`]; the hub's runner is the supervisor's
//!   `spawn_out_of_jobs`, which lets a start run unless a job would end it with the hub). The hub never waits on the program beyond the start's time limit.
//! - **Running already means not ours.** A start first asks the `health` address once. When it
//!   answers, nothing runs and the answer is `running`; `ours` is true only while the hub's
//!   record says it started it.
//! - **The record.** Before the first start command the hub writes `(module, service)` into
//!   `local-services.json` in its folder, with the boot it was written in, so a hub restart still
//!   knows and a reboot forgets. Once the service answers, the line names the process listening
//!   on its port: pid and creation time. A start that never answered within `start_s` runs the
//!   stop commands (what it started is the hub's) and takes its line out; with `stop = "end"`,
//!   which has none, it ends the programs it spawned instead ([`LocalServices::end_roots`]). A
//!   stop removes the line before its commands run.
//! - **Stop only what the hub started.** `local.service.stop` runs only while the record's
//!   process is the one answering. Without the record, with the service down, or with another
//!   process answering, nothing runs, a stale line goes, and the answer says `ours: false`.
//! - **Ending the process (v1.47, `stop = "end"`).** A service with no stop command is stopped
//!   by ending the one process the record names, by [`LocalServices::claim_stop`]'s rules (the
//!   hub's line, from this boot, the recorded process still the one answering) and four more
//!   checks right before: the line holds a pid, a creation time and the program path it ran
//!   (a line without them ends nothing); that program is outside `%SystemRoot%` and the folders
//!   an app can write; the port's listener is the recorded one once more; and
//!   [`Runner::end`] ends it only after reading the same creation time and program from the open
//!   handle. Never by name, port or tree. Then it waits, within `stop_s`, for the port to close;
//!   a service still answering is told as `failed` and its line comes back.
//! - **No program an app can write.** At start and stop each program's real path must be
//!   outside the hub's folder (every app's `settings\` and `data\`) and
//!   `%LOCALAPPDATA%\Packages` (app containers); the manifest already refuses shells.
//! - **Stopping with the app (v1.44).** A service whose manifest says `stop_with_app` is stopped
//!   when Hideout quits ([`LocalServices::stop_with_app`]): only what the record says the hub
//!   started, by the same rules and the same commands as `local.service.stop` (one shared
//!   [`LocalServices::claim_stop`] and [`LocalServices::run_stop_within`]), in parallel, each
//!   within its `stop_s` and the quit's own limit. The quit never waits past that limit: a
//!   service that doesn't stop in time, or still answers afterwards, is one log line and its
//!   record line is put back so the next start sees it. A hub that crashes stops nothing.
//! - **A quit during a start (#2102).** A start still under way after half the quit's time is
//!   taken over: it spawns nothing more, and the quit cleans up as a timed-out start does (ends
//!   the programs it spawned, or runs the stop commands). No start of that service follows.
//! - **Bounded, no polling.** A start answers within the call's limit: `running` after one
//!   health read, or `starting`; then it waits for each command to end or the service to
//!   answer, asking `health` at growing gaps (250 ms up to 2 s) until `start_s`, and tells the
//!   caller once with `local.service.state`. A stop answers `stopping` and tells `stopped` the
//!   same way, bounded by `stop_s`. Nothing runs between calls.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use hideout_contract::local_service::{expand_program, LocalService};
use hideout_contract::module::LaunchAddress;
use hideout_contract::services::{
    LocalServiceState, LocalServiceStatus, LOCAL_SERVICE_START, LOCAL_SERVICE_STATE,
    LOCAL_SERVICE_STOP, NET_BACKLOG_BYTES,
};
use hideout_router::server::Sink;
use hideout_router::{ConnId, ServiceCall, ServiceError};
use serde::Deserialize;
use serde_json::{json, Value};

/// The one health read before a start decides, and each read while it waits.
pub const HEALTH_READ: Duration = Duration::from_secs(3);
/// The first and the longest gap between health reads while a start waits.
pub const FIRST_GAP: Duration = Duration::from_millis(250);
pub const LONGEST_GAP: Duration = Duration::from_secs(2);
/// The one health read that tells a quit whether a service went down.
const QUIT_READ: Duration = Duration::from_secs(1);
/// Two boot readings this close (FILETIME units, 2 minutes) are one boot.
const SAME_BOOT: u64 = 2 * 60 * 10_000_000;
/// The record file, in the hub's folder.
pub const RECORD_FILE: &str = "local-services.json";

/// A command the runner started.
pub trait Started: Send {
    /// Waits at most `limit` for it to end; its exit code once it has.
    fn wait(&mut self, limit: Duration) -> Option<i64>;
    /// (v1.47) The process the runner started, as its pid and creation time, read when it was
    /// started; None when the runner can't say.
    fn identity(&self) -> Option<Owner> {
        None
    }
}

/// Everything a local service does outside the hub: the hub's real one, a recorder in tests.
pub trait Runner: Send + Sync + 'static {
    /// One of the hub's environment variables (for `%USERPROFILE%\...` programs).
    fn var(&self, name: &str) -> Option<String>;
    /// Whether `program` is a file on this PC.
    fn exists(&self, program: &Path) -> bool;
    /// Starts `program` with `args` apart from every job, hidden, inheriting nothing.
    fn spawn(&self, program: &Path, args: &[String]) -> io::Result<Box<dyn Started>>;
    /// One GET of `address`: true on a 2xx answer within `limit`.
    fn healthy(&self, address: &LaunchAddress, limit: Duration) -> bool;
    /// Waits `d` (a fake clock in tests).
    fn pause(&self, d: Duration);
    fn now(&self) -> Instant;
    /// When this PC started (a FILETIME), so a record from an earlier boot is dropped.
    fn boot(&self) -> u64;
    /// The process listening on `address`'s port on this PC, with its creation time: what the
    /// record ties "the hub started it" to. None when it can't be read.
    fn port_owner(&self, address: &LaunchAddress) -> Option<Owner>;
    /// `path` with every link and `..` resolved, for the folder check; None when it can't be.
    fn canonical(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }
    /// (v1.47) The full path of the program process `pid` runs, as Windows names it; None when it
    /// can't be read. The record keeps it beside the pid and creation time, so a process that
    /// took a pid over is told apart by what it runs too.
    fn image_of(&self, _pid: u32) -> Option<String> {
        None
    }
    /// (v1.47) Whether process `pid` is `root` itself or one of its descendants: walking parent
    /// pids up from `pid`, `root.pid` is reached, and the process with that pid was started at
    /// `root.created` (a pid used again by another program is not the root). A parent that has
    /// ended breaks the chain: false.
    /// Used so that `stop = "end"` records only a listener the hub's own start brought up.
    fn descends_from(&self, _pid: u32, _root: &Owner) -> bool {
        false
    }
    /// (v1.47) Ends the one process `owner` names, and only that one: the runner opens the pid,
    /// reads the creation time and the program path from the open handle (so the pid cannot be
    /// handed to another program between the reads and the end), and ends it only if both are
    /// what the record says (the path compared without regard to case). It waits at most `wait`
    /// for the process to be gone. A runner that cannot do this refuses; it never ends by name,
    /// by port or by tree.
    fn end(&self, _owner: &Owner, _image: &str, _wait: Duration) -> End {
        End::Failed("this runner cannot end a process".into())
    }
}

/// What [`Runner::end`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The process was the one named and it is gone.
    Ended,
    /// There is no such process any more (it ended by itself, or the pid is free): nothing was
    /// ended.
    Gone,
    /// The pid belongs to a process that is not the one named (another creation time or
    /// program): nothing was ended.
    NotThat,
    /// It could not be opened, read or ended (the words are for the log): nothing more was done.
    Failed(String),
}

/// What the record keeps for a service the hub started: the process that answered for it (None
/// while its start runs), the program it runs (v1.47, read when the line was written) and the
/// boot the line was made in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Held {
    owner: Option<Owner>,
    image: Option<String>,
    boot: u64,
}

/// The process that answered for a service the hub started: its pid and creation time (a
/// FILETIME), so a pid used again by another program never counts as the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Owner {
    pub pid: u32,
    pub created: u64,
}

/// Why a program is refused at start and stop although the manifest allowed it: its real path
/// is in a folder an app can write.
pub const APP_WRITABLE: &str = "the program is in a folder an app can write";
/// Why a program is refused: its real path is under `%SystemRoot%`, whose programs can start
/// any other from their arguments.
pub const SYSTEM_FOLDER: &str = "the program is in Windows' own folder";
/// Why a program is refused: its real path, links resolved, can't be read.
pub const UNRESOLVED: &str = "the program's real path can't be read";

/// A program a start spawned: its identity when spawned, and the program it runs read then.
#[derive(Clone, Debug)]
struct Root {
    owner: Owner,
    image: Option<String>,
}

/// How a start's commands ran.
#[derive(Debug, PartialEq, Eq)]
enum StartRan {
    /// The service answered by the deadline.
    Up,
    /// Every command started, and the service didn't answer by the deadline.
    Down,
    /// A command didn't start (`why`); `any`: an earlier one did.
    NotStarted { why: String, any: bool },
    /// A quit took the start over ([`LocalServices::quit_one`]): nothing more is this
    /// thread's to do.
    Quit,
}

/// A start under way, as far as a quit needs it (#2102). Whoever takes it out of
/// [`State::starting`], or sets `settling`, cleans up after it; never both.
#[derive(Default)]
struct Starting {
    /// The programs spawned so far, with the identity read at each spawn.
    roots: Vec<Root>,
    /// A command has been spawned.
    spawned: bool,
    /// A command was spawned whose identity couldn't be read, so no root names it.
    unnamed: bool,
    /// A command is being spawned right now: a quit waits for it, to learn its identity.
    spawning: bool,
    /// The commands are over: the start records or cleans up itself, and a quit waits.
    settling: bool,
}

#[derive(Deserialize)]
struct Params {
    module: String,
    service: LocalService,
}

type Key = (String, String);

#[derive(Default)]
struct State {
    /// What the hub started, as the record file says, with the process that answered for it
    /// (None while its start runs).
    ours: BTreeMap<Key, Held>,
    /// Starts and stops under way, with the connections to tell when they end.
    busy: HashMap<Key, (Busy, Vec<ConnId>)>,
    /// The starts under way that are still theirs to finish.
    starting: HashMap<Key, Starting>,
    /// Services a quit has dealt with or is dealing with: they are not started again.
    quitting: HashSet<Key>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Starting,
    Stopping,
}

struct Inner {
    runner: Arc<dyn Runner>,
    record: PathBuf,
    state: Mutex<State>,
    /// The hub's sink, kept from the first call: how a quit tells whoever waits for a start.
    sink: OnceLock<Sink>,
    /// Told whenever a start or stop under way ends, so a quit can wait for a start.
    idle: std::sync::Condvar,
}

/// The hub's local services. Cheap to clone.
#[derive(Clone)]
pub struct LocalServices(Arc<Inner>);

/// One line of the record: what the hub started, and the process that answered for it.
#[derive(serde::Serialize, Deserialize)]
struct Line {
    module: String,
    service: String,
    #[serde(default)]
    owner: Option<Owner>,
    /// (v1.47) The program the owner runs; with `owner` and `boot`, what `stop = "end"` checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<String>,
    /// (v1.47) The boot this line was made in (0 in a line from before: the file's).
    #[serde(default)]
    boot: u64,
}

/// What the record file holds.
#[derive(serde::Serialize, Deserialize, Default)]
struct Record {
    #[serde(default)]
    boot: u64,
    #[serde(default)]
    started: Vec<Line>,
}

fn read_record(path: &Path, boot: u64) -> BTreeMap<Key, Held> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    match serde_json::from_str::<Record>(&text) {
        // The boot is worked out from the clock and the time up, so two reads of one boot
        // differ by a little: within two minutes is the same boot.
        Ok(r) if r.boot.abs_diff(boot) < SAME_BOOT => r
            .started
            .into_iter()
            .map(|l| {
                let held = Held {
                    owner: l.owner,
                    image: l.image,
                    boot: if l.boot == 0 { r.boot } else { l.boot },
                };
                ((l.module, l.service), held)
            })
            .collect(),
        Ok(_) => {
            log::info!("local services: the record is from an earlier boot; nothing is ours");
            BTreeMap::new()
        }
        Err(e) => {
            log::warn!(
                "local services: {} unreadable ({e}); nothing is ours",
                path.display()
            );
            BTreeMap::new()
        }
    }
}

fn write_record(path: &Path, boot: u64, ours: &BTreeMap<Key, Held>) {
    let r = Record {
        boot,
        started: ours
            .iter()
            .map(|((module, service), held)| Line {
                module: module.clone(),
                service: service.clone(),
                owner: held.owner,
                image: held.image.clone(),
                boot: held.boot,
            })
            .collect(),
    };
    let written = serde_json::to_vec_pretty(&r)
        .map_err(io::Error::other)
        .and_then(|b| hideout_acl::write_replace(path, &b));
    if let Err(e) = written {
        log::warn!(
            "local services: record not written to {}: {e}",
            path.display()
        );
    }
}

fn state(service: &str, state: LocalServiceStatus, ours: bool, reason: Option<String>) -> Value {
    serde_json::to_value(LocalServiceState {
        service: service.into(),
        state,
        ours,
        reason,
    })
    .expect("serializable")
}

impl LocalServices {
    /// The hub's local services, with the record at `record` (the hub folder's
    /// [`RECORD_FILE`]); a record from another boot is dropped.
    pub fn new(runner: Arc<dyn Runner>, record: PathBuf) -> LocalServices {
        let ours = read_record(&record, runner.boot());
        LocalServices(Arc::new(Inner {
            runner,
            record,
            state: Mutex::new(State {
                ours,
                busy: HashMap::new(),
                starting: HashMap::new(),
                quitting: HashSet::new(),
            }),
            sink: OnceLock::new(),
            idle: std::sync::Condvar::new(),
        }))
    }

    /// Whether the hub's record says it started `service` for `module`.
    pub fn ours(&self, module: &str, service: &str) -> bool {
        let st = self.0.state.lock().unwrap();
        st.ours
            .contains_key(&(module.to_string(), service.to_string()))
    }

    /// Whether the record's line for `key` still names the process answering at `address`:
    /// the same pid with the same creation time. When it doesn't (or the owner can't be read,
    /// or the line has no owner), the line goes: the hub no longer knows it started what
    /// answers there now.
    fn still_ours(&self, key: &Key, address: &LaunchAddress, name: &str) -> bool {
        let mut st = self.0.state.lock().unwrap();
        let Some(recorded) = st.ours.get(key).map(|h| h.owner) else {
            return false;
        };
        let now = self.0.runner.port_owner(address);
        if recorded.is_some() && recorded == now {
            return true;
        }
        log::info!(
            "local services: {name}: what answers now ({now:?}) isn't what Hideout started \
             ({recorded:?}); the record line goes"
        );
        st.ours.remove(key);
        self.save(&st);
        false
    }

    /// A command's program, expanded, on this PC, its real path (links resolved) readable, and
    /// that path not under `%SystemRoot%` nor in a folder an app can write: the hub's own (every
    /// app's `settings\` and `data\` are there) or `%LOCALAPPDATA%\Packages` (app containers).
    fn program(&self, written: &str) -> Result<PathBuf, String> {
        let r = &self.0.runner;
        let program = expand_program(written, &|n| r.var(n))
            .map(PathBuf::from)
            .filter(|pth| r.exists(pth))
            .ok_or_else(|| format!("{written} isn't on this PC"))?;
        self.real_path_ok(&program)?;
        Ok(program)
    }

    /// The folder rules of [`Self::program`] for `program`'s real path: readable, not under
    /// `%SystemRoot%`, not in a folder an app can write. The same rules hold for the program a
    /// `stop = "end"` is about to end.
    fn real_path_ok(&self, program: &Path) -> Result<(), String> {
        let r = &self.0.runner;
        let plain = |p: &Path| {
            let s = hideout_contract::path::strip_verbatim(&p.to_string_lossy()).to_lowercase();
            s.trim_end_matches('\\').to_string()
        };
        // A path that can't be resolved is never run as written: a link could lead anywhere.
        let real = plain(
            &r.canonical(program)
                .ok_or_else(|| format!("{UNRESOLVED} ({})", program.display()))?,
        );
        let system = r.var("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let system = Path::new(&system);
        let system = plain(&r.canonical(system).unwrap_or_else(|| system.to_path_buf()));
        if !system.is_empty() && real.starts_with(&format!("{system}\\")) {
            return Err(format!("{SYSTEM_FOLDER} ({})", program.display()));
        }
        let mut kept: Vec<String> = Vec::new();
        if let Some(home) = self.0.record.parent() {
            kept.push(plain(
                &r.canonical(home).unwrap_or_else(|| home.to_path_buf()),
            ));
        }
        if let Some(local) = r.var("LOCALAPPDATA") {
            let packages = Path::new(&local).join("Packages");
            kept.push(plain(&r.canonical(&packages).unwrap_or(packages)));
        }
        if kept
            .iter()
            .any(|k| !k.is_empty() && real.starts_with(&format!("{k}\\")))
        {
            return Err(format!("{APP_WRITABLE} ({})", program.display()));
        }
        Ok(())
    }

    fn save(&self, st: &State) {
        write_record(&self.0.record, self.0.runner.boot(), &st.ours);
    }

    /// A checked `local.service.start` or `.stop`. The answer comes from a thread of its own.
    pub fn call(&self, call: ServiceCall, sink: &Sink) {
        let p: Params = match serde_json::from_value(call.params.clone()) {
            Ok(p) => p,
            Err(e) => {
                sink.answer(
                    call.call,
                    Err(ServiceError::new(-32602, "", format!("local.service: {e}"))),
                );
                return;
            }
        };
        let me = self.clone();
        let _ = self.0.sink.set(sink.clone());
        let sink = sink.clone();
        let method = call.method.clone();
        log::info!(
            "local services: {} asks {method} {}",
            call.caller,
            p.service.id
        );
        let spawned = std::thread::Builder::new()
            .name("local-service".into())
            .spawn(move || {
                let tell = |conns: Vec<ConnId>, v: Value| {
                    for c in conns {
                        sink.event(c, LOCAL_SERVICE_STATE, v.clone(), NET_BACKLOG_BYTES);
                    }
                };
                let answer = |v: Value| {
                    sink.answer(call.call, Ok(v));
                };
                match method.as_str() {
                    LOCAL_SERVICE_START => me.start(&p, call.conn, &answer, &tell),
                    LOCAL_SERVICE_STOP => me.stop(&p, call.conn, &answer, &tell),
                    m => {
                        sink.answer(
                            call.call,
                            Err(ServiceError::new(-32601, "", format!("{m}: not served"))),
                        );
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("local services: no thread for a call: {e}");
        }
    }

    /// A connection ended: it is told nothing more.
    pub fn gone(&self, conn: ConnId) {
        let mut st = self.0.state.lock().unwrap();
        for (_, conns) in st.busy.values_mut() {
            conns.retain(|c| *c != conn);
        }
    }

    /// `local.service.start` (§8.13): `running` when it answers already (ours only by the
    /// record); `starting` while another start of it runs (the caller is told when it ends);
    /// else the record is written, the commands run, `starting` is answered and
    /// `local.service.state` follows with `running` or `failed`.
    fn start(
        &self,
        p: &Params,
        conn: ConnId,
        answer: &dyn Fn(Value),
        tell: &dyn Fn(Vec<ConnId>, Value),
    ) {
        let s = &p.service;
        let key: Key = (p.module.clone(), s.id.clone());
        let r = &self.0.runner;
        let Some(address) = s.health_address() else {
            answer(state(
                &s.id,
                LocalServiceStatus::Failed,
                false,
                Some("no health address".into()),
            ));
            return;
        };
        {
            let mut st = self.0.state.lock().unwrap();
            if let Some((busy, conns)) = st.busy.get_mut(&key) {
                if !conns.contains(&conn) {
                    conns.push(conn);
                }
                let (now, why) = match busy {
                    Busy::Starting => (LocalServiceStatus::Starting, "it is starting"),
                    Busy::Stopping => (
                        LocalServiceStatus::Starting,
                        "it is stopping; start it again after",
                    ),
                };
                answer(state(&s.id, now, true, Some(why.into())));
                return;
            }
        }
        if r.healthy(&address, HEALTH_READ) {
            // Ours only while the record's process is the one answering now.
            let ours = self.still_ours(&key, &address, &s.name);
            log::info!("local services: {} answers already (ours: {ours})", s.name);
            answer(state(&s.id, LocalServiceStatus::Running, ours, None));
            return;
        }
        // Down: whatever answered before is gone; a line of the record for it is stale.
        {
            let mut st = self.0.state.lock().unwrap();
            if st.ours.remove(&key).is_some() {
                self.save(&st);
            }
        }
        let programs: Result<Vec<(PathBuf, Vec<String>)>, String> = s
            .start
            .iter()
            .map(|c| Ok((self.program(&c[0])?, c[1..].to_vec())))
            .collect();
        let programs = match programs {
            Ok(p) => p,
            Err(why) => {
                log::info!("local services: {} not started: {why}", s.name);
                answer(state(&s.id, LocalServiceStatus::Failed, false, Some(why)));
                return;
            }
        };
        {
            let mut st = self.0.state.lock().unwrap();
            if st.busy.contains_key(&key) {
                drop(st);
                return self.start(p, conn, answer, tell);
            }
            if st.quitting.contains(&key) {
                drop(st);
                let why = Some("Hideout is quitting".into());
                answer(state(&s.id, LocalServiceStatus::Failed, false, why));
                return;
            }
            st.busy.insert(key.clone(), (Busy::Starting, vec![conn]));
            st.starting.insert(key.clone(), Starting::default());
            st.ours.insert(
                key.clone(),
                Held {
                    boot: r.boot(),
                    ..Held::default()
                },
            );
            self.save(&st);
        }
        answer(state(&s.id, LocalServiceStatus::Starting, true, None));
        let deadline = r.now() + Duration::from_secs(u64::from(s.start_s));
        let ran = self.run_start(&key, s, &address, &programs, deadline);
        // From here this thread records or cleans up, unless a quit took the start over.
        let roots = match self.0.state.lock().unwrap().starting.get_mut(&key) {
            Some(starting) => {
                starting.settling = true;
                starting.roots.clone()
            }
            None => return,
        };
        let up = ran == StartRan::Up;
        // What answers now is what the hub started (nothing answered before it began).
        let mut owner = if up { r.port_owner(&address) } else { None };
        // (v1.47) For `stop = "end"`, whose only way to stop it is to end this process: what
        // listens must be a program the hub started or one that program started (a Python
        // virtual environment's launcher starts the interpreter that listens). Anything else
        // is not recorded, so nothing is ended for it later.
        if let (true, Some(o)) = (s.stop.ends_process(), owner) {
            if !roots.iter().any(|root| r.descends_from(o.pid, &root.owner)) {
                log::warn!(
                    "local services: {}: what answers (pid {}) is not a program Hideout started or \
                     one that program started; it is not recorded",
                    s.name,
                    o.pid
                );
                owner = None;
            }
        }
        // Its commands may have left programs running: the hub's, so it stops them. When not
        // even the first command started, nothing of the hub's runs and nothing is stopped.
        let started_any = !matches!(ran, StartRan::NotStarted { any: false, .. });
        if !up && started_any {
            if s.stop.ends_process() {
                // (#2035) No process answers, so none is recorded; but the programs this start
                // spawned are known by their own identity, read when each was spawned.
                self.end_roots(s, &roots, Duration::from_secs(u64::from(s.stop_s)));
            } else {
                let _ = self.run_stop(s, None);
            }
        }
        let mut st = self.0.state.lock().unwrap();
        st.starting.remove(&key);
        let conns = st.busy.remove(&key).map(|(_, c)| c).unwrap_or_default();
        self.0.idle.notify_all();
        // (v1.47) The program that answers, kept with its pid and creation time.
        let image = owner.and_then(|o| r.image_of(o.pid));
        let told = match (up, owner) {
            (true, Some(owner)) => {
                log::info!("local services: {} is up (pid {})", s.name, owner.pid);
                st.ours.insert(
                    key.clone(),
                    Held {
                        owner: Some(owner),
                        image,
                        boot: r.boot(),
                    },
                );
                self.save(&st);
                state(&s.id, LocalServiceStatus::Running, true, None)
            }
            (true, None) => {
                // Without the process that answers, a later stop couldn't tell it from
                // somebody else's: the hub never stops it.
                log::warn!(
                    "local services: {} is up, but what answers can't be read; Hideout won't \
                     stop it",
                    s.name
                );
                st.ours.remove(&key);
                self.save(&st);
                state(&s.id, LocalServiceStatus::Running, false, None)
            }
            (false, _) => {
                st.ours.remove(&key);
                self.save(&st);
                // The real cause: a command that didn't start is said as such, never as a
                // service that didn't answer in time.
                let why = match ran {
                    StartRan::NotStarted { why, .. } => why,
                    _ => format!("{} didn't answer within {} s", s.name, s.start_s),
                };
                log::warn!("local services: {} not started: {why}", s.name);
                state(&s.id, LocalServiceStatus::Failed, false, Some(why))
            }
        };
        drop(st);
        tell(conns, told);
    }

    /// Stops the service within `stop_s`: its stop commands in order, or (`stop = "end"`) the one
    /// process the claim names. `claim` is None where no process was recorded (a start that never
    /// answered): a `stop = "end"` then ends nothing here; a failed start ends what it spawned by
    /// [`Self::end_roots`] instead.
    fn run_stop(&self, s: &LocalService, claim: Option<&Claim>) -> bool {
        self.run_stop_within(s, Duration::from_secs(u64::from(s.stop_s)), claim)
    }

    /// [`Self::run_stop`] within `limit` together (a quit's, never past `stop_s`). A program that
    /// isn't there, or is in a folder an app can write, is skipped.
    /// For `stop = "end"` the answer is whether the service stopped answering; commands give true
    /// (as they always did: what they did is not judged here).
    fn run_stop_within(&self, s: &LocalService, limit: Duration, claim: Option<&Claim>) -> bool {
        let r = &self.0.runner;
        if s.stop.ends_process() {
            return match claim {
                Some(claim) => self.end_started(s, claim, limit),
                None => {
                    log::info!(
                        "local services: {}: no process is recorded for it, so none is ended",
                        s.name
                    );
                    false
                }
            };
        }
        let deadline = r.now() + limit;
        for c in s.stop.commands() {
            let left = deadline.saturating_duration_since(r.now());
            if left.is_zero() {
                break;
            }
            let program = match self.program(&c[0]) {
                Ok(p) => p,
                Err(why) => {
                    log::warn!("local services: {}: stop skipped: {why}", s.name);
                    continue;
                }
            };
            match r.spawn(&program, &c[1..]) {
                Ok(mut child) => {
                    let code = child.wait(left);
                    log::info!(
                        "local services: {}: stop {} ended ({code:?})",
                        s.name,
                        program.display()
                    );
                }
                Err(e) => log::warn!("local services: {}: stop didn't start: {e}", s.name),
            }
        }
        true
    }

    /// Runs the start commands in order, each until it ends or the service answers, then
    /// waits for the service: whether it answered by `deadline`, or which command didn't start.
    /// Ends early, spawning nothing more, once a quit has taken the start over.
    fn run_start(
        &self,
        key: &Key,
        s: &LocalService,
        address: &LaunchAddress,
        programs: &[(PathBuf, Vec<String>)],
        deadline: Instant,
    ) -> StartRan {
        let r = &self.0.runner;
        let left = || deadline.saturating_duration_since(r.now());
        let answered = |up: bool| if up { StartRan::Up } else { StartRan::Down };
        let mut gap = FIRST_GAP;
        let taken = || !self.0.state.lock().unwrap().starting.contains_key(key);
        for (n, (program, args)) in programs.iter().enumerate() {
            match self.0.state.lock().unwrap().starting.get_mut(key) {
                Some(starting) => starting.spawning = true,
                None => return StartRan::Quit,
            }
            let spawned = r.spawn(program, args);
            // The program is read right now, with the identity, so the two belong together.
            let root = spawned
                .as_ref()
                .ok()
                .and_then(|c| c.identity())
                .map(|owner| Root {
                    owner,
                    image: r.image_of(owner.pid),
                });
            let late = {
                let mut st = self.0.state.lock().unwrap();
                let late = match st.starting.get_mut(key) {
                    Some(starting) => {
                        starting.spawning = false;
                        starting.spawned |= spawned.is_ok();
                        starting.unnamed |= spawned.is_ok() && root.is_none();
                        starting.roots.extend(root.clone());
                        false
                    }
                    None => true,
                };
                self.0.idle.notify_all();
                late
            };
            if late {
                // The quit gave up waiting for this spawn: what it brought is cleaned up here.
                if spawned.is_ok() {
                    self.clean_up_start(s, root.as_slice(), Duration::from_secs(s.stop_s.into()));
                }
                return StartRan::Quit;
            }
            let mut child = match spawned {
                Ok(c) => c,
                Err(e) => {
                    let why = format!("{} didn't start: {e}", program.display());
                    log::warn!("local services: {}: {why}", s.name);
                    return StartRan::NotStarted { why, any: n > 0 };
                }
            };
            loop {
                if taken() {
                    return StartRan::Quit;
                }
                if left().is_zero() {
                    return answered(r.healthy(address, HEALTH_READ));
                }
                if let Some(code) = child.wait(gap.min(left())) {
                    log::info!(
                        "local services: {}: {} ended ({code})",
                        s.name,
                        program.display()
                    );
                    break;
                }
                if r.healthy(
                    address,
                    HEALTH_READ.min(left().max(Duration::from_millis(1))),
                ) {
                    return StartRan::Up;
                }
                gap = (gap * 2).min(LONGEST_GAP);
            }
        }
        loop {
            if taken() {
                return StartRan::Quit;
            }
            if r.healthy(
                address,
                HEALTH_READ.min(left().max(Duration::from_millis(1))),
            ) {
                return StartRan::Up;
            }
            if left().is_zero() {
                return StartRan::Down;
            }
            r.pause(gap.min(left()));
            gap = (gap * 2).min(LONGEST_GAP);
        }
    }

    /// `local.service.stop` (§8.13): only with the hub's record, and only while the process the
    /// record names is the one answering. Then the record line goes, the answer is
    /// `stopping`, the stop commands run within `stop_s` and `local.service.state` says
    /// `stopped`. Otherwise nothing runs, a stale line goes, and the answer says `ours: false`.
    fn stop(
        &self,
        p: &Params,
        conn: ConnId,
        answer: &dyn Fn(Value),
        tell: &dyn Fn(Vec<ConnId>, Value),
    ) {
        let s = &p.service;
        let key: Key = (p.module.clone(), s.id.clone());
        {
            let mut st = self.0.state.lock().unwrap();
            match st.busy.get(&key) {
                Some((Busy::Starting, _)) => {
                    answer(state(
                        &s.id,
                        LocalServiceStatus::Starting,
                        true,
                        Some("it is still starting, so it was left running".into()),
                    ));
                    return;
                }
                Some((Busy::Stopping, _)) => {
                    if let Some((_, c)) = st.busy.get_mut(&key) {
                        c.push(conn);
                    }
                    answer(state(&s.id, LocalServiceStatus::Stopped, true, None));
                    return;
                }
                None => {}
            }
        }
        let claim = match self.claim_stop(&key, s, conn, false) {
            Ok(claim) => claim,
            Err((status, why)) => {
                log::info!("local services: {} left as it is: {why}", s.name);
                return answer(state(&s.id, status, false, Some(why.into())));
            }
        };
        answer(state(
            &s.id,
            LocalServiceStatus::Stopped,
            true,
            Some("stopping".into()),
        ));
        let settled = self.run_stop(s, Some(&claim));
        let conns = {
            let mut st = self.0.state.lock().unwrap();
            let c = st.busy.remove(&key).map(|(_, c)| c).unwrap_or_default();
            if !settled {
                // (v1.47) A `stop = "end"` that left it answering: the line comes back, so the
                // next stop can try again. It is checked afresh then, as every stop is.
                st.ours.insert(
                    key.clone(),
                    Held {
                        owner: claim.owner,
                        image: claim.image.clone(),
                        boot: claim.boot,
                    },
                );
                self.save(&st);
            }
            self.0.idle.notify_all();
            c
        };
        if !settled {
            log::warn!("local services: {} was not ended; it still answers", s.name);
            let why = "Hideout couldn't end it, so it is still running".to_string();
            tell(
                conns,
                state(&s.id, LocalServiceStatus::Failed, true, Some(why)),
            );
            return;
        }
        log::info!("local services: {} stopped", s.name);
        tell(conns, state(&s.id, LocalServiceStatus::Stopped, true, None));
    }
}

impl LocalServices {
    /// The rules of a stop (§8.13), the same for the call and for a quit: only what the record
    /// says the hub started, only while the process the record names is the one answering. On
    /// `Ok` the service is marked stopping for `conn` and, for the call, its record line is
    /// taken out first (`keep_line` false). A quit passes `keep_line` true: the line stays on
    /// disk until the service is seen down, so a quit that runs out of time leaves it for the
    /// next Hideout. On `Err` nothing runs, and the status and words are what the call answers.
    /// (v1.47) For `stop = "end"` the claim also needs the whole identity of the process the hub
    /// recorded (pid, creation time, program) and the boot it was recorded in to be this boot's,
    /// else nothing is ended; the claim hands that identity to the end.
    fn claim_stop(
        &self,
        key: &Key,
        s: &LocalService,
        conn: ConnId,
        keep_line: bool,
    ) -> Result<Claim, (LocalServiceStatus, &'static str)> {
        let r = &self.0.runner;
        if !self.ours(&key.0, &s.id) {
            return Err((
                LocalServiceStatus::Running,
                "Hideout didn't start it, so it was left as it is",
            ));
        }
        let Some(address) = s.health_address() else {
            return Err((LocalServiceStatus::Failed, "no health address"));
        };
        if !r.healthy(&address, HEALTH_READ) {
            let mut st = self.0.state.lock().unwrap();
            st.ours.remove(key);
            self.save(&st);
            return Err((LocalServiceStatus::Stopped, "it isn't running"));
        }
        if !self.still_ours(key, &address, &s.name) {
            return Err((
                LocalServiceStatus::Running,
                "another program answers there now, so it was left as it is",
            ));
        }
        let mut st = self.0.state.lock().unwrap();
        if st.busy.contains_key(key) {
            return Err((LocalServiceStatus::Running, "another call changed it"));
        }
        let Some(held) = st.ours.get(key).cloned() else {
            return Err((LocalServiceStatus::Running, "another call changed it"));
        };
        let claim = Claim::of(&held);
        if s.stop.ends_process() {
            // Before anything is taken out of the record: a line that can't prove which
            // process it names ends nothing, and stays for the next start to clear.
            let boot_ok = held.boot.abs_diff(r.boot()) < SAME_BOOT;
            if claim.owner.is_none() || claim.image.is_none() || !boot_ok {
                return Err((
                    LocalServiceStatus::Running,
                    "Hideout can't confirm which program it started, so it was left running",
                ));
            }
        }
        if !keep_line {
            st.ours.remove(key);
            self.save(&st);
        }
        st.busy.insert(key.clone(), (Busy::Stopping, vec![conn]));
        Ok(claim)
    }

    /// What a start that will not finish leaves to clean up, within `limit`: `stop = "end"` ends
    /// the programs it spawned (`roots`), else the stop commands run. True unless a root could
    /// not be ended.
    fn clean_up_start(&self, s: &LocalService, roots: &[Root], limit: Duration) -> bool {
        if s.stop.ends_process() {
            self.end_roots(s, roots, limit)
        } else {
            self.run_stop_within(s, limit, None)
        }
    }

    /// (#2035) A start with `stop = "end"` that failed, ran out of `start_s` or was under way at
    /// a quit (#2102): ends each program it spawned (`roots`), by the identity read when it was
    /// spawned, within `limit` together. Each goes through [`Self::end_one`], as the normal end
    /// does: its program must be outside `%SystemRoot%` and the folders an app can write, and the runner ends it only if
    /// its pid, creation time and program path still match. A program that ended by itself, or
    /// whose pid another program took over, is not ended. What a root started in its turn is left
    /// to it (never a tree), and nothing is ended when nothing was spawned.
    /// True when every one of them is gone.
    fn end_roots(&self, s: &LocalService, roots: &[Root], limit: Duration) -> bool {
        let r = &self.0.runner;
        let deadline = r.now() + limit;
        let mut ended_any = false;
        let mut all = true;
        for root in roots {
            let Some(image) = root.image.as_deref() else {
                log::warn!(
                    "local services: {}: the program it spawned (pid {}) can't be named, so it is not ended",
                    s.name,
                    root.owner.pid
                );
                all = false;
                continue;
            };
            let left = deadline.saturating_duration_since(r.now());
            let gone = self.end_one(s, &root.owner, image, left);
            ended_any |= gone;
            all &= gone;
        }
        // One bounded read, as the normal end does: a program the root started itself (a launcher's
        // interpreter) may have outlived it, and nothing else would say so.
        if ended_any {
            if let Some(address) = s.health_address() {
                let left = deadline.saturating_duration_since(r.now());
                if r.healthy(
                    &address,
                    HEALTH_READ.min(left.max(Duration::from_millis(1))),
                ) {
                    log::warn!(
                        "local services: {}: still answers after ending what this start spawned: a program it started may still run, or another program answers there",
                        s.name
                    );
                }
            }
        }
        all
    }

    /// The end both ways share: the program's path outside every folder it must not be in, then
    /// the runner ends the one process named (pid, creation time and program, on its handle).
    /// True when the process is gone (ended now, or already).
    fn end_one(&self, s: &LocalService, owner: &Owner, image: &str, limit: Duration) -> bool {
        if let Err(why) = self.real_path_ok(Path::new(image)) {
            log::warn!("local services: {}: not ended: {why}", s.name);
            return false;
        }
        match self.0.runner.end(owner, image, limit) {
            End::Ended => log::info!("local services: {}: ended (pid {})", s.name, owner.pid),
            End::Gone => log::info!("local services: {}: it had already ended", s.name),
            End::NotThat => {
                log::warn!(
                    "local services: {}: pid {} is another program now; nothing was ended",
                    s.name,
                    owner.pid
                );
                return false;
            }
            End::Failed(why) => {
                log::warn!("local services: {}: not ended: {why}", s.name);
                return false;
            }
        }
        true
    }

    /// (v1.47) `stop = "end"`: ends the one process `claim` names, then waits within `limit` for
    /// the service to stop answering. Nothing is ended unless, one more time and right before,
    /// the process listening on the `health` port is the recorded one and its recorded program
    /// is in no folder an app can write nor under `%SystemRoot%`; the runner then ends it only
    /// if its pid, creation time and program path still match (on the open handle). Never by
    /// name, never a tree: what the process started itself is left to it.
    /// True once the service no longer answers.
    fn end_started(&self, s: &LocalService, claim: &Claim, limit: Duration) -> bool {
        let r = &self.0.runner;
        let (Some(owner), Some(image), Some(address)) =
            (claim.owner, claim.image.as_deref(), s.health_address())
        else {
            log::warn!("local services: {}: nothing recorded to end", s.name);
            return false;
        };
        if r.port_owner(&address) != Some(owner) {
            log::info!(
                "local services: {}: what answers now isn't what Hideout started; not ended",
                s.name
            );
            return false;
        }
        let deadline = r.now() + limit;
        if !self.end_one(s, &owner, image, limit) {
            return false;
        }
        // Gone: the port stops answering. Bounded by `limit`, with the quit's own limits inside.
        let mut gap = Duration::from_millis(100);
        loop {
            let left = deadline.saturating_duration_since(r.now());
            if !r.healthy(
                &address,
                HEALTH_READ.min(left.max(Duration::from_millis(1))),
            ) {
                return true;
            }
            if left.is_zero() {
                return false;
            }
            r.pause(gap.min(left));
            gap = (gap * 2).min(LONGEST_GAP);
        }
    }

    /// (v1.44) Hideout is quitting: stops each of `services` (module id and declaration, those
    /// with `stop_with_app`) that the hub started, by [`Self::claim_stop`]'s rules and the stop
    /// commands of `local.service.stop`. All at once, each within its `stop_s` and `within`;
    /// this returns by `within` plus one health read whatever the programs do, so the quit
    /// never hangs. The record line of a service stays on disk until it is seen down, so a stop
    /// that fails or runs out of time leaves it for the next start.
    pub fn stop_with_app(
        &self,
        services: Vec<(String, LocalService)>,
        within: Duration,
    ) -> Vec<(String, QuitStop)> {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut asked = Vec::new();
        let mut failed = Vec::new();
        for (module, s) in services.into_iter().filter(|(_, s)| s.stop_with_app) {
            let me = self.clone();
            let tx = tx.clone();
            let name = format!("{module}/{}", s.id);
            asked.push(name.clone());
            let mut unspawned = false;
            let spawned = std::thread::Builder::new()
                .name("local-service-quit".into())
                .spawn({
                    let name = name.clone();
                    move || {
                        let _ = tx.send((name, me.quit_one(&module, &s, within)));
                    }
                });
            if let Err(e) = spawned {
                log::warn!("local services: {name}: no thread for the quit stop: {e}");
                unspawned = true;
            }
            if unspawned {
                failed.push((name, QuitStop::Failed));
            }
        }
        drop(tx);
        asked.retain(|n| !failed.iter().any(|(f, _)| f == n));
        let mut done = failed;
        let total = done.len() + asked.len();
        let until = Instant::now() + within + QUIT_READ + Duration::from_millis(500);
        while done.len() < total {
            match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(d) => done.push(d),
                Err(_) => break,
            }
        }
        for name in &asked {
            if !done.iter().any(|(n, _)| n == name) {
                log::warn!("local services: {name}: still stopping at the quit; left to finish");
                done.push((name.clone(), QuitStop::TimedOut));
            }
        }
        done
    }

    fn quit_one(&self, module: &str, s: &LocalService, within: Duration) -> QuitStop {
        let key: Key = (module.to_string(), s.id.clone());
        let waiting = Instant::now();
        {
            let mut st = self.0.state.lock().unwrap();
            st.quitting.insert(key.clone());
            // A start still running is waited for (its own `start_s` bounds it, and so does
            // half the quit's time): what it brings up is the hub's, and is stopped below.
            if matches!(st.busy.get(&key), Some((Busy::Starting, _))) {
                let (g, _) = self
                    .0
                    .idle
                    .wait_timeout_while(st, within / 2, |s| s.busy.contains_key(&key))
                    .unwrap();
                st = g;
                // Still under way (#2102): a program being spawned is waited for, then the
                // start is taken over. One already recording or cleaning up is waited for.
                let left = within.saturating_sub(waiting.elapsed());
                let (g, _) = self
                    .0
                    .idle
                    .wait_timeout_while(st, left / 2, |s| {
                        s.starting.get(&key).is_some_and(|x| x.spawning)
                    })
                    .unwrap();
                st = g;
                if st.starting.get(&key).is_some_and(|x| !x.settling) {
                    let starting = st.starting.remove(&key).unwrap_or_default();
                    drop(st);
                    let left = within.saturating_sub(waiting.elapsed());
                    return self.quit_start(&key, s, starting, left);
                }
                let left = within.saturating_sub(waiting.elapsed());
                let (g, _) = self
                    .0
                    .idle
                    .wait_timeout_while(st, left, |s| s.busy.contains_key(&key))
                    .unwrap();
                st = g;
            }
            if st.busy.contains_key(&key) {
                log::info!(
                    "local services: {} is starting or stopping at the quit; left as it is",
                    s.name
                );
                return QuitStop::LeftAlone;
            }
        }
        let within = within.saturating_sub(waiting.elapsed());
        let began = self.0.runner.now();
        let claim = match self.claim_stop(&key, s, ConnId::MAX, true) {
            Ok(claim) => claim,
            Err((status, why)) => {
                log::info!(
                    "local services: {} left as it is at the quit: {why}",
                    s.name
                );
                return if status == LocalServiceStatus::Stopped {
                    QuitStop::Stopped
                } else {
                    QuitStop::LeftAlone
                };
            }
        };
        // What is left of the quit's time after the checks and the one read that follows.
        let used = self.0.runner.now().saturating_duration_since(began);
        let limit = within
            .saturating_sub(used)
            .saturating_sub(QUIT_READ)
            .min(Duration::from_secs(u64::from(s.stop_s)));
        let _ = self.run_stop_within(s, limit, Some(&claim));
        // Down now? A service that still answers (or can't be read) keeps its line.
        let down = s
            .health_address()
            .is_some_and(|a| !self.0.runner.healthy(&a, QUIT_READ));
        let mut st = self.0.state.lock().unwrap();
        st.busy.remove(&key);
        self.0.idle.notify_all();
        if down {
            // Seen down: the line goes now, not before.
            st.ours.remove(&key);
            self.save(&st);
            log::info!("local services: {} stopped at the quit", s.name);
            QuitStop::Stopped
        } else {
            log::warn!(
                "local services: {} did not stop at the quit; its record line is kept",
                s.name
            );
            QuitStop::Failed
        }
    }

    /// (#2102) The quit's end of a start it took over: what that start spawned is cleaned up
    /// as when it runs out of `start_s`, within `limit`, and whoever waits for it is told it
    /// failed. (#2110) It is `Stopped`, and the record line goes, only when nothing of it can
    /// still run: no spawn under way, for `stop = "end"` every program spawned known and gone,
    /// for stop commands the service not answering one read after them.
    fn quit_start(
        &self,
        key: &Key,
        s: &LocalService,
        starting: Starting,
        limit: Duration,
    ) -> QuitStop {
        // A moment even when the quit's time is spent, so what must be done is still asked.
        let limit = limit
            .min(Duration::from_secs(u64::from(s.stop_s)))
            .max(Duration::from_millis(100));
        let ends = s.stop.ends_process();
        let cleaned = !starting.spawned || self.clean_up_start(s, &starting.roots, limit);
        // As the quit of a running service: stop commands are believed once it is seen down.
        let down = ends
            || !starting.spawned
            || s.health_address()
                .is_some_and(|a| !self.0.runner.healthy(&a, QUIT_READ));
        // What no root names: a spawn that hasn't returned (the start thread cleans up after it,
        // if the hub lives that long), or, to be ended, a program without an identity.
        let unknown = starting.spawning || (ends && starting.unnamed);
        let done = cleaned && down && !unknown;
        let mut st = self.0.state.lock().unwrap();
        let conns = st.busy.remove(key).map(|(_, c)| c).unwrap_or_default();
        self.0.idle.notify_all();
        let stopped = if done {
            st.ours.remove(key);
            self.save(&st);
            log::info!(
                "local services: {}: its start was cut off at the quit",
                s.name
            );
            QuitStop::Stopped
        } else {
            let left = if unknown {
                "something it was spawning can't be named, so it may still run"
            } else if !cleaned {
                "not all it spawned was ended"
            } else {
                "it still answers after its stop commands"
            };
            log::warn!(
                "local services: {}: its start was cut off at the quit, but {left}",
                s.name
            );
            QuitStop::Failed
        };
        drop(st);
        if let Some(sink) = self.0.sink.get() {
            let why = Some("Hideout is quitting".into());
            let told = state(&s.id, LocalServiceStatus::Failed, !done, why);
            for c in conns {
                sink.event(c, LOCAL_SERVICE_STATE, told.clone(), NET_BACKLOG_BYTES);
            }
        }
        stopped
    }
}

/// What a claimed stop may end: the process the record named when the claim was made.
#[derive(Clone, Debug)]
struct Claim {
    owner: Option<Owner>,
    image: Option<String>,
    boot: u64,
}

impl Claim {
    fn of(h: &Held) -> Claim {
        Claim {
            owner: h.owner,
            image: h.image.clone(),
            boot: h.boot,
        }
    }
}

/// What a quit did with one service ([`LocalServices::stop_with_app`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitStop {
    /// The stop commands ran and it no longer answers (or it was already down).
    Stopped,
    /// Not the hub's to stop (it didn't start it, or another program answers), or a start or
    /// stop of it was under way: nothing ran.
    LeftAlone,
    /// The commands ran and it still answers (or it could not be tried), or a start the quit cut
    /// off may have left something running: its record line stays.
    Failed,
    /// The quit's time ran out before it was done; it is left to finish on its own, and its
    /// record line is still on disk.
    TimedOut,
}

/// One GET of `address` on this PC: true on a `2xx` status line within `limit`. `localhost` is
/// 127.0.0.1, never looked up.
pub fn http_ok(address: &LaunchAddress, limit: Duration) -> bool {
    use hideout_contract::module::LoopbackHost;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
    let ip: std::net::IpAddr = match address.host() {
        LoopbackHost::Ipv4 | LoopbackHost::Localhost => Ipv4Addr::LOCALHOST.into(),
        LoopbackHost::Ipv6 => Ipv6Addr::LOCALHOST.into(),
    };
    let until = Instant::now() + limit;
    let left = || {
        until
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    };
    let Ok(mut s) = TcpStream::connect_timeout(&SocketAddr::new(ip, address.port()), left()) else {
        return false;
    };
    let _ = s.set_write_timeout(Some(left()));
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n",
        address.path(),
        address.host().as_str(),
        address.port()
    );
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut head = [0u8; 16];
    let mut got = 0;
    while got < head.len() {
        let _ = s.set_read_timeout(Some(left()));
        match s.read(&mut head[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
        if Instant::now() >= until {
            break;
        }
    }
    let line = String::from_utf8_lossy(&head[..got]);
    line.starts_with("HTTP/1.") && line.get(9..10) == Some("2")
}

/// The params a test hands [`LocalServices::start`] and [`LocalServices::stop`] directly.
pub fn params(module: &str, service: &LocalService) -> Value {
    json!({"module": module, "service": service})
}

impl LocalServices {
    /// [`LocalServices::start`] from raw params (tests and the hub's own uses).
    pub fn start_value(
        &self,
        params: Value,
        conn: ConnId,
        answer: &dyn Fn(Value),
        tell: &dyn Fn(Vec<ConnId>, Value),
    ) -> Result<(), String> {
        let p: Params = serde_json::from_value(params).map_err(|e| e.to_string())?;
        self.start(&p, conn, answer, tell);
        Ok(())
    }

    /// [`LocalServices::stop`] from raw params.
    pub fn stop_value(
        &self,
        params: Value,
        conn: ConnId,
        answer: &dyn Fn(Value),
        tell: &dyn Fn(Vec<ConnId>, Value),
    ) -> Result<(), String> {
        let p: Params = serde_json::from_value(params).map_err(|e| e.to_string())?;
        self.stop(&p, conn, answer, tell);
        Ok(())
    }
}
