//! Local services through a real hub (contract §8.13, v1.39), window-free, over a recording
//! runner: no program runs, no port is read, no time passes. What must hold:
//! - only a service the app's own manifest lists, with its permission allowed, reaches the hub's
//!   service; an unlisted one, a missing permission and a program outside Hideout are refused;
//! - a service that answers already is never started and never stopped;
//! - one the hub started is stopped only through its record, which outlives a hub restart and
//!   not a reboot;
//! - a start that never answers is bounded by `start_s`, runs the stop commands and leaves no
//!   record;
//! - (#1765 review) the record names the process that answered: when another one answers (or
//!   none), a stop runs nothing and the line goes; a program in the hub's folder never runs.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hideout_contract::capability::Holder;
use hideout_contract::module::{Context, LaunchAddress, Module};
use hideout_router::server::Hub;
use hideout_router::{ModuleEntry, Origin, Router, Settings};
use hideout_services::local::{
    End, LocalServices, Owner, QuitStop, Runner, Started, APP_WRITABLE, RECORD_FILE, SYSTEM_FOLDER,
    UNRESOLVED,
};
use hideout_services::HostServices;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(10);
const APP: &str = "org.example.bench";
const SERVICE: &str = "model-server";
const BOOT: u64 = 133_000_000_000_000_000;

const MANIFEST: &str = r#"
id = "org.example.bench"
name = "Example Bench"
version = "1.0.0"
kind = "service"
family = "third-party"
hub = "1.15"
run = ["bench.exe"]
permissions = ["local.service:model-server"]

[[local_service]]
id = "model-server"
name = "Model Server"
start = [['%USERPROFILE%\tool\tool.exe', "daemon", "up"],
         ['%USERPROFILE%\tool\tool.exe', "server", "start"]]
stop = [['%USERPROFILE%\tool\tool.exe', "server", "stop"]]
health = "http://127.0.0.1:41234/api/models"
start_s = 20
"#;

/// What the fake PC does: whether the service answers, what ran, and the clock.
#[derive(Default)]
struct Pc {
    up: bool,
    /// A start command brings it up (else it never answers).
    comes_up: bool,
    ran: Vec<String>,
    elapsed: Duration,
    boot: u64,
    /// The process listening on the service's port while it is up.
    owner: Option<Owner>,
    /// USERPROFILE, when not the default.
    profile: Option<String>,
    /// The program's real path can't be read.
    unresolved: bool,
    /// A stop command runs but the service keeps answering.
    stop_fails: bool,
    /// A stop command never ends (its wait only runs out).
    stop_hangs: bool,
    /// A stop command blocks the caller for real until the sender is dropped.
    stop_blocks: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
    /// A start command (`server start`) blocks the caller for real until the sender is dropped.
    start_blocks: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
    /// A command whose last word is this doesn't start (the hub can't get it out of a job).
    refuse: Option<&'static str>,
    /// The second service (port 41235): up, and its process.
    up_b: bool,
    owner_b: Option<Owner>,
    /// (v1.47) The fake process table `Runner::end` checks against, as the real runner checks
    /// the open handle: a process is ended only when pid, creation time and program all match.
    table: Vec<Proc>,
    /// The pids `end` really ended, and the pids it was asked about and refused.
    killed: Vec<u32>,
    refused: Vec<u32>,
    /// After an end, the service still answers this many more health reads (a slow close);
    /// `u32::MAX`: it never stops answering.
    answers_after_end: u32,
    /// Counts down after an end.
    closing: Option<u32>,
    /// The program path `image_of` reads for the process the hub's start brings up (None: it
    /// can't be read).
    hub_image: Option<String>,
    /// Parent pids of the fake processes; the process the hub's start brings up gets
    /// `listener_parent` (the program the hub spawned is `SPAWNED`, pid 4000).
    parent_of: BTreeMap<u32, u32>,
    listener_parent: u32,
    /// The program the hub spawned still runs (when it does not, its pid is no root).
    root_gone: bool,
    /// After this many reads of the port's listener, another process answers (None: never).
    switch_after_reads: Option<u32>,
    owner_reads: u32,
    /// (#2035) The process a `start` spawn puts in the table (the program the hub spawned, pid
    /// `SPAWNED`), whether or not the service comes up.
    root_proc: Option<Proc>,
    /// (#1863) A slow load: the service answers once the clock reaches this, and only while the
    /// program the hub spawned still runs.
    answers_from: Option<Duration>,
    /// (#2102) A start still loading: the hub's wait between health reads blocks for real until
    /// the sender is dropped.
    loading: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
    /// The hub is in that wait.
    waiting: bool,
    /// The first start command (`daemon up`) keeps running: the hub's wait for it blocks for
    /// real until the sender is dropped.
    first_runs: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
    /// The second start command is a process of its own (`SECOND`), not `SPAWNED` again.
    second_pid: bool,
    /// What a command spawns has no identity to read.
    unnamed: bool,
}

/// One process of the fake PC.
#[derive(Clone)]
struct Proc {
    pid: u32,
    created: u64,
    image: String,
}

/// The process a start of the hub's brings up, and the user's own.
const HUBS: Owner = Owner {
    pid: 4242,
    created: 7,
};
const USERS: Owner = Owner {
    pid: 4242,
    created: 9,
};
/// The program the hub spawns for a start command (the listener is its child by default).
const SPAWNED: Owner = Owner {
    pid: 4000,
    created: 3,
};
/// The second start command's own process, when `second_pid`.
const SECOND: Owner = Owner {
    pid: 4001,
    created: 4,
};
/// The program the service runs on the fake PC.
const TOOL: &str = r"C:\Users\someone\tool\tool.exe";

fn proc(o: Owner, image: &str) -> Proc {
    Proc {
        pid: o.pid,
        created: o.created,
        image: image.into(),
    }
}

struct Fake(Arc<Mutex<Pc>>, Instant);

struct Ended;
impl Started for Ended {
    fn wait(&mut self, _limit: Duration) -> Option<i64> {
        Some(0)
    }
    fn identity(&self) -> Option<Owner> {
        Some(SPAWNED)
    }
}

/// A command that never ends: its wait runs out the limit on the fake clock.
struct Hangs(Arc<Mutex<Pc>>);
impl Started for Hangs {
    fn wait(&mut self, limit: Duration) -> Option<i64> {
        self.0.lock().unwrap().elapsed += limit;
        None
    }
    fn identity(&self) -> Option<Owner> {
        Some(SPAWNED)
    }
}

/// A command with the identity given, which ends at once.
struct Child(Option<Owner>);
impl Started for Child {
    fn wait(&mut self, _limit: Duration) -> Option<i64> {
        Some(0)
    }
    fn identity(&self) -> Option<Owner> {
        self.0
    }
}

/// A command that runs until the sender is dropped (the wait blocks for real).
struct Runs(Arc<Mutex<Pc>>, Arc<Mutex<mpsc::Receiver<()>>>);
impl Started for Runs {
    fn wait(&mut self, _limit: Duration) -> Option<i64> {
        self.0.lock().unwrap().waiting = true;
        let _ = self.1.lock().unwrap().recv();
        Some(0)
    }
    fn identity(&self) -> Option<Owner> {
        Some(SPAWNED)
    }
}

fn port_b(address: &LaunchAddress) -> bool {
    address.to_string() == "http://127.0.0.1:41235/api/models"
}

