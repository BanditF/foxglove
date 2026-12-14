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
//!   `spawn_apart`). The hub never waits on the program beyond the start's time limit.
//! - **Running already means not ours.** A start first asks the `health` address once. When it
//!   answers, nothing runs and the answer is `running`; `ours` is true only while the hub's
//!   record says it started it.
//! - **The record.** Before the first start command the hub writes `(module, service)` into
//!   `local-services.json` in its folder, with the boot it was written in, so a hub restart still
//!   knows and a reboot forgets. Once the service answers, the line names the process listening
//!   on its port: pid and creation time. A start that never answered within `start_s` runs the
//!   stop commands (what it started is the hub's) and takes its line out. A stop removes it
//!   before its commands run.
//! - **Stop only what the hub started.** `local.service.stop` runs only while the record's
//!   process is the one answering. Without the record, with the service down, or with another
//!   process answering, nothing runs, a stale line goes, and the answer says `ours: false`.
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
//! - **Bounded, no polling.** A start answers within the call's limit: `running` after one
//!   health read, or `starting`; then it waits for each command to end or the service to
//!   answer, asking `health` at growing gaps (250 ms up to 2 s) until `start_s`, and tells the
//!   caller once with `local.service.state`. A stop answers `stopping` and tells `stopped` the
//!   same way, bounded by `stop_s`. Nothing runs between calls.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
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

/// How a start's commands ran.
#[derive(Debug, PartialEq, Eq)]
enum StartRan {
    /// The service answered by the deadline.
    Up,
    /// Every command started, and the service didn't answer by the deadline.
    Down,
    /// A command didn't start (`why`); `any`: an earlier one did.
    NotStarted { why: String, any: bool },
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
    ours: BTreeMap<Key, Option<Owner>>,
    /// Starts and stops under way, with the connections to tell when they end.
    busy: HashMap<Key, (Busy, Vec<ConnId>)>,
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
}

/// What the record file holds.
#[derive(serde::Serialize, Deserialize, Default)]
struct Record {
    #[serde(default)]
    boot: u64,
    #[serde(default)]
    started: Vec<Line>,
}

