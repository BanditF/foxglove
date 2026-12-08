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
        let up = self.run_start(s, &address, &programs, deadline);
        // What answers now is what the hub started (nothing answered before it began).
        let owner = if up { r.port_owner(&address) } else { None };
        if !up {
            // Its commands may have left programs running: the hub's, so it stops them.
            self.run_stop(s);
        }
        let mut st = self.0.state.lock().unwrap();
        let conns = st.busy.remove(&key).map(|(_, c)| c).unwrap_or_default();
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
                let why = format!("{} didn't answer within {} s", s.name, s.start_s);
                log::warn!("local services: {why}");
                state(&s.id, LocalServiceStatus::Failed, false, Some(why))
            }
        };
        drop(st);
        tell(conns, told);
    }

    /// Runs the stop commands in order, within `stop_s` together. A program that isn't there,
    /// or is in a folder an app can write, is skipped.
    fn run_stop(&self, s: &LocalService) {
        let r = &self.0.runner;
        let deadline = r.now() + Duration::from_secs(u64::from(s.stop_s));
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
    /// waits for the service; whether it answered by `deadline`.
    fn run_start(
        &self,
        s: &LocalService,
        address: &LaunchAddress,
        programs: &[(PathBuf, Vec<String>)],
        deadline: Instant,
    ) -> bool {
        let r = &self.0.runner;
        let left = || deadline.saturating_duration_since(r.now());
        let mut gap = FIRST_GAP;
        for (program, args) in programs {
            let mut child = match r.spawn(program, args) {
                Ok(c) => c,
                Err(e) => {
                    log::warn!(
                        "local services: {}: {} didn't start: {e}",
                        s.name,
                        program.display()
                    );
                    return false;
                }
            };
            loop {
                if left().is_zero() {
                    return r.healthy(address, HEALTH_READ);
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
                    return true;
                }
                gap = (gap * 2).min(LONGEST_GAP);
            }
        }
        loop {
            if r.healthy(
                address,
                HEALTH_READ.min(left().max(Duration::from_millis(1))),
            ) {
                return true;
            }
            if left().is_zero() {
                return false;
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
        let r = &self.0.runner;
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
        let left_alone = |status, why: &str| {
            log::info!("local services: {} left as it is: {why}", s.name);
            answer(state(&s.id, status, false, Some(why.into())));
        };
        if !self.ours(&p.module, &s.id) {
            return left_alone(
                LocalServiceStatus::Running,
                "Hideout didn't start it, so it was left as it is",
            );
        }
        let Some(address) = s.health_address() else {
            return left_alone(LocalServiceStatus::Failed, "no health address");
        };
        if !r.healthy(&address, HEALTH_READ) {
            let mut st = self.0.state.lock().unwrap();
            st.ours.remove(&key);
            self.save(&st);
            drop(st);
            return left_alone(LocalServiceStatus::Stopped, "it isn't running");
        }
        if !self.still_ours(&key, &address, &s.name) {
            return left_alone(
                LocalServiceStatus::Running,
                "another program answers there now, so it was left as it is",
            );
        }
        {
            let mut st = self.0.state.lock().unwrap();
            if st.busy.contains_key(&key) || st.ours.remove(&key).is_none() {
                drop(st);
                return left_alone(LocalServiceStatus::Running, "another call changed it");
            }
            self.save(&st);
            st.busy.insert(key.clone(), (Busy::Stopping, vec![conn]));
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
            st.busy.remove(&key).map(|(_, c)| c).unwrap_or_default()
        };
        log::info!("local services: {} stopped", s.name);
        tell(conns, state(&s.id, LocalServiceStatus::Stopped, true, None));
    }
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