impl Runner for Fake {
    fn var(&self, name: &str) -> Option<String> {
        let profile = self.0.lock().unwrap().profile.clone();
        match name {
            "USERPROFILE" => Some(profile.unwrap_or_else(|| r"C:\Users\someone".into())),
            "SystemRoot" => Some(r"C:\Windows".into()),
            _ => None,
        }
    }
    fn canonical(&self, path: &Path) -> Option<PathBuf> {
        if self.0.lock().unwrap().unresolved {
            return None;
        }
        std::fs::canonicalize(path)
            .ok()
            .or_else(|| self.exists(path).then(|| path.to_path_buf()))
    }
    fn exists(&self, program: &Path) -> bool {
        program.ends_with(r"tool\tool.exe")
    }
    fn port_owner(&self, address: &LaunchAddress) -> Option<Owner> {
        let mut pc = self.0.lock().unwrap();
        if port_b(address) {
            return pc.up_b.then_some(pc.owner_b).flatten();
        }
        pc.owner_reads += 1;
        if pc.switch_after_reads.is_some_and(|n| pc.owner_reads > n) {
            // Another program took the port over between two reads.
            return Some(USERS);
        }
        pc.up.then_some(pc.owner).flatten()
    }
    fn descends_from(&self, pid: u32, root: &Owner) -> bool {
        let pc = self.0.lock().unwrap();
        let mut at = pid;
        for _ in 0..8 {
            if at == root.pid {
                return !pc.root_gone && *root == SPAWNED;
            }
            match pc.parent_of.get(&at) {
                Some(&parent) => at = parent,
                None => return false,
            }
        }
        false
    }
    fn spawn(&self, program: &Path, args: &[String]) -> std::io::Result<Box<dyn Started>> {
        let mut pc = self.0.lock().unwrap();
        if pc.refuse.is_some() && args.last().map(String::as_str) == pc.refuse {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "it would stay in a job",
            ));
        }
        pc.ran
            .push(format!("{} {}", program.display(), args.join(" ")));
        if let Some(rx) = pc.stop_blocks.clone() {
            if args.last().map(String::as_str) == Some("stop") {
                drop(pc);
                // Blocks the caller itself, as a program that won't start would.
                let _ = rx.lock().unwrap().recv();
                return Ok(Box::new(Ended));
            }
        }
        if let Some(rx) = pc.start_blocks.clone() {
            if args.last().map(String::as_str) == Some("start") {
                drop(pc);
                let _ = rx.lock().unwrap().recv();
                pc = self.0.lock().unwrap();
            }
        }
        let own_second = pc.second_pid && args.last().map(String::as_str) == Some("start");
        if matches!(args.last().map(String::as_str), Some("up" | "start")) && !own_second {
            if let Some(root) = pc.root_proc.clone() {
                pc.table.retain(|p| p.pid != root.pid);
                pc.table.push(root);
            }
        }
        match args.last().map(String::as_str) {
            Some("start") if pc.comes_up => {
                pc.up = true;
                pc.owner = Some(HUBS);
                pc.table.retain(|p| p.pid != HUBS.pid);
                pc.table.push(proc(HUBS, TOOL));
                let parent = pc.listener_parent;
                pc.parent_of.insert(HUBS.pid, parent);
            }
            Some("start-b") if pc.comes_up => {
                pc.up_b = true;
                pc.owner_b = Some(HUBS);
            }
            Some("stop") if pc.stop_hangs => {
                drop(pc);
                return Ok(Box::new(Hangs(self.0.clone())));
            }
            Some("stop") if !pc.stop_fails => {
                pc.up = false;
                pc.owner = None;
            }
            Some("stop-b") => {
                pc.up_b = false;
                pc.owner_b = None;
            }
            _ => {}
        }
        let last = args.last().map(String::as_str);
        if let (Some("up"), Some(rx)) = (last, pc.first_runs.clone()) {
            return Ok(Box::new(Runs(self.0.clone(), rx)));
        }
        if pc.unnamed {
            return Ok(Box::new(Child(None)));
        }
        if last == Some("start") && pc.second_pid {
            if let Some(mut second) = pc.root_proc.clone() {
                (second.pid, second.created) = (SECOND.pid, SECOND.created);
                pc.table.push(second);
                return Ok(Box::new(Child(Some(SECOND))));
            }
        }
        Ok(Box::new(Ended))
    }
    fn healthy(&self, address: &LaunchAddress, _limit: Duration) -> bool {
        let mut pc = self.0.lock().unwrap();
        if port_b(address) {
            return pc.up_b;
        }
        assert_eq!(address.to_string(), "http://127.0.0.1:41234/api/models");
        if pc.answers_from.is_some_and(|at| pc.elapsed >= at)
            && pc.table.iter().any(|p| p.pid == SPAWNED.pid)
        {
            pc.answers_from = None;
            pc.up = true;
            pc.owner = Some(HUBS);
            pc.table.push(proc(HUBS, TOOL));
            let parent = pc.listener_parent;
            pc.parent_of.insert(HUBS.pid, parent);
        }
        // After an end that closes slowly the service answers a few more times.
        if let Some(n) = pc.closing {
            if n == 0 {
                pc.closing = None;
                pc.up = false;
                pc.owner = None;
            } else {
                if n != u32::MAX {
                    pc.closing = Some(n - 1);
                }
                return true;
            }
        }
        pc.up
    }
    fn image_of(&self, pid: u32) -> Option<String> {
        let pc = self.0.lock().unwrap();
        pc.table
            .iter()
            .find(|p| p.pid == pid)
            .and_then(|_| pc.hub_image.clone())
    }
    fn end(&self, owner: &Owner, image: &str, _wait: Duration) -> End {
        let mut pc = self.0.lock().unwrap();
        let Some(i) = pc.table.iter().position(|p| p.pid == owner.pid) else {
            return End::Gone;
        };
        let p = pc.table[i].clone();
        if p.created != owner.created || !p.image.eq_ignore_ascii_case(image) {
            pc.refused.push(owner.pid);
            return End::NotThat;
        }
        pc.table.remove(i);
        pc.killed.push(owner.pid);
        if pc.answers_after_end == 0 {
            pc.up = false;
            pc.owner = None;
        } else {
            pc.closing = Some(pc.answers_after_end);
        }
        End::Ended
    }
    fn pause(&self, d: Duration) {
        let gate = {
            let mut pc = self.0.lock().unwrap();
            pc.elapsed += d;
            pc.waiting |= pc.loading.is_some();
            pc.loading.clone()
        };
        if let Some(rx) = gate {
            let _ = rx.lock().unwrap().recv();
        }
    }
    fn now(&self) -> Instant {
        self.1 + self.0.lock().unwrap().elapsed
    }
    fn boot(&self) -> u64 {
        self.0.lock().unwrap().boot
    }
}

fn entry(id: &str, granted: &[&str]) -> ModuleEntry {
    ModuleEntry {
        id: id.into(),
        name: "Example Bench".into(),
        holder: Holder::FirstParty,
        granted: granted.iter().map(|s| s.to_string()).collect(),
        catalog_provide: Some(vec![]),
        channel_risk: BTreeMap::new(),
        activate_on_call: false,
        panels: None,
        settings_dir: String::new(),
        data_dir: String::new(),
        registered_version: None,
    }
}

struct Bench {
    hub: Hub,
    local: LocalServices,
    pc: Arc<Mutex<Pc>>,
    record: PathBuf,
    _rx: Receiver<hideout_router::Out>,
}

fn bench(granted: &[&str], pc: Arc<Mutex<Pc>>, record: &Path) -> Bench {
    bench_with(MANIFEST, granted, pc, record)
}

fn bench_with(manifest: &str, granted: &[&str], pc: Arc<Mutex<Pc>>, record: &Path) -> Bench {
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(entry(APP, granted));
    router.apply_manifest(&Module::parse(manifest, &Context::default()).unwrap());
    let (events, rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    let local = LocalServices::new(
        Arc::new(Fake(pc.clone(), Instant::now())),
        record.to_path_buf(),
    );
    hub.set_services(Arc::new(HostServices {
        net: None,
        mic: None,
        local: Some(local.clone()),
    }));
    Bench {
        hub,
        local,
        pc,
        record: record.to_path_buf(),
        _rx: rx,
    }
}

fn pc(up: bool, comes_up: bool) -> Arc<Mutex<Pc>> {
    Arc::new(Mutex::new(Pc {
        up,
        comes_up,
        boot: BOOT,
        owner: up.then_some(USERS),
        // The user's own server, when it is found running.
        table: if up {
            vec![proc(USERS, TOOL)]
        } else {
            Vec::new()
        },
        hub_image: Some(TOOL.into()),
        listener_parent: SPAWNED.pid,
        ..Pc::default()
    }))
}

/// A raw JSON-RPC client on the hub, reading on a thread of its own.
struct Raw {
    w: std::io::PipeWriter,
    rx: Receiver<Value>,
    events: Vec<Value>,
}

impl Raw {
    fn attach(hub: &Hub, origin: Origin, init: Value) -> Raw {
        let (from_hub, to_party) = std::io::pipe().unwrap();
        let (from_party, to_hub) = std::io::pipe().unwrap();
        hub.attach(origin, from_party, to_party);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(from_hub);
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let mut raw = Raw {
            w: to_hub,
            rx,
            events: Vec::new(),
        };
        let answer = raw.call(0, "initialize", init);
        assert!(answer.get("result").is_some(), "{answer}");
        raw
    }

    fn app(hub: &Hub) -> Raw {
        Raw::attach(
            hub,
            Origin::Bridged(APP.into()),
            json!({"api": "1.3", "client": {"name": APP, "version": "1"}}),
        )
    }

    fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.w, "{msg}").unwrap();
        loop {
            let v = self.rx.recv_timeout(WAIT).expect("an answer");
            if v.get("method").is_some() {
                self.events.push(v);
            } else if v["id"] == json!(id) {
                return v;
            }
        }
    }

    fn event(&mut self, method: &str) -> Value {
        if let Some(i) = self.events.iter().position(|e| e["method"] == method) {
            return self.events.remove(i);
        }
        loop {
            let v = self
                .rx
                .recv_timeout(WAIT)
                .unwrap_or_else(|_| panic!("no {method}"));
            if v["method"] == method {
                return v;
            }
            self.events.push(v);
        }
    }

    fn start(&mut self, id: u64, service: &str) -> Value {
        self.call(id, "local.service.start", json!({ "service": service }))
    }

    fn stop(&mut self, id: u64, service: &str) -> Value {
        self.call(id, "local.service.stop", json!({ "service": service }))
    }
}

fn denied(v: &Value) -> &str {
    assert_eq!(v["error"]["code"], 5, "{v}");
    assert_eq!(v["error"]["data"]["id"], "local.denied", "{v}");
    v["error"]["data"]["reason"].as_str().unwrap()
}

const ALLOWED: &[&str] = &["local.service:model-server"];

#[test]
fn only_a_listed_service_with_its_permission_is_started() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    // Not allowed: refused with what to do, and nothing runs.
    let b = bench(&[], pc(false, true), &record);
    let mut app = Raw::app(&b.hub);
    let why = denied(&app.start(1, SERVICE)).to_string();
    assert_eq!(
        why,
        "Example Bench needs permission to start Model Server on this PC. Allow it in Hideout's permissions for Example Bench."
    );
    assert!(b.pc.lock().unwrap().ran.is_empty());
    // Allowed, but a service the manifest doesn't list.
    let b = bench(ALLOWED, pc(false, true), &record);
    let mut app = Raw::app(&b.hub);
    let why = denied(&app.start(1, "another-server")).to_string();
    assert!(why.contains("doesn't list"), "{why}");
    assert!(
        why.ends_with("Update Example Bench, then try again."),
        "{why}"
    );
    assert!(denied(&app.stop(2, "another-server")).contains("doesn't list"));
    let bad = app.call(3, "local.service.start", json!({"program": "C:\\x.exe"}));
    assert_eq!(bad["error"]["code"], -32602, "{bad}");
    assert_eq!(bad["error"]["data"]["id"], "local.argument", "{bad}");
    assert!(b.pc.lock().unwrap().ran.is_empty());
}

