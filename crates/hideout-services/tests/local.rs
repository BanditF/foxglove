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
    LocalServices, Owner, QuitStop, Runner, Started, APP_WRITABLE, RECORD_FILE, SYSTEM_FOLDER,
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

struct Fake(Arc<Mutex<Pc>>, Instant);

struct Ended;
impl Started for Ended {
    fn wait(&mut self, _limit: Duration) -> Option<i64> {
        Some(0)
    }
}

/// A command that never ends: its wait runs out the limit on the fake clock.
struct Hangs(Arc<Mutex<Pc>>);
impl Started for Hangs {
    fn wait(&mut self, limit: Duration) -> Option<i64> {
        self.0.lock().unwrap().elapsed += limit;
        None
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
        let pc = self.0.lock().unwrap();
        if port_b(address) {
            return pc.up_b.then_some(pc.owner_b).flatten();
        }
        pc.up.then_some(pc.owner).flatten()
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
        match args.last().map(String::as_str) {
            Some("start") if pc.comes_up => {
                pc.up = true;
                pc.owner = Some(HUBS);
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
        Ok(Box::new(Ended))
    }
    fn healthy(&self, address: &LaunchAddress, _limit: Duration) -> bool {
        let pc = self.0.lock().unwrap();
        if port_b(address) {
            return pc.up_b;
        }
        assert_eq!(address.to_string(), "http://127.0.0.1:41234/api/models");
        pc.up
    }
    fn pause(&self, d: Duration) {
        self.0.lock().unwrap().elapsed += d;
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
        json!([{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 7}}])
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
        json!([{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 7}}])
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
        json!([{"module": APP, "service": SERVICE, "owner": {"pid": 4242, "created": 7}}])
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