fn read_record(path: &Path, boot: u64) -> BTreeMap<Key, Option<Owner>> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    match serde_json::from_str::<Record>(&text) {
        // The boot is worked out from the clock and the time up, so two reads of one boot
        // differ by a little: within two minutes is the same boot.
        Ok(r) if r.boot.abs_diff(boot) < SAME_BOOT => r
            .started
            .into_iter()
            .map(|l| ((l.module, l.service), l.owner))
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

fn write_record(path: &Path, boot: u64, ours: &BTreeMap<Key, Option<Owner>>) {
    let r = Record {
        boot,
        started: ours
            .iter()
            .map(|((module, service), owner)| Line {
                module: module.clone(),
                service: service.clone(),
                owner: *owner,
            })
            .collect(),
    };
    let tmp = path.with_extension("json.tmp");
    let written = serde_json::to_vec_pretty(&r)
        .map_err(io::Error::other)
        .and_then(|b| std::fs::write(&tmp, b))
        .and_then(|_| std::fs::rename(&tmp, path));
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
            }),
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
        let Some(recorded) = st.ours.get(key).copied() else {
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
        let plain = |p: &Path| {
            let s = p.to_string_lossy().to_lowercase();
            let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
            s.trim_end_matches('\\').to_string()
        };
        // A path that can't be resolved is never run as written: a link could lead anywhere.
        let real = plain(
            &r.canonical(&program)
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
        Ok(program)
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
            st.busy.insert(key.clone(), (Busy::Starting, vec![conn]));
            st.ours.insert(key.clone(), None);
            self.save(&st);
        }
        answer(state(&s.id, LocalServiceStatus::Starting, true, None));
        let deadline = r.now() + Duration::from_secs(u64::from(s.start_s));
        let ran = self.run_start(s, &address, &programs, deadline);
        let up = ran == StartRan::Up;
        // What answers now is what the hub started (nothing answered before it began).
        let owner = if up { r.port_owner(&address) } else { None };
        // Its commands may have left programs running: the hub's, so it stops them. When not
        // even the first command started, nothing of the hub's runs and nothing is stopped.
        let started_any = !matches!(ran, StartRan::NotStarted { any: false, .. });
        if !up && started_any {
            self.run_stop(s);
        }
        let mut st = self.0.state.lock().unwrap();
        let conns = st.busy.remove(&key).map(|(_, c)| c).unwrap_or_default();
        self.0.idle.notify_all();
        let told = match (up, owner) {
            (true, Some(owner)) => {
                log::info!("local services: {} is up (pid {})", s.name, owner.pid);
                st.ours.insert(key.clone(), Some(owner));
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

    /// Runs the stop commands in order, within `stop_s` together. A program that isn't there,
    /// or is in a folder an app can write, is skipped.
    fn run_stop(&self, s: &LocalService) {
        self.run_stop_within(s, Duration::from_secs(u64::from(s.stop_s)));
    }

    /// [`Self::run_stop`] within `limit` together (a quit's, never past `stop_s`).
    fn run_stop_within(&self, s: &LocalService, limit: Duration) {
        let r = &self.0.runner;
        let deadline = r.now() + limit;
        for c in &s.stop {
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
    }

    /// Runs the start commands in order, each until it ends or the service answers, then
    /// waits for the service: whether it answered by `deadline`, or which command didn't start.
    fn run_start(
        &self,
        s: &LocalService,
        address: &LaunchAddress,
        programs: &[(PathBuf, Vec<String>)],
        deadline: Instant,
    ) -> StartRan {
        let r = &self.0.runner;
        let left = || deadline.saturating_duration_since(r.now());
        let answered = |up: bool| if up { StartRan::Up } else { StartRan::Down };
        let mut gap = FIRST_GAP;
        for (n, (program, args)) in programs.iter().enumerate() {
            let mut child = match r.spawn(program, args) {
                Ok(c) => c,
                Err(e) => {
                    let why = format!("{} didn't start: {e}", program.display());
                    log::warn!("local services: {}: {why}", s.name);
                    return StartRan::NotStarted { why, any: n > 0 };
                }
            };
            loop {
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
        if let Err((status, why)) = self.claim_stop(&key, s, conn, false) {
            log::info!("local services: {} left as it is: {why}", s.name);
            return answer(state(&s.id, status, false, Some(why.into())));
        }
        answer(state(
            &s.id,
            LocalServiceStatus::Stopped,
            true,
            Some("stopping".into()),
        ));
        self.run_stop(s);
        let conns = {
            let mut st = self.0.state.lock().unwrap();
            let c = st.busy.remove(&key).map(|(_, c)| c).unwrap_or_default();
            self.0.idle.notify_all();
            c
        };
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
    fn claim_stop(
        &self,
        key: &Key,
        s: &LocalService,
        conn: ConnId,
        keep_line: bool,
    ) -> Result<(), (LocalServiceStatus, &'static str)> {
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
        if keep_line {
            if !st.ours.contains_key(key) {
                return Err((LocalServiceStatus::Running, "another call changed it"));
            }
        } else {
            if st.ours.remove(key).is_none() {
                return Err((LocalServiceStatus::Running, "another call changed it"));
            }
            self.save(&st);
        }
        st.busy.insert(key.clone(), (Busy::Stopping, vec![conn]));
        Ok(())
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
            // A start still running is waited for (its own `start_s` bounds it, and so does
            // half the quit's time): what it brings up is the hub's, and is stopped below.
            if matches!(st.busy.get(&key), Some((Busy::Starting, _))) {
                let (g, _) = self
                    .0
                    .idle
                    .wait_timeout_while(st, within / 2, |s| s.busy.contains_key(&key))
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
        match self.claim_stop(&key, s, ConnId::MAX, true) {
            Ok(()) => {}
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
        self.run_stop_within(s, limit);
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
}

/// What a quit did with one service ([`LocalServices::stop_with_app`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitStop {
    /// The stop commands ran and it no longer answers (or it was already down).
    Stopped,
    /// Not the hub's to stop (it didn't start it, or another program answers), or a start or
    /// stop of it was under way: nothing ran.
    LeftAlone,
    /// The commands ran and it still answers (or it could not be tried): its record line stays.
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