#[test]
fn a_service_that_runs_already_is_never_started_or_stopped() {
    let dir = scratch::temp_dir();
    let b = bench(ALLOWED, pc(true, true), &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    let started = app.start(1, SERVICE);
    assert_eq!(started["result"]["state"], "running", "{started}");
    assert_eq!(started["result"]["ours"], false, "{started}");
    let stopped = app.stop(2, SERVICE);
    assert_eq!(stopped["result"]["state"], "running", "{stopped}");
    assert_eq!(stopped["result"]["ours"], false, "{stopped}");
    assert!(b.pc.lock().unwrap().ran.is_empty(), "nothing ran");
    assert!(b.pc.lock().unwrap().up, "it still runs");
}

#[test]
fn the_hub_stops_what_it_started_and_its_record_outlives_a_hub_restart() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let b = bench(ALLOWED, pc(false, true), &record);
    let mut app = Raw::app(&b.hub);
    let started = app.start(1, SERVICE);
    assert_eq!(started["result"]["state"], "starting", "{started}");
    assert_eq!(started["result"]["ours"], true, "{started}");
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "running", "{told}");
    assert_eq!(told["params"]["ours"], true, "{told}");
    assert_eq!(
        b.pc.lock().unwrap().ran,
        [
            r"C:\Users\someone\tool\tool.exe daemon up",
            r"C:\Users\someone\tool\tool.exe server start"
        ]
    );
    // Asked again, it runs and is ours.
    let again = app.start(2, SERVICE);
    assert_eq!(
        again["result"],
        json!({"service": SERVICE, "state": "running", "ours": true})
    );
    assert_eq!(b.pc.lock().unwrap().ran.len(), 2, "nothing more ran");
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&b.record).unwrap()).unwrap();
    assert_eq!(
        written["started"],
        json!([{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 7}, "image": TOOL, "boot": BOOT}])
    );

    // The hub restarts: the record says it started it, so a stop stops it.
    let same_pc = b.pc.clone();
    drop(app);
    drop(b);
    let b = bench(ALLOWED, same_pc, &record);
    let mut app = Raw::app(&b.hub);
    let stopping = app.stop(1, SERVICE);
    assert_eq!(stopping["result"]["state"], "stopped", "{stopping}");
    assert_eq!(stopping["result"]["ours"], true, "{stopping}");
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "stopped", "{told}");
    assert_eq!(
        b.pc.lock().unwrap().ran.last().unwrap(),
        r"C:\Users\someone\tool\tool.exe server stop"
    );
    assert!(!b.pc.lock().unwrap().up);
    // The record went with it: a second stop runs nothing.
    let n = b.pc.lock().unwrap().ran.len();
    let again = app.stop(2, SERVICE);
    assert_eq!(again["result"]["ours"], false, "{again}");
    assert_eq!(b.pc.lock().unwrap().ran.len(), n);
}

#[test]
fn a_record_from_an_earlier_boot_is_not_the_hubs() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    std::fs::write(
        &record,
        json!({"boot": BOOT - 10 * 60 * 10_000_000,
               "started": [{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 9}}]})
        .to_string(),
    )
    .unwrap();
    // The PC restarted and the user started the service: it isn't the hub's.
    let b = bench(ALLOWED, pc(true, true), &record);
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["ours"], false);
    assert_eq!(app.stop(2, SERVICE)["result"]["ours"], false);
    assert!(b.pc.lock().unwrap().ran.is_empty());
    assert!(b.pc.lock().unwrap().up);
}

#[test]
fn a_start_that_never_answers_ends_at_its_limit_and_leaves_no_record() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let b = bench(ALLOWED, pc(false, false), &record);
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["state"], "starting");
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    assert_eq!(told["params"]["ours"], false, "{told}");
    assert_eq!(
        told["params"]["reason"],
        "Model Server didn't answer within 20 s"
    );
    // Bounded by start_s on the fake clock, with the gaps growing to 2 s at most.
    let elapsed = b.pc.lock().unwrap().elapsed;
    assert!(
        elapsed >= Duration::from_secs(20) && elapsed < Duration::from_secs(23),
        "{elapsed:?}"
    );
    // What it started is stopped again: the stop command ran.
    assert_eq!(
        b.pc.lock().unwrap().ran.last().unwrap(),
        r"C:\Users\someone\tool\tool.exe server stop"
    );
    // Something that comes up later is somebody else's: a stop runs nothing.
    b.pc.lock().unwrap().up = true;
    b.pc.lock().unwrap().owner = Some(USERS);
    let n = b.pc.lock().unwrap().ran.len();
    assert_eq!(app.stop(2, SERVICE)["result"]["ours"], false);
    assert_eq!(b.pc.lock().unwrap().ran.len(), n);
}

/// (wake diagnosis) A first command that doesn't start (the hub runs inside a job it can't
/// let programs out of) fails at once with that cause, never "didn't answer within", and
/// runs no stop command: nothing of the hub's runs.
#[test]
fn a_command_that_doesnt_start_says_so_and_stops_nothing() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let pc = pc(false, true);
    pc.lock().unwrap().refuse = Some("up");
    let b = bench(ALLOWED, pc, &record);
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["state"], "starting");
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    assert_eq!(
        told["params"]["reason"],
        r"C:\Users\someone\tool\tool.exe didn't start: it would stay in a job"
    );
    assert!(b.pc.lock().unwrap().ran.is_empty(), "no stop runs");
    assert_eq!(b.pc.lock().unwrap().elapsed, Duration::ZERO, "no wait");
    assert!(!b.local.ours(APP, SERVICE));
}

/// (wake diagnosis) A later command that doesn't start: the earlier one ran, so the stop
/// commands run, and the cause is still the command that didn't start.
#[test]
fn a_later_command_that_doesnt_start_stops_what_the_first_started() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let pc = pc(false, true);
    pc.lock().unwrap().refuse = Some("start");
    let b = bench(ALLOWED, pc, &record);
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["state"], "starting");
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    let reason = told["params"]["reason"].as_str().unwrap();
    assert!(
        reason.ends_with("didn't start: it would stay in a job"),
        "{reason}"
    );
    assert_eq!(
        b.pc.lock().unwrap().ran,
        vec![
            r"C:\Users\someone\tool\tool.exe daemon up".to_string(),
            r"C:\Users\someone\tool\tool.exe server stop".to_string(),
        ]
    );
}

#[test]
fn a_program_that_isnt_there_fails_at_once() {
    let dir = scratch::temp_dir();
    let mut router = Router::new(Settings::default(), Box::new(|_, asked| asked.to_vec()));
    router.add_module(entry(APP, ALLOWED));
    // Its first command's program isn't on this PC.
    let other = MANIFEST.replacen(r"%USERPROFILE%\tool\", r"%USERPROFILE%\gone\", 1);
    let m = Module::parse(&other, &Context::default()).unwrap();
    router.apply_manifest(&m);
    let (events, _rx) = mpsc::channel();
    let hub = Hub::new(router, events);
    let pc = pc(false, true);
    hub.set_services(Arc::new(HostServices {
        net: None,
        mic: None,
        local: Some(LocalServices::new(
            Arc::new(Fake(pc.clone(), Instant::now())),
            dir.join(RECORD_FILE),
        )),
    }));
    let mut app = Raw::app(&hub);
    let answer = app.start(1, SERVICE);
    assert_eq!(answer["result"]["state"], "failed", "{answer}");
    assert_eq!(answer["result"]["ours"], false, "{answer}");
    assert!(pc.lock().unwrap().ran.is_empty());
}

/// #1765 review: the hub started it, it went down, and the user started their own on the same
/// port. The record's process isn't the one answering: start says not ours, a stop runs
/// nothing, and the line goes.
#[test]
fn a_server_that_isnt_the_one_the_hub_started_is_never_stopped() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let b = bench(ALLOWED, pc(false, true), &record);
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(app.event("local.service.state")["params"]["ours"], true);
    let n = b.pc.lock().unwrap().ran.len();
    // The user's own server now answers there.
    b.pc.lock().unwrap().owner = Some(USERS);
    let again = app.start(2, SERVICE);
    assert_eq!(again["result"]["state"], "running", "{again}");
    assert_eq!(again["result"]["ours"], false, "{again}");
    let stop = app.stop(3, SERVICE);
    assert_eq!(stop["result"]["ours"], false, "{stop}");
    assert_eq!(b.pc.lock().unwrap().ran.len(), n, "nothing ran");
    assert!(b.pc.lock().unwrap().up, "the user's server still runs");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(written["started"], json!([]), "the line went");

    // The same with the stop first: owner changed under the record, stop runs nothing.
    let b = bench(ALLOWED, pc(false, true), &dir.join("second.json"));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    let n = b.pc.lock().unwrap().ran.len();
    b.pc.lock().unwrap().owner = Some(USERS);
    let stop = app.stop(2, SERVICE);
    assert_eq!(stop["result"]["ours"], false, "{stop}");
    assert_eq!(
        stop["result"]["reason"],
        "another program answers there now, so it was left as it is"
    );
    assert_eq!(b.pc.lock().unwrap().ran.len(), n);

    // And with the service down: nothing runs, the line goes.
    let b = bench(ALLOWED, pc(false, true), &dir.join("third.json"));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    let n = b.pc.lock().unwrap().ran.len();
    b.pc.lock().unwrap().up = false;
    let stop = app.stop(2, SERVICE);
    assert_eq!(stop["result"]["ours"], false, "{stop}");
    assert_eq!(stop["result"]["state"], "stopped", "{stop}");
    assert_eq!(b.pc.lock().unwrap().ran.len(), n);
}

/// #1765 review: a program in the hub's folder (where a contained app may write its data) is
/// never run, though the manifest's words passed.
#[test]
fn a_program_in_the_hubs_folder_is_refused() {
    let dir = scratch::temp_dir().join(format!("local-hubdir-{}", std::process::id()));
    let tool = dir.join("tool");
    std::fs::create_dir_all(&tool).unwrap();
    std::fs::write(tool.join("tool.exe"), b"x").unwrap();
    let pc = pc(false, true);
    pc.lock().unwrap().profile = Some(dir.display().to_string());
    let b = bench(ALLOWED, pc, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    let answer = app.start(1, SERVICE);
    assert_eq!(answer["result"]["state"], "failed", "{answer}");
    assert_eq!(answer["result"]["ours"], false, "{answer}");
    assert!(
        answer["result"]["reason"]
            .as_str()
            .unwrap()
            .starts_with(APP_WRITABLE),
        "{answer}"
    );
    assert!(b.pc.lock().unwrap().ran.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Security re-check of #1765: a program whose real path is under `%SystemRoot%` is never run,
/// though the manifest's words (a variable) passed: Windows' own programs start others from
/// their arguments.
#[test]
fn a_program_under_the_system_folder_is_refused() {
    let pc = pc(false, true);
    pc.lock().unwrap().profile = Some(r"C:\Windows".into());
    let dir = scratch::temp_dir().join(format!("local-system-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let b = bench(ALLOWED, pc, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    let answer = app.start(1, SERVICE);
    assert_eq!(answer["result"]["state"], "failed", "{answer}");
    assert_eq!(answer["result"]["ours"], false, "{answer}");
    assert!(
        answer["result"]["reason"]
            .as_str()
            .unwrap()
            .starts_with(SYSTEM_FOLDER),
        "{answer}"
    );
    assert!(b.pc.lock().unwrap().ran.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Security re-check of #1765: when the program's real path can't be read, it is refused, never
/// run as written.
#[test]
fn a_program_whose_real_path_cant_be_read_is_refused() {
    let pc = pc(false, true);
    pc.lock().unwrap().unresolved = true;
    let dir = scratch::temp_dir().join(format!("local-unresolved-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let b = bench(ALLOWED, pc, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    let answer = app.start(1, SERVICE);
    assert_eq!(answer["result"]["state"], "failed", "{answer}");
    assert!(
        answer["result"]["reason"]
            .as_str()
            .unwrap()
            .starts_with(UNRESOLVED),
        "{answer}"
    );
    assert!(b.pc.lock().unwrap().ran.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- (v1.44) stop_with_app: the hub stops what it started when Hideout quits ----

const QUIT_ALLOWED: &[&str] = &["local.service:model-server", "local.service:second-server"];

/// The manifest with `stop_with_app` on the first service (hub 1.16), and a second service of
/// the same app on port 41235 with the key set or not.
fn quit_manifest(first: Option<&str>, second: Option<&str>) -> String {
    let key = |v: Option<&str>| {
        v.map(|v| format!("stop_with_app = {v}\n"))
            .unwrap_or_default()
    };
    let base = MANIFEST
        .replace("hub = \"1.15\"", "hub = \"1.16\"")
        .replace(
            "permissions = [\"local.service:model-server\"]",
            "permissions = [\"local.service:model-server\", \"local.service:second-server\"]",
        );
    format!(
        "{}{}\n[[local_service]]\nid = \"second-server\"\nname = \"Second Server\"\n\
         start = [['%USERPROFILE%\\tool\\tool.exe', \"server\", \"start-b\"]]\n\
         stop = [['%USERPROFILE%\\tool\\tool.exe', \"server\", \"stop-b\"]]\n\
         health = \"http://127.0.0.1:41235/api/models\"\nstart_s = 20\n{}",
        base,
        key(first),
        key(second)
    )
}

/// What the quit would stop, as the hub's router names it.
fn asked(b: &Bench) -> Vec<(String, hideout_contract::local_service::LocalService)> {
    b.hub.read(|r| r.local_services_stopping_with_app())
}

fn written(b: &Bench) -> Value {
    serde_json::from_str(&std::fs::read_to_string(&b.record).unwrap()).unwrap()
}

#[test]
fn a_quit_stops_the_server_the_hub_started_and_the_record_goes() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(app.event("local.service.state")["params"]["ours"], true);
    assert!(b.pc.lock().unwrap().up);
    let services = asked(&b);
    assert_eq!(services.len(), 1, "only the one that asked");
    let done = b.local.stop_with_app(services, Duration::from_secs(10));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Stopped)]);
    assert!(!b.pc.lock().unwrap().up, "it was stopped");
    assert_eq!(
        b.pc.lock().unwrap().ran.last().unwrap(),
        r"C:\Users\someone\tool\tool.exe server stop"
    );
    assert_eq!(written(&b)["started"], json!([]), "its line went");
    assert!(!b.local.ours(APP, SERVICE));
}

#[test]
fn a_quit_never_stops_a_server_the_hub_did_not_start() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    // Found running: the user's, the hub never started it.
    let b = bench_with(&m, QUIT_ALLOWED, pc(true, true), &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["ours"], false);
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(10));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::LeftAlone)]);
    assert!(b.pc.lock().unwrap().ran.is_empty(), "nothing ran");
    assert!(b.pc.lock().unwrap().up, "the user's server still runs");

    // The hub started one, it went away, and the user's own answers there now.
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &dir.join("second.json"));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    let n = b.pc.lock().unwrap().ran.len();
    b.pc.lock().unwrap().owner = Some(USERS);
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(10));
    assert_eq!(done[0].1, QuitStop::LeftAlone);
    assert_eq!(b.pc.lock().unwrap().ran.len(), n, "nothing ran");
    assert!(b.pc.lock().unwrap().up);

    // A record from an earlier boot is nobody's.
    let record = dir.join("third.json");
    std::fs::write(
        &record,
        json!({"boot": BOOT - 10 * 60 * 10_000_000,
               "started": [{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 9}}]})
        .to_string(),
    )
    .unwrap();
    let b = bench_with(&m, QUIT_ALLOWED, pc(true, true), &record);
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(10));
    assert_eq!(done[0].1, QuitStop::LeftAlone);
    assert!(b.pc.lock().unwrap().ran.is_empty());
}

#[test]
fn without_the_key_a_quit_leaves_the_server_up() {
    let dir = scratch::temp_dir();
    // Key absent, and key false: both are today's behaviour.
    for (n, key) in [None, Some("false")].into_iter().enumerate() {
        let m = quit_manifest(key, None);
        let b = bench_with(
            &m,
            QUIT_ALLOWED,
            pc(false, true),
            &dir.join(format!("r{n}.json")),
        );
        let mut app = Raw::app(&b.hub);
        app.start(1, SERVICE);
        app.event("local.service.state");
        assert!(asked(&b).is_empty(), "the hub has nothing to stop");
        // Even handed the declaration, the service without the key is skipped.
        let all = Module::parse(&m, &Context::default())
            .unwrap()
            .local_services;
        let all: Vec<_> = all.into_iter().map(|s| (APP.to_string(), s)).collect();
        assert!(b
            .local
            .stop_with_app(all, Duration::from_secs(10))
            .is_empty());
        assert!(b.pc.lock().unwrap().up, "it stays up");
        assert!(b.local.ours(APP, SERVICE), "and is still the hub's");
        assert!(!b.pc.lock().unwrap().ran.iter().any(|c| c.ends_with("stop")));
    }
}

#[test]
fn a_stop_that_never_ends_is_bounded_by_the_quits_limit_and_keeps_the_record() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    {
        let mut pc = b.pc.lock().unwrap();
        pc.stop_hangs = true;
        pc.elapsed = Duration::ZERO;
    }
    // stop_s is 60: the quit's time (less the one read after) is what counts, on the fake clock.
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(5));
    assert_eq!(done[0].1, QuitStop::Failed);
    let elapsed = b.pc.lock().unwrap().elapsed;
    assert!(
        elapsed <= Duration::from_secs(5) + Duration::from_millis(1),
        "waited {elapsed:?}"
    );
    assert!(b.pc.lock().unwrap().up, "it still answers");
    assert!(b.local.ours(APP, SERVICE), "the line is back");
    assert_eq!(
        written(&b)["started"],
        json!([{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 7}, "image": TOOL, "boot": BOOT}])
    );
}

#[test]
fn a_stop_that_blocks_for_real_does_not_hold_the_quit() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    // The stop program never returns to the hub: the fake blocks the thread that spawns it.
    let (release, rx) = mpsc::channel::<()>();
    b.pc.lock().unwrap().stop_blocks = Some(Arc::new(Mutex::new(rx)));
    let t0 = Instant::now();
    let done = b
        .local
        .stop_with_app(asked(&b), Duration::from_millis(1500));
    let took = t0.elapsed();
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::TimedOut)]);
    assert!(took < Duration::from_secs(5), "the quit waited {took:?}");
    // Out of time, the record line is still on disk with its owner: the next Hideout can stop it.
    assert_eq!(
        written(&b)["started"],
        json!([{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 7}, "image": TOOL, "boot": BOOT}])
    );
    drop(release);
}

#[test]
fn a_stop_that_fails_keeps_the_record_so_the_next_start_sees_it() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let m = quit_manifest(Some("true"), None);
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &record);
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    b.pc.lock().unwrap().stop_fails = true;
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(10));
    assert_eq!(done[0].1, QuitStop::Failed);
    assert!(b.pc.lock().unwrap().up, "it still runs");
    assert!(b.local.ours(APP, SERVICE));
    assert_eq!(written(&b)["started"][0]["service"], SERVICE);

    // The next hub reads the line and, with the server still the hub's, can stop it.
    let same_pc = b.pc.clone();
    same_pc.lock().unwrap().stop_fails = false;
    drop(app);
    drop(b);
    let b = bench_with(&m, QUIT_ALLOWED, same_pc, &record);
    assert!(b.local.ours(APP, SERVICE), "the next start sees it");
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["ours"], true);
    let stopped = app.stop(2, SERVICE);
    assert_eq!(stopped["result"]["ours"], true, "{stopped}");
    app.event("local.service.state");
    assert!(!b.pc.lock().unwrap().up);
}

#[test]
fn two_services_stop_together_and_only_the_hubs_own() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), Some("true"));
    // Both started by the hub: both stop.
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    app.start(2, "second-server");
    app.event("local.service.state");
    assert!(b.pc.lock().unwrap().up && b.pc.lock().unwrap().up_b);
    let services = asked(&b);
    assert_eq!(services.len(), 2);
    let mut done = b.local.stop_with_app(services, Duration::from_secs(10));
    done.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        done,
        [
            (format!("{APP}/model-server"), QuitStop::Stopped),
            (format!("{APP}/second-server"), QuitStop::Stopped)
        ]
    );
    assert!(!b.pc.lock().unwrap().up && !b.pc.lock().unwrap().up_b);
    assert_eq!(written(&b)["started"], json!([]));

    // One the hub started, one it found running: the second is left up.
    let pc2 = pc(false, true);
    {
        let mut p = pc2.lock().unwrap();
        p.up_b = true;
        p.owner_b = Some(USERS);
    }
    let b = bench_with(&m, QUIT_ALLOWED, pc2, &dir.join("second.json"));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    assert_eq!(app.start(2, "second-server")["result"]["ours"], false);
    let mut done = b.local.stop_with_app(asked(&b), Duration::from_secs(10));
    done.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(done[0].1, QuitStop::Stopped);
    assert_eq!(done[1].1, QuitStop::LeftAlone);
    assert!(!b.pc.lock().unwrap().up);
    assert!(b.pc.lock().unwrap().up_b, "the user's second server stays");
}

#[test]
fn a_quit_skips_an_app_whose_grant_is_gone_or_whose_version_was_withdrawn() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let m = quit_manifest(Some("true"), None);
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &record);
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    assert_eq!(asked(&b).len(), 1, "granted: it is asked");
    // The version is withdrawn: the router holds it, connected or not.
    b.hub.act(|r| r.revoke(APP, "1.0.0", "withdrawn"));
    assert!(asked(&b).is_empty(), "withdrawn");
    // The hub restarts and the user has taken the permission back; the app isn't connected.
    let same_pc = b.pc.clone();
    drop(app);
    drop(b);
    let b = bench_with(&m, &["local.service:second-server"], same_pc, &record);
    assert!(
        b.local.ours(APP, SERVICE),
        "the record still says it is the hub's"
    );
    assert!(asked(&b).is_empty(), "no grant: not asked");
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(5));
    assert!(done.is_empty());
    assert!(b.pc.lock().unwrap().up, "it was left running");
    assert!(!b.pc.lock().unwrap().ran.iter().any(|c| c.ends_with("stop")));
}

#[test]
fn a_quit_waits_for_a_start_under_way_and_then_stops_what_it_brought_up() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    let b = bench_with(&m, QUIT_ALLOWED, pc(false, true), &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    let (release, rx) = mpsc::channel::<()>();
    b.pc.lock().unwrap().start_blocks = Some(Arc::new(Mutex::new(rx)));
    let starting = app.start(1, SERVICE);
    assert_eq!(starting["result"]["state"], "starting", "{starting}");
    let (local, services) = (b.local.clone(), asked(&b));
    let quit = std::thread::spawn(move || local.stop_with_app(services, Duration::from_secs(8)));
    // The quit is waiting on the start; letting the start finish lets it go on.
    std::thread::sleep(Duration::from_millis(200));
    assert!(!quit.is_finished(), "it waits for the start");
    drop(release);
    let done = quit.join().unwrap();
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Stopped)]);
    assert!(
        !b.pc.lock().unwrap().up,
        "what the start brought up was stopped"
    );
    assert_eq!(written(&b)["started"], json!([]));
}

// ---- (v1.47) stop = "end": the hub ends the one process it started and recorded ----

/// The manifest with `stop = "end"` (hub 1.17), `stop_with_app` on when asked.
fn end_manifest(with_app: bool) -> String {
    let base = MANIFEST.replace("hub = \"1.15\"", "hub = \"1.17\"");
    let stop = r#"stop = [['%USERPROFILE%\tool\tool.exe', "server", "stop"]]"#;
    assert!(base.contains(stop));
    let base = base.replace(stop, "stop = \"end\"");
    if with_app {
        format!("{base}stop_with_app = true\n")
    } else {
        base
    }
}

/// A bench where the hub has started the service: its process is in the fake table, the record
/// names it, and the app has been told it is running.
fn started_end(dir: &Path, with_app: bool) -> (Bench, Raw) {
    let b = bench_with(
        &end_manifest(with_app),
        ALLOWED,
        pc(false, true),
        &dir.join(RECORD_FILE),
    );
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(app.event("local.service.state")["params"]["ours"], true);
    assert_eq!(b.pc.lock().unwrap().table.len(), 1);
    (b, app)
}

fn never_ended(b: &Bench) {
    let pc = b.pc.lock().unwrap();
    assert!(pc.killed.is_empty(), "something was ended: {:?}", pc.killed);
    assert!(pc.up, "the service still answers");
}

#[test]
fn an_end_stop_ends_only_the_recorded_process_and_runs_no_command() {
    let dir = scratch::temp_dir();
    let (b, mut app) = started_end(&dir, false);
    // Other processes on the PC, one of them running the same program (the user's own copy).
    b.pc.lock().unwrap().table.extend([
        proc(
            Owner {
                pid: 7000,
                created: 5,
            },
            TOOL,
        ),
        proc(
            Owner {
                pid: 7001,
                created: 6,
            },
            r"C:\Users\someone\other\other.exe",
        ),
    ]);
    let answer = app.stop(2, SERVICE);
    assert_eq!(answer["result"]["ours"], true, "{answer}");
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "stopped", "{told}");
    let pc = b.pc.lock().unwrap();
    assert_eq!(pc.killed, [HUBS.pid]);
    assert!(pc.refused.is_empty());
    assert!(!pc.up);
    assert_eq!(pc.table.len(), 2, "the others are untouched");
    assert!(
        !pc.ran.iter().any(|c| c.ends_with("stop")),
        "no command ran: {:?}",
        pc.ran
    );
    drop(pc);
    assert!(!b.local.ours(APP, SERVICE));
    assert_eq!(written(&b)["started"], json!([]));
}

#[test]
fn a_pid_taken_over_by_another_program_is_never_ended() {
    let dir = scratch::temp_dir();
    // Another creation time under the same pid; the port listener check can't see it (the
    // listener table still says the recorded pid and time), so only the final check stops it.
    let (b, mut app) = started_end(&dir, false);
    b.pc.lock().unwrap().table[0].created = 99;
    app.stop(2, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    let pc = b.pc.lock().unwrap();
    assert_eq!((pc.killed.len(), pc.refused.clone()), (0, vec![HUBS.pid]));
    assert_eq!(pc.table.len(), 1);
    assert!(pc.up);
    drop(pc);

    // The same creation time but another program.
    let dir2 = scratch::temp_dir().join("two");
    std::fs::create_dir_all(&dir2).unwrap();
    let (b, mut app) = started_end(&dir2, false);
    b.pc.lock().unwrap().table[0].image = r"C:\Users\someone\other\other.exe".into();
    app.stop(2, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    assert_eq!(b.pc.lock().unwrap().refused, [HUBS.pid]);
    never_ended(&b);
    // The line is kept, so the user's own stop can be tried again; it is only ever checked afresh.
    assert!(b.local.ours(APP, SERVICE));
}

#[test]
fn another_listener_on_the_port_is_never_ended() {
    let dir = scratch::temp_dir();
    let (b, mut app) = started_end(&dir, false);
    // The hub's process went away and the user's own server answers there now.
    {
        let mut pc = b.pc.lock().unwrap();
        pc.owner = Some(USERS);
        pc.table = vec![proc(USERS, TOOL)];
    }
    let answer = app.stop(2, SERVICE);
    assert_eq!(answer["result"]["ours"], false, "{answer}");
    never_ended(&b);
    assert!(!b.local.ours(APP, SERVICE), "the stale line went");
    assert!(b.pc.lock().unwrap().refused.is_empty(), "never even asked");
}

#[test]
fn a_record_that_cannot_prove_the_process_ends_nothing() {
    let dir = scratch::temp_dir();
    // The program of the answering process can't be read when the hub records it.
    let pc_ = pc(false, true);
    pc_.lock().unwrap().hub_image = None;
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    app.event("local.service.state");
    let answer = app.stop(2, SERVICE);
    assert_eq!(answer["result"]["ours"], false, "{answer}");
    assert!(answer["result"]["reason"]
        .as_str()
        .unwrap()
        .contains("can't confirm"));
    never_ended(&b);

    // A line from before v1.47 (no program, no line boot) is not enough either.
    let record = dir.join("old.json");
    std::fs::write(
        &record,
        json!({"boot": BOOT,
               "started": [{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 7}}]})
        .to_string(),
    )
    .unwrap();
    let pc_ = pc(true, false);
    {
        let mut p = pc_.lock().unwrap();
        p.owner = Some(HUBS);
        p.table = vec![proc(HUBS, TOOL)];
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &record);
    assert!(b.local.ours(APP, SERVICE));
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.stop(1, SERVICE)["result"]["ours"], false);
    never_ended(&b);

    // A program the hub would not run itself (in Windows' own folder, one an app can write, or
    // that can't be resolved) is never ended, even when the record, the table and the port agree.
    for (n, image) in [
        r"C:\Windows\System32\svchost.exe",
        r"C:\Users\someone\AppData\Local\Hideout\apps\x\bad.exe",
    ]
    .into_iter()
    .enumerate()
    {
        let record = dir.join(format!("program-{n}.json"));
        std::fs::write(
            &record,
            json!({"boot": BOOT,
                   "started": [{"module": APP, "service": SERVICE,
                                "owner": {"pid": 4242, "created": 7}, "image": image,
                                "boot": BOOT}]})
            .to_string(),
        )
        .unwrap();
        let pc_ = pc(true, false);
        {
            let mut p = pc_.lock().unwrap();
            p.owner = Some(HUBS);
            p.table = vec![proc(HUBS, image)];
        }
        let b = bench_with(&end_manifest(false), ALLOWED, pc_, &record);
        let mut app = Raw::app(&b.hub);
        app.stop(1, SERVICE);
        app.event("local.service.state");
        never_ended(&b);
        assert!(
            b.pc.lock().unwrap().refused.is_empty(),
            "{image}: never asked"
        );
    }
}

#[test]
fn a_different_boot_ends_nothing() {
    let dir = scratch::temp_dir();
    // A record file from an earlier boot is nobody's (as for stop commands).
    let record = dir.join("earlier.json");
    std::fs::write(
        &record,
        json!({"boot": BOOT - 10 * 60 * 10_000_000,
               "started": [{"module": APP, "service": SERVICE,
                            "owner": {"pid": 4242, "created": 7}, "image": TOOL,
                            "boot": BOOT - 10 * 60 * 10_000_000}]})
        .to_string(),
    )
    .unwrap();
    let pc_ = pc(true, false);
    {
        let mut p = pc_.lock().unwrap();
        p.owner = Some(HUBS);
        p.table = vec![proc(HUBS, TOOL)];
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &record);
    assert!(!b.local.ours(APP, SERVICE));
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.stop(1, SERVICE)["result"]["ours"], false);
    never_ended(&b);

    // A line whose own boot is not this boot, under a file that says this one, ends nothing.
    let record = dir.join("mixed.json");
    std::fs::write(
        &record,
        json!({"boot": BOOT,
               "started": [{"module": APP, "service": SERVICE,
                            "owner": {"pid": 4242, "created": 7}, "image": TOOL,
                            "boot": BOOT - 10 * 60 * 10_000_000}]})
        .to_string(),
    )
    .unwrap();
    let pc_ = pc(true, false);
    {
        let mut p = pc_.lock().unwrap();
        p.owner = Some(HUBS);
        p.table = vec![proc(HUBS, TOOL)];
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &record);
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.stop(1, SERVICE)["result"]["ours"], false);
    never_ended(&b);

    // The PC's boot moves under a running hub (the clock jumps): the line is no longer trusted.
    let (b, mut app) = started_end(&dir.join("live"), false);
    b.pc.lock().unwrap().boot += 10 * 60 * 10_000_000;
    assert_eq!(app.stop(2, SERVICE)["result"]["ours"], false);
    never_ended(&b);
}

#[test]
fn a_service_the_hub_found_running_is_never_ended() {
    let dir = scratch::temp_dir();
    let b = bench_with(
        &end_manifest(true),
        ALLOWED,
        pc(true, true),
        &dir.join(RECORD_FILE),
    );
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["ours"], false);
    let answer = app.stop(2, SERVICE);
    assert_eq!(answer["result"]["ours"], false, "{answer}");
    never_ended(&b);
    // A quit does not end it either, though the service asked to stop with the app.
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(10));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::LeftAlone)]);
    never_ended(&b);
    assert!(b.pc.lock().unwrap().refused.is_empty());
}

#[test]
fn a_start_that_never_answers_and_left_no_program_ends_nothing() {
    let dir = scratch::temp_dir();
    let b = bench_with(
        &end_manifest(false),
        ALLOWED,
        pc(false, false),
        &dir.join(RECORD_FILE),
    );
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    assert!(b.pc.lock().unwrap().killed.is_empty());
    assert!(!b.local.ours(APP, SERVICE));
}

#[test]
fn the_end_waits_for_the_port_to_close_and_is_bounded() {
    let dir = scratch::temp_dir();
    // A slow close: the service answers three more times, then is gone; the stop waits for it.
    let (b, mut app) = started_end(&dir, false);
    b.pc.lock().unwrap().answers_after_end = 3;
    let before = b.pc.lock().unwrap().elapsed;
    app.stop(2, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "stopped", "{told}");
    let waited = b.pc.lock().unwrap().elapsed - before;
    assert!(
        waited > Duration::ZERO && waited < Duration::from_secs(5),
        "waited {waited:?}"
    );
    assert!(!b.pc.lock().unwrap().up);

    // It never closes: the wait stops at stop_s (60 s) on the fake clock, the answer is
    // `failed` (not a false `stopped`), and the line comes back for another try.
    let (b, mut app) = started_end(&dir.join("never"), false);
    b.pc.lock().unwrap().answers_after_end = u32::MAX;
    let before = b.pc.lock().unwrap().elapsed;
    app.stop(2, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    let waited = b.pc.lock().unwrap().elapsed - before;
    assert!(
        waited <= Duration::from_secs(60) + Duration::from_millis(1),
        "waited {waited:?}"
    );
    assert_eq!(b.pc.lock().unwrap().killed, [HUBS.pid]);
    assert!(b.local.ours(APP, SERVICE), "the line is back");
}

#[test]
fn stop_with_app_ends_the_recorded_process_at_a_quit() {
    let dir = scratch::temp_dir();
    let (b, _app) = started_end(&dir, true);
    let services = asked(&b);
    assert_eq!(services.len(), 1);
    assert!(services[0].1.stop.ends_process());
    let done = b.local.stop_with_app(services, Duration::from_secs(10));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Stopped)]);
    let pc = b.pc.lock().unwrap();
    assert_eq!(pc.killed, [HUBS.pid]);
    assert!(!pc.up);
    assert!(!pc.ran.iter().any(|c| c.ends_with("stop")), "no command");
    drop(pc);
    assert_eq!(
        written(&b)["started"],
        json!([]),
        "seen down: the line goes"
    );

    // A pid taken over before the quit is refused there too, and the line stays.
    let (b, _app) = started_end(&dir.join("reuse"), true);
    b.pc.lock().unwrap().table[0].created = 99;
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(10));
    assert_eq!(done[0].1, QuitStop::Failed);
    never_ended(&b);
    assert!(b.local.ours(APP, SERVICE));

    // A close that never comes is bounded by the quit's own time on the fake clock.
    let (b, _app) = started_end(&dir.join("slow"), true);
    b.pc.lock().unwrap().answers_after_end = u32::MAX;
    let before = b.pc.lock().unwrap().elapsed;
    let done = b.local.stop_with_app(asked(&b), Duration::from_secs(5));
    assert_eq!(done[0].1, QuitStop::Failed);
    let waited = b.pc.lock().unwrap().elapsed - before;
    assert!(waited <= Duration::from_secs(5), "waited {waited:?}");
    assert!(b.local.ours(APP, SERVICE), "kept for the next start");
}

#[test]
fn an_unknown_stop_value_is_a_data_error_in_the_manifest_and_on_the_wire() {
    use hideout_contract::error::ErrorId;
    for bad in ["\"kill\"", "\"End\"", "true", "7"] {
        let m = end_manifest(false).replace("stop = \"end\"", &format!("stop = {bad}"));
        let e = Module::parse(&m, &Context::default()).unwrap_err();
        assert_eq!(e.id, ErrorId::ManifestLocalService, "{bad}: {e}");
    }
    // The hub's own service takes the declaration as data too: a stop it doesn't know is not
    // read as "end", and nothing runs.
    let dir = scratch::temp_dir();
    let pc_ = pc(false, true);
    let b = bench_with(
        &end_manifest(false),
        ALLOWED,
        pc_.clone(),
        &dir.join(RECORD_FILE),
    );
    let good = Module::parse(&end_manifest(false), &Context::default())
        .unwrap()
        .local_services
        .remove(0);
    for bad in [json!("kill"), json!(7), json!({"end": true})] {
        let mut params = hideout_services::local::params(APP, &good);
        params["service"]["stop"] = bad.clone();
        let r = b.local.stop_value(params, 1, &|_| {}, &|_, _| {});
        assert!(r.is_err(), "{bad} was read");
    }
    assert!(pc_.lock().unwrap().killed.is_empty());
    assert!(pc_.lock().unwrap().ran.is_empty());
}

#[test]
fn only_a_listener_the_hub_started_is_recorded_for_an_end_stop() {
    let dir = scratch::temp_dir();
    // A program the hub's own start launched, one level down (a launcher starts the
    // interpreter that listens), is recorded and ended.
    let pc_ = pc(false, true);
    {
        let mut p = pc_.lock().unwrap();
        p.listener_parent = 4100;
        p.parent_of.insert(4100, SPAWNED.pid);
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(app.event("local.service.state")["params"]["ours"], true);
    app.stop(2, SERVICE);
    assert_eq!(
        app.event("local.service.state")["params"]["state"],
        "stopped"
    );
    assert_eq!(b.pc.lock().unwrap().killed, [HUBS.pid]);

    // Whatever else answers on the port (another program won the bind) is not recorded, so
    // nothing is ended for it later: the answer says it is running and not the hub's.
    for (n, why) in ["no parent we know", "a parent that is another program"]
        .into_iter()
        .enumerate()
    {
        let pc_ = pc(false, true);
        pc_.lock().unwrap().listener_parent = if n == 0 { 1 } else { 9999 };
        let rec = dir.join(format!("rogue-{n}.json"));
        let b = bench_with(&end_manifest(true), ALLOWED, pc_, &rec);
        let mut app = Raw::app(&b.hub);
        app.start(1, SERVICE);
        assert_eq!(
            app.event("local.service.state")["params"]["ours"],
            false,
            "{why}"
        );
        assert!(!b.local.ours(APP, SERVICE), "{why}");
        assert_eq!(app.stop(2, SERVICE)["result"]["ours"], false, "{why}");
        let done = b.local.stop_with_app(asked(&b), Duration::from_secs(5));
        assert!(done.iter().all(|d| d.1 != QuitStop::Stopped), "{why}");
        never_ended(&b);
    }

    // The program the hub spawned is gone and its pid may be another program's: no root.
    let pc_ = pc(false, true);
    pc_.lock().unwrap().root_gone = true;
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join("gone.json"));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(app.event("local.service.state")["params"]["ours"], false);
    never_ended(&b);

    // A service stopped by commands is as before: the listener need not descend from the
    // spawned program (a daemon a command left behind), and it is still the hub's.
    let pc_ = pc(false, true);
    pc_.lock().unwrap().listener_parent = 1;
    let b = bench_with(MANIFEST, ALLOWED, pc_, &dir.join("commands.json"));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(app.event("local.service.state")["params"]["ours"], true);
}

#[test]
fn another_program_taking_the_port_between_the_claim_and_the_end_is_not_ended() {
    let dir = scratch::temp_dir();
    let (b, mut app) = started_end(&dir, false);
    {
        // The claim reads the listener once (the recorded one); the next read is another's.
        let mut pc = b.pc.lock().unwrap();
        pc.owner_reads = 0;
        pc.switch_after_reads = Some(1);
    }
    app.stop(2, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    never_ended(&b);
    assert!(
        b.pc.lock().unwrap().refused.is_empty(),
        "the runner was never asked"
    );
}

// ---- (#2035) a failed or timed-out start with stop = "end" ends the root it spawned ----

/// A bench whose start never answers, with the program the hub spawns in the fake table as `root`.
fn timed_out(dir: &Path, root: Proc, hub_image: &str) -> (Bench, Raw) {
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(root);
        p.hub_image = Some(hub_image.into());
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    assert_eq!(told["params"]["ours"], false, "{told}");
    (b, app)
}

#[test]
fn a_start_that_times_out_ends_the_root_it_spawned() {
    let dir = scratch::temp_dir();
    let (b, _app) = timed_out(&dir, proc(SPAWNED, TOOL), TOOL);
    {
        let p = b.pc.lock().unwrap();
        assert_eq!(p.killed, [SPAWNED.pid]);
        assert!(p.refused.is_empty());
        assert!(p.table.is_empty());
        // Only the one start command ran: there is no stop command for "end".
        assert!(!p.ran.iter().any(|c| c.ends_with("stop")), "{:?}", p.ran);
    }
    assert!(!b.local.ours(APP, SERVICE));
    assert_eq!(written(&b)["started"], json!([]));
}

#[test]
fn a_root_whose_pid_another_program_took_over_is_not_ended() {
    let dir = scratch::temp_dir();
    // Same pid, another creation time.
    let mut other = proc(SPAWNED, TOOL);
    other.created = 99;
    let (b, _app) = timed_out(&dir, other, TOOL);
    {
        let p = b.pc.lock().unwrap();
        assert!(p.killed.is_empty(), "{:?}", p.killed);
        assert!(
            !p.refused.is_empty() && p.refused.iter().all(|&x| x == SPAWNED.pid),
            "the runner was asked and refused"
        );
        assert_eq!(p.table.len(), 1);
    }
    // Same pid and creation time, but the process runs another program than the one read at spawn.
    let dir2 = scratch::temp_dir().join("two");
    std::fs::create_dir_all(&dir2).unwrap();
    let (b, _app) = timed_out(
        &dir2,
        proc(SPAWNED, TOOL),
        r"C:\Users\someone\x\tool\tool.exe",
    );
    let p = b.pc.lock().unwrap();
    assert!(p.killed.is_empty(), "{:?}", p.killed);
    assert!(!p.refused.is_empty() && p.refused.iter().all(|&x| x == SPAWNED.pid));
}

#[test]
fn a_root_in_a_folder_it_may_not_be_in_is_not_ended() {
    let dir = scratch::temp_dir();
    let system = r"C:\Windows\tool\tool.exe";
    let (b, _app) = timed_out(&dir, proc(SPAWNED, system), system);
    let p = b.pc.lock().unwrap();
    assert!(p.killed.is_empty() && p.refused.is_empty(), "never asked");
    assert_eq!(p.table.len(), 1);
}

#[test]
fn a_root_whose_program_cannot_be_named_is_not_ended() {
    let dir = scratch::temp_dir();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.hub_image = None;
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(
        app.event("local.service.state")["params"]["state"],
        "failed"
    );
    let p = b.pc.lock().unwrap();
    assert!(p.killed.is_empty() && p.refused.is_empty());
}

#[test]
fn a_port_another_program_holds_is_never_started_so_nothing_is_ended() {
    let dir = scratch::temp_dir();
    let pc_ = pc(true, false);
    pc_.lock().unwrap().root_proc = Some(proc(SPAWNED, TOOL));
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    let told = app.start(1, SERVICE);
    assert_eq!(told["result"]["state"], "running", "{told}");
    assert_eq!(told["result"]["ours"], false, "{told}");
    let p = b.pc.lock().unwrap();
    assert!(p.ran.is_empty(), "nothing was spawned: {:?}", p.ran);
    assert!(p.killed.is_empty() && p.refused.is_empty());
    assert!(p.up, "the user's server still answers");
}

#[test]
fn a_start_command_that_does_not_spawn_leaves_nothing_to_end() {
    let dir = scratch::temp_dir();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.refuse = Some("up");
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(
        app.event("local.service.state")["params"]["state"],
        "failed"
    );
    let p = b.pc.lock().unwrap();
    assert!(p.ran.is_empty());
    assert!(p.killed.is_empty() && p.refused.is_empty());
    assert!(p.table.is_empty(), "nothing was spawned");
}

#[test]
fn a_later_command_that_does_not_spawn_ends_what_the_first_spawned() {
    let dir = scratch::temp_dir();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.refuse = Some("start");
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    assert_eq!(
        app.event("local.service.state")["params"]["state"],
        "failed"
    );
    assert_eq!(b.pc.lock().unwrap().killed, [SPAWNED.pid]);
}

// ---- (#2035 review) the check after the end, a root under the hub folder, a start that comes up ----

/// Collects the warn lines of this test binary (one logger for the process).
struct Warns;
static WARNS: Mutex<Vec<String>> = Mutex::new(Vec::new());
impl log::Log for Warns {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        WARNS.lock().unwrap().push(format!("{}", r.args()));
    }
    fn flush(&self) {}
}

#[test]
fn a_service_that_still_answers_after_its_root_was_ended_is_warned_about() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Warns).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    let still = |n: &str| {
        WARNS
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("still answers after ending") && l.contains(n))
            .count()
    };
    // The root's child keeps the port: the check after the end sees it and says so.
    let dir = scratch::temp_dir();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.answers_after_end = u32::MAX;
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    assert_eq!(b.pc.lock().unwrap().killed, [SPAWNED.pid]);
    assert_eq!(still("Model Server"), 1, "{:?}", WARNS.lock().unwrap());
    // Ending the root closed the port: no warning for this one.
    let before = still("Model Server");
    let dir2 = scratch::temp_dir().join("two");
    std::fs::create_dir_all(&dir2).unwrap();
    let (_b, _app) = timed_out(&dir2, proc(SPAWNED, TOOL), TOOL);
    assert_eq!(still("Model Server"), before);
}

#[test]
fn a_root_under_the_hubs_folder_is_not_ended() {
    let dir = scratch::temp_dir();
    let inside = format!(r"{}\tool\tool.exe", dir.display());
    let (b, _app) = timed_out(&dir, proc(SPAWNED, &inside), &inside);
    let p = b.pc.lock().unwrap();
    assert!(p.killed.is_empty() && p.refused.is_empty(), "never asked");
    assert_eq!(p.table.len(), 1);
}

#[test]
fn a_start_that_comes_up_ends_nothing() {
    let dir = scratch::temp_dir();
    let pc_ = pc(false, true);
    pc_.lock().unwrap().root_proc = Some(proc(SPAWNED, TOOL));
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "running", "{told}");
    assert_eq!(told["params"]["ours"], true, "{told}");
    let p = b.pc.lock().unwrap();
    assert!(p.killed.is_empty() && p.refused.is_empty());
    assert!(p.up);
}

// ---- (#1863) a service that answers late ----

/// A bench whose spawned program answers only at `at` on the fake clock (`start_s` is 20 s), on
/// a PC where the user's own copy of the same program also runs.
fn slow(dir: &Path, at: Duration) -> (Bench, Raw, Value) {
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.answers_from = Some(at);
        p.table.push(proc(
            Owner {
                pid: 7000,
                created: 5,
            },
            TOOL,
        ));
    }
    let b = bench_with(&end_manifest(false), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    let told = app.event("local.service.state");
    (b, app, told)
}

#[test]
fn an_answer_late_but_within_start_s_ends_nothing() {
    let dir = scratch::temp_dir();
    let (b, _app, told) = slow(&dir, Duration::from_secs(17));
    assert_eq!(told["params"]["state"], "running", "{told}");
    assert_eq!(told["params"]["ours"], true, "{told}");
    let p = b.pc.lock().unwrap();
    assert!(p.killed.is_empty() && p.refused.is_empty());
}

#[test]
fn an_answer_that_would_come_after_start_s_finds_its_program_ended() {
    let dir = scratch::temp_dir();
    let (b, mut app, told) = slow(&dir, Duration::from_secs(40));
    assert_eq!(told["params"]["state"], "failed", "{told}");
    {
        let mut p = b.pc.lock().unwrap();
        assert_eq!(p.killed, [SPAWNED.pid]);
        assert!(p.refused.is_empty());
        let left: Vec<u32> = p.table.iter().map(|x| x.pid).collect();
        assert_eq!(left, [7000], "the user's own copy is untouched");
        // Past the time it would have answered.
        p.elapsed = Duration::from_secs(60);
    }
    // Nothing is left to be found running and not the hub's: a start starts it again.
    let again = app.start(2, SERVICE);
    assert_eq!(again["result"]["state"], "starting", "{again}");
}

// ---- (#2102) a quit while a start is still under way ----

/// Waits (bounded, real time) for `what` of the fake PC.
fn until(pc: &Arc<Mutex<Pc>>, what: impl Fn(&Pc) -> bool) {
    let by = Instant::now() + WAIT;
    while !what(&pc.lock().unwrap()) {
        assert!(Instant::now() < by, "it never happened");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A bench whose start stays loading (nothing answers) until the returned sender is dropped, with
/// the program the hub spawned in the fake table as `root` beside the user's own copy of it.
fn loading(dir: &Path, manifest: &str, root: Proc) -> (Bench, Raw, mpsc::Sender<()>) {
    let (release, rx) = mpsc::channel();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(root);
        p.loading = Some(Arc::new(Mutex::new(rx)));
        p.table.push(proc(
            Owner {
                pid: 7000,
                created: 5,
            },
            TOOL,
        ));
    }
    let b = bench_with(manifest, ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    assert_eq!(app.start(1, SERVICE)["result"]["state"], "starting");
    until(&b.pc, |p| p.waiting);
    (b, app, release)
}

fn pids(b: &Bench) -> Vec<u32> {
    b.pc.lock().unwrap().table.iter().map(|p| p.pid).collect()
}

#[test]
fn a_quit_during_a_slow_start_ends_what_the_start_spawned() {
    let dir = scratch::temp_dir();
    let (b, mut app, release) = loading(&dir, &end_manifest(true), proc(SPAWNED, TOOL));
    let done = b.local.stop_with_app(asked(&b), Duration::from_millis(600));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Stopped)]);
    assert_eq!(b.pc.lock().unwrap().killed, [SPAWNED.pid]);
    assert_eq!(pids(&b), [7000], "the user's own copy is untouched");
    assert_eq!(written(&b)["started"], json!([]));
    assert!(!b.local.ours(APP, SERVICE));
    // The start the quit took over does nothing more, and nothing starts after a quit.
    let ran = b.pc.lock().unwrap().ran.len();
    // Whoever waited for that start is told how it ended.
    let told = app.event("local.service.state");
    assert_eq!(told["params"]["state"], "failed", "{told}");
    assert_eq!(told["params"]["reason"], "Hideout is quitting", "{told}");
    drop(release);
    let again = app.start(2, SERVICE);
    assert_eq!(again["result"]["state"], "failed", "{again}");
    assert_eq!(again["result"]["reason"], "Hideout is quitting", "{again}");
    assert_eq!(b.pc.lock().unwrap().ran.len(), ran, "nothing more ran");
    assert_eq!(b.pc.lock().unwrap().killed, [SPAWNED.pid]);
}

#[test]
fn a_quit_during_a_slow_start_never_ends_another_program_under_that_pid() {
    let dir = scratch::temp_dir();
    let mut other = proc(SPAWNED, TOOL);
    other.created = 99;
    let (b, _app, _release) = loading(&dir, &end_manifest(true), other);
    let done = b.local.stop_with_app(asked(&b), Duration::from_millis(600));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Failed)]);
    let p = b.pc.lock().unwrap();
    assert!(p.killed.is_empty(), "{:?}", p.killed);
    assert!(!p.refused.is_empty() && p.refused.iter().all(|&x| x == SPAWNED.pid));
}

#[test]
fn a_quit_during_a_slow_start_with_stop_commands_runs_them() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    let (b, _app, _release) = loading(&dir, &m, proc(SPAWNED, TOOL));
    let done = b.local.stop_with_app(asked(&b), Duration::from_millis(600));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Stopped)]);
    let p = b.pc.lock().unwrap();
    assert_eq!(
        p.ran.last().unwrap(),
        r"C:\Users\someone\tool\tool.exe server stop"
    );
    assert!(p.killed.is_empty() && p.refused.is_empty());
    drop(p);
    assert_eq!(written(&b)["started"], json!([]));
}

/// The quit's time runs out inside a spawn: the start itself ends what that spawn brought.
#[test]
fn a_program_spawned_after_the_quit_gave_up_waiting_is_ended_too() {
    let dir = scratch::temp_dir();
    let (release, rx) = mpsc::channel::<()>();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.start_blocks = Some(Arc::new(Mutex::new(rx)));
        p.second_pid = true;
    }
    let b = bench_with(&end_manifest(true), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let mut app = Raw::app(&b.hub);
    app.start(1, SERVICE);
    // The second start command is being spawned.
    until(&b.pc, |p| p.ran.len() == 2);
    let done = b.local.stop_with_app(asked(&b), Duration::from_millis(600));
    // (#2110) Something is still being spawned, so it is not said to be stopped.
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Failed)]);
    assert_eq!(written(&b)["started"][0]["owner"], Value::Null);
    // What the first command spawned went with the quit.
    assert_eq!(b.pc.lock().unwrap().killed, [SPAWNED.pid]);
    drop(release);
    until(&b.pc, |p| p.killed.len() == 2);
    let p = b.pc.lock().unwrap();
    assert_eq!(p.killed, [SPAWNED.pid, SECOND.pid]);
    assert!(p.table.is_empty());
}

// ---- (#2110) what a quit says about a start it cut off ----

/// `local.service.start` on a thread the test can join, so "nothing more ran" is checked after
/// the start is really over.
fn start_thread(b: &Bench) -> std::thread::JoinHandle<()> {
    let local = b.local.clone();
    let params = hideout_services::local::params(APP, &asked(b)[0].1);
    std::thread::spawn(move || local.start_value(params, 1, &|_| {}, &|_, _| {}).unwrap())
}

#[test]
fn a_quit_between_two_start_commands_never_spawns_the_second() {
    let dir = scratch::temp_dir();
    let (release, rx) = mpsc::channel::<()>();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.first_runs = Some(Arc::new(Mutex::new(rx)));
    }
    let b = bench_with(&end_manifest(true), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let starting = start_thread(&b);
    until(&b.pc, |p| p.waiting);
    let done = b.local.stop_with_app(asked(&b), Duration::from_millis(600));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Stopped)]);
    drop(release);
    starting.join().unwrap();
    let p = b.pc.lock().unwrap();
    assert_eq!(p.ran.len(), 1, "{:?}", p.ran);
    assert_eq!(p.killed, [SPAWNED.pid]);
}

#[test]
fn a_quit_while_the_start_is_finishing_waits_and_does_not_take_over() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    let b = bench_with(&m, ALLOWED, pc(false, false), &dir.join(RECORD_FILE));
    // The start never answers; its own cleanup (the stop command) blocks.
    let (release, rx) = mpsc::channel::<()>();
    b.pc.lock().unwrap().stop_blocks = Some(Arc::new(Mutex::new(rx)));
    let starting = start_thread(&b);
    until(&b.pc, |p| p.ran.iter().any(|c| c.ends_with("stop")));
    let (local, services) = (b.local.clone(), asked(&b));
    let quit = std::thread::spawn(move || local.stop_with_app(services, Duration::from_secs(2)));
    // Past half the quit's time, where a start still loading would be taken over.
    std::thread::sleep(Duration::from_millis(1300));
    assert!(!quit.is_finished(), "it waits for the start");
    drop(release);
    let done = quit.join().unwrap();
    starting.join().unwrap();
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::LeftAlone)]);
    let p = b.pc.lock().unwrap();
    let stops = p.ran.iter().filter(|c| c.ends_with("stop")).count();
    assert_eq!(stops, 1, "{:?}", p.ran);
}

#[test]
fn a_spawn_that_returns_while_the_quit_waits_for_it_is_ended_by_the_quit() {
    let dir = scratch::temp_dir();
    let (spawned, rx) = mpsc::channel::<()>();
    let (release, gate) = mpsc::channel::<()>();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.root_proc = Some(proc(SPAWNED, TOOL));
        p.second_pid = true;
        p.start_blocks = Some(Arc::new(Mutex::new(rx)));
        // The start stays in its health wait, so only the quit can end anything.
        p.loading = Some(Arc::new(Mutex::new(gate)));
    }
    let b = bench_with(&end_manifest(true), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let starting = start_thread(&b);
    until(&b.pc, |p| p.ran.len() == 2);
    let (local, services) = (b.local.clone(), asked(&b));
    let quit = std::thread::spawn(move || local.stop_with_app(services, Duration::from_secs(4)));
    // Inside the quit's wait for the spawn (from 2 s to 3 s).
    std::thread::sleep(Duration::from_millis(2400));
    drop(spawned);
    let done = quit.join().unwrap();
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Stopped)]);
    assert_eq!(b.pc.lock().unwrap().killed, [SPAWNED.pid, SECOND.pid]);
    assert!(pids(&b).is_empty());
    drop(release);
    starting.join().unwrap();
    assert_eq!(b.pc.lock().unwrap().killed, [SPAWNED.pid, SECOND.pid]);
}

#[test]
fn a_cut_off_start_whose_program_has_no_identity_is_not_said_to_be_stopped() {
    let dir = scratch::temp_dir();
    let (release, rx) = mpsc::channel::<()>();
    let pc_ = pc(false, false);
    {
        let mut p = pc_.lock().unwrap();
        p.unnamed = true;
        p.loading = Some(Arc::new(Mutex::new(rx)));
    }
    let b = bench_with(&end_manifest(true), ALLOWED, pc_, &dir.join(RECORD_FILE));
    let starting = start_thread(&b);
    until(&b.pc, |p| p.waiting);
    let done = b.local.stop_with_app(asked(&b), Duration::from_millis(600));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Failed)]);
    assert_eq!(written(&b)["started"][0]["owner"], Value::Null);
    drop(release);
    starting.join().unwrap();
    assert!(b.pc.lock().unwrap().killed.is_empty());
}

#[test]
fn a_cut_off_start_that_still_answers_after_its_stop_commands_keeps_its_line() {
    let dir = scratch::temp_dir();
    let m = quit_manifest(Some("true"), None);
    let (b, _app, _release) = loading(&dir, &m, proc(SPAWNED, TOOL));
    {
        let mut p = b.pc.lock().unwrap();
        (p.up, p.stop_fails) = (true, true);
    }
    let done = b.local.stop_with_app(asked(&b), Duration::from_millis(600));
    assert_eq!(done, [(format!("{APP}/{SERVICE}"), QuitStop::Failed)]);
    assert_eq!(written(&b)["started"][0]["service"], SERVICE);
}

/// Journey run 3 (#2123): a hub that runs no local services (a lab hub) still answers
/// `local.service.start`, after the same checks, with a failed state that says what to do;
/// it used to answer -32601 "method not found".
#[test]
fn a_hub_without_local_services_refuses_a_start_in_words_not_method_not_found() {
    let dir = scratch::temp_dir();
    let record = dir.join(RECORD_FILE);
    let b = bench(ALLOWED, pc(false, true), &record);
    b.hub.set_services(Arc::new(HostServices {
        net: None,
        mic: None,
        local: None,
    }));
    let mut app = Raw::app(&b.hub);
    let v = app.start(1, SERVICE);
    assert!(v.get("error").is_none(), "{v}");
    assert_eq!(v["result"]["state"], "failed", "{v}");
    assert_eq!(v["result"]["service"], SERVICE, "{v}");
    assert_eq!(v["result"]["ours"], false, "{v}");
    assert!(
        v["result"]["reason"]
            .as_str()
            .unwrap()
            .contains("start it yourself"),
        "{v}"
    );
    let v = app.stop(2, SERVICE);
    assert_eq!(v["result"]["state"], "stopped", "{v}");
    // The permission check still comes first.
    let b2 = bench(&[], pc(false, true), &record);
    b2.hub.set_services(Arc::new(HostServices {
        net: None,
        mic: None,
        local: None,
    }));
    let mut app = Raw::app(&b2.hub);
    assert!(denied(&app.start(1, SERVICE)).contains("needs permission"));
    assert!(b.pc.lock().unwrap().ran.is_empty());
}
