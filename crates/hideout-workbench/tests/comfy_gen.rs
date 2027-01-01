//! G4c (#1859): the picture and video maker as a hub-started local service. Window-free and
//! fake-only: a scripted hub, a hand-set clock, a recording gate and machine. No process is
//! started, no card is touched, nothing is read from the network.
//!
//! What must hold:
//! - The Workbench's `module.toml` entry and the pin say the same (the port, the program, the files
//!   it runs, the health address), the entry stops by ending the process, stops with the app, and its
//!   start line stays within the contract's word cap and carries no log flag (the decision on the log).
//! - A start answered `running, ours` goes on; `ours: false` never is used and never is stopped;
//!   `failed`, a start that doesn't settle, `local.denied`, another refusal and an unreadable answer
//!   are each their own code and leave nothing held.
//! - One idle deadline: armed at a job's end, disarmed by the next job, and the stop goes out only
//!   when the (fake) clock passes it. Nothing polls.
//! - Gaming mode (the `hub.gaming` fact only): nothing starts; an idle service of ours stops at once;
//!   a running job is not cut and the service stops as it ends, before the card is given back.
//! - A quit stops an idle service of ours, and says when a job runs.
//! - The stand-in gate reads gaming and the reservation before and under the card's lock, holds the
//!   lock for the whole job, and refuses a known need above a known free reading.
//! - A log line names the service and what happened, never the hub's words and never a path.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::RpcError;
use hideout_contract::local_service::Stop;
use hideout_contract::module::{Context, Module};
use hideout_workbench::route_comfy::gen::{
    answer, Admit, Gen, GenFailure, GpuGate, Hub, LockGate, Need, Quit, DENIED, HUB_SLACK_S,
    SERVICE, START_S, STOP_S,
};
use hideout_workbench::route_comfy::install::Verdict;
use hideout_workbench::route_comfy::pin::Pin;
use hideout_workbench::route_local::warm::{Clock, START, STOP};
use hideout_workbench::route_local::{Held, Machine, Ran};
use serde_json::{json, Value};

const MANIFEST: &str = include_str!("../module.toml");

// ---- the manifest and the pin ----

fn entry() -> hideout_contract::local_service::LocalService {
    let m = Module::parse(MANIFEST, &Context::default()).expect("the manifest reads");
    m.local_services
        .into_iter()
        .find(|s| s.id == SERVICE)
        .expect("the comfyui service")
}

#[test]
fn the_manifest_entry_and_the_pin_say_the_same() {
    let pin = Pin::shipped().unwrap();
    let s = entry();
    assert_eq!(s.id, pin.service);
    assert_eq!(s.start.len(), 1, "one start command");
    let cmd = &s.start[0];
    let app = format!("{}\\{}\\app", pin.root.display(), pin.folder);
    // The program and the files it runs are the pinned copy's.
    assert_eq!(cmd[0], format!("{app}\\.venv\\Scripts\\python.exe"));
    assert_eq!(cmd[2], format!("{app}\\main.py"));
    assert!(pin.start_files.iter().any(|f| f == "app/main.py"));
    let after = |flag: &str| -> &str {
        let at = cmd
            .iter()
            .position(|w| w == flag)
            .unwrap_or_else(|| panic!("{flag}"));
        &cmd[at + 1]
    };
    assert_eq!(
        after("--extra-model-paths-config"),
        format!(
            "{}\\{}\\extra_model_paths.yaml",
            pin.root.display(),
            pin.folder
        )
    );
    assert_eq!(
        after("--base-directory"),
        format!("{}\\work", pin.root.display())
    );
    // The port and the health address are the pin's address.
    let port = pin.address.rsplit(':').next().unwrap();
    assert_eq!(port, "8189");
    assert_eq!(after("--port"), port);
    assert_eq!(after("--listen"), "127.0.0.1");
    assert_eq!(s.health, format!("{}/system_stats", pin.address));
    // How it stops, and how long it may take.
    assert_eq!(
        s.stop,
        Stop::End(hideout_contract::local_service::StopWord::End)
    );
    assert!(s.stop_with_app, "the hub's backstop for a quit");
    assert_eq!(u64::from(s.start_s), START_S);
    assert_eq!(u64::from(s.stop_s), STOP_S);
    // The words the user reads name no program of the Workbench's own and no internal part.
    assert_eq!(s.name, "Picture and video maker");
    assert!(s.name.chars().count() <= hideout_contract::local_service::LOCAL_SERVICE_NAME_MAX);
    // The cap, and the log decision: no word is left for `--verbose INFO <file>`.
    assert!(cmd.len() <= hideout_contract::local_service::LOCAL_SERVICE_WORDS_MAX);
    assert_eq!(
        cmd.len(),
        hideout_contract::local_service::LOCAL_SERVICE_WORDS_MAX
    );
    assert!(!cmd.iter().any(|w| w == "--verbose" || w.ends_with(".log")));
    // The safety flags the plan chose stay.
    for flag in [
        "--disable-all-custom-nodes",
        "--disable-api-nodes",
        "--disable-metadata",
    ] {
        assert!(cmd.iter().any(|w| w == flag), "{flag}");
    }
}

#[test]
fn the_manifest_asks_for_the_service_and_the_hub_that_ends_it() {
    let m = Module::parse(MANIFEST, &Context::default()).unwrap();
    let perms: Vec<String> = m.permissions.iter().map(|c| c.to_string()).collect();
    assert!(
        perms.iter().any(|p| p == "local.service:comfyui"),
        "{perms:?}"
    );
    assert!(
        perms.iter().any(|p| p == "local.service:lm-studio"),
        "{perms:?}"
    );
    let t: toml::Value = toml::from_str(MANIFEST).unwrap();
    assert_eq!(
        t["hub"].as_str(),
        Some("1.20"),
        "stop = \"end\" needs hub 1.17, New conversation here 1.18, asks 1.19 and a button that opens a child page 1.20"
    );
}

// ---- fakes ----

#[derive(Clone)]
struct Time(Arc<Mutex<Instant>>);

impl Time {
    fn new() -> Time {
        Time(Arc::new(Mutex::new(Instant::now())))
    }
    fn clock(&self) -> Clock {
        let t = self.0.clone();
        Arc::new(move || *t.lock().unwrap())
    }
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
    fn pass(&self, s: u64) {
        *self.0.lock().unwrap() += Duration::from_secs(s);
    }
}

#[derive(Default)]
struct FakeHub {
    starts: Mutex<VecDeque<Result<Value, RpcError>>>,
    stops: Mutex<VecDeque<Result<Value, RpcError>>>,
    settles: Mutex<VecDeque<Option<Value>>>,
    /// The calls, and the gate's "gate done", in the order they happened.
    log: Arc<Mutex<Vec<String>>>,
    limits: Mutex<Vec<Duration>>,
    /// Runs inside a start call, as an event arriving while the start is out.
    on_start: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Runs inside a stop call.
    on_stop: Mutex<Option<Box<dyn FnMut() + Send>>>,
}

impl FakeHub {
    fn start(&self, r: Result<Value, RpcError>) {
        self.starts.lock().unwrap().push_back(r);
    }
    fn stop(&self, r: Result<Value, RpcError>) {
        self.stops.lock().unwrap().push_back(r);
    }
    fn settle(&self, r: Option<Value>) {
        self.settles.lock().unwrap().push_back(r);
    }
    fn calls(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|c| *c != "gate done")
            .cloned()
            .collect()
    }
}

impl Hub for FakeHub {
    fn call(&self, method: &str, service: &str) -> Result<Value, RpcError> {
        assert_eq!(service, SERVICE);
        self.log.lock().unwrap().push(method.to_string());
        if method == START {
            if let Some(f) = self.on_start.lock().unwrap().as_mut() {
                f();
            }
        }
        if method == STOP {
            if let Some(f) = self.on_stop.lock().unwrap().as_mut() {
                f();
            }
        }
        let q = if method == START {
            &self.starts
        } else {
            &self.stops
        };
        q.lock()
            .unwrap()
            .pop_front()
            .expect("an unscripted hub call")
    }
    fn settle(&self, service: &str, limit: Duration) -> Option<Value> {
        assert_eq!(service, SERVICE);
        self.log.lock().unwrap().push("settle".into());
        self.limits.lock().unwrap().push(limit);
        self.settles.lock().unwrap().pop_front().flatten()
    }
}

fn denied() -> RpcError {
    RpcError {
        code: 5,
        message: "not allowed".into(),
        data: Some(
            json!({"id": DENIED, "reason": r"C:\Users\fox\secret\python.exe is not allowed"}),
        ),
    }
}

/// A gate that answers from a script and keeps the order of what happened.
struct FakeGate {
    next: Mutex<VecDeque<Admit>>,
    rechecks: Mutex<VecDeque<Admit>>,
    held: AtomicUsize,
    asked: Mutex<Vec<Need>>,
    order: Arc<Mutex<Vec<String>>>,
}

impl FakeGate {
    fn new(order: &Arc<Mutex<Vec<String>>>) -> Arc<FakeGate> {
        Arc::new(FakeGate {
            next: Mutex::new(VecDeque::new()),
            rechecks: Mutex::new(VecDeque::new()),
            held: AtomicUsize::new(0),
            asked: Mutex::new(Vec::new()),
            order: order.clone(),
        })
    }
}

impl GpuGate for FakeGate {
    fn admit(&self, need: Need) -> Admit {
        self.asked.lock().unwrap().push(need);
        let a = self.next.lock().unwrap().pop_front().unwrap_or(Admit::Go);
        if a == Admit::Go {
            self.held.fetch_add(1, Ordering::SeqCst);
        }
        a
    }
    fn recheck(&self) -> Admit {
        self.rechecks
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Admit::Go)
    }
    fn done(&self) {
        self.order.lock().unwrap().push("gate done".into());
        if self.held.load(Ordering::SeqCst) > 0 {
            self.held.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

struct Rig {
    gen: Arc<Gen>,
    hub: Arc<FakeHub>,
    gate: Arc<FakeGate>,
    time: Time,
    lines: Arc<Mutex<Vec<String>>>,
    order: Arc<Mutex<Vec<String>>>,
}

fn rig() -> Rig {
    let hub = Arc::new(FakeHub::default());
    let order = hub.log.clone();
    let gate = FakeGate::new(&order);
    let time = Time::new();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink_lines = lines.clone();
    let gen = Arc::new(Gen::new(
        &Pin::shipped().unwrap(),
        hub.clone(),
        gate.clone(),
        time.clock(),
        Arc::new(move |l: &str| sink_lines.lock().unwrap().push(l.to_string())),
        Arc::new(|| Verdict::Ok),
    ));
    Rig {
        gen,
        hub,
        gate,
        time,
        lines,
        order,
    }
}

fn up(r: &Rig) {
    r.hub.start(Ok(answer("running", true)));
    r.gen.begin_job(Need::default()).expect("starts");
}

// ---- start ----

#[test]
fn a_start_the_hub_answers_running_and_ours_goes_on() {
    let r = rig();
    up(&r);
    assert!(r.gen.ours());
    assert!(r.gen.running());
    assert_eq!(r.hub.calls(), [START]);
    assert_eq!(r.gate.held.load(Ordering::SeqCst), 1);
    assert_eq!(r.gen.deadline(), None, "no idle stop while a job runs");
    assert_eq!(r.gen.begin_job(Need::default()), Err(GenFailure::Busy));
}

#[test]
fn a_service_that_is_not_ours_is_refused_and_never_stopped() {
    let r = rig();
    r.hub.start(Ok(answer("running", false)));
    assert_eq!(r.gen.begin_job(Need::default()), Err(GenFailure::PortTaken));
    assert!(!r.gen.ours());
    assert_eq!(
        r.gate.held.load(Ordering::SeqCst),
        0,
        "the card is given back"
    );
    assert_eq!(r.gen.deadline(), None, "nothing of ours to idle out");
    assert_eq!(r.gen.on_quit(), Quit::Nothing);
    r.gen.on_gaming(true);
    r.time.pass(3600);
    assert!(!r.gen.on_deadline());
    assert_eq!(
        r.hub.calls(),
        [START],
        "no stop for what the hub did not start"
    );
}

#[test]
fn failed_stopped_and_unsettled_starts_are_a_failed_start() {
    for state in ["failed", "stopped"] {
        let r = rig();
        r.hub.start(Ok(answer(state, false)));
        assert_eq!(
            r.gen.begin_job(Need::default()),
            Err(GenFailure::StartFailed),
            "{state}"
        );
        assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
        assert!(!r.gen.running());
    }
    // Starting, then the hub's event says failed.
    let r = rig();
    r.hub.start(Ok(answer("starting", false)));
    r.hub.settle(Some(answer("failed", false)));
    assert_eq!(
        r.gen.begin_job(Need::default()),
        Err(GenFailure::StartFailed)
    );
    // Starting, and nothing settles within the limit (the manifest's start_s + the slack).
    let r = rig();
    r.hub.start(Ok(answer("starting", false)));
    r.hub.settle(None);
    assert_eq!(
        r.gen.begin_job(Need::default()),
        Err(GenFailure::StartFailed)
    );
    assert_eq!(
        *r.hub.limits.lock().unwrap(),
        [Duration::from_secs(START_S + STOP_S + HUB_SLACK_S)]
    );
    assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
}

#[test]
fn starting_then_running_and_ours_goes_on() {
    let r = rig();
    r.hub.start(Ok(answer("starting", false)));
    r.hub.settle(Some(answer("running", true)));
    r.gen.begin_job(Need::default()).unwrap();
    assert!(r.gen.ours());
    assert_eq!(r.hub.calls(), [START, "settle"]);
}

#[test]
fn a_start_the_user_has_not_allowed_is_its_own_code() {
    let r = rig();
    r.hub.start(Err(denied()));
    assert_eq!(
        r.gen.begin_job(Need::default()),
        Err(GenFailure::NotAllowed)
    );
    assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
    assert!(!r.gen.running());
}

#[test]
fn another_refusal_and_an_unreadable_answer_are_codes_too() {
    let r = rig();
    r.hub.start(Err(RpcError::new(-32601, "no such method")));
    assert_eq!(
        r.gen.begin_job(Need::default()),
        Err(GenFailure::HubRefused { code: -32601 })
    );
    for odd in [
        json!({"service": SERVICE, "state": "sleeping"}),
        json!("up"),
        json!({"service": "other", "state": "running", "ours": true}),
    ] {
        let r = rig();
        r.hub.start(Ok(odd));
        assert_eq!(
            r.gen.begin_job(Need::default()),
            Err(GenFailure::Unreadable)
        );
        assert!(r.gen.ours(), "recorded: a quit asks the hub to stop it");
    }
}

// ---- idle ----

#[test]
fn the_idle_stop_is_one_deadline_armed_at_the_end_and_disarmed_by_the_next_job() {
    let r = rig();
    up(&r);
    r.gen.end_job();
    assert_eq!(
        r.gate.held.load(Ordering::SeqCst),
        0,
        "the card goes back at the end"
    );
    let due = r.gen.deadline().expect("armed");
    assert_eq!(
        due,
        r.time.now() + Duration::from_secs(Pin::shipped().unwrap().generator_idle_s)
    );
    // Not yet: nothing goes out.
    r.time.pass(59);
    assert!(!r.gen.on_deadline());
    assert_eq!(r.hub.calls(), [START]);
    // A job before the deadline disarms it, and the service that answers is reused.
    r.hub.start(Ok(answer("running", true)));
    r.gen.begin_job(Need::default()).unwrap();
    assert_eq!(r.gen.deadline(), None);
    r.time.pass(600);
    assert!(!r.gen.on_deadline());
    // The end arms it again from then; at the deadline the hub is asked once.
    r.gen.end_job();
    r.hub.stop(Ok(answer("stopped", true)));
    r.time.pass(60);
    assert!(r.gen.on_deadline());
    assert!(!r.gen.ours());
    assert_eq!(r.gen.deadline(), None);
    assert!(!r.gen.on_deadline(), "once");
    assert_eq!(r.hub.calls(), [START, START, STOP]);
}

#[test]
fn a_start_the_hub_says_failed_is_never_recorded_as_ours() {
    let r = rig();
    r.hub.start(Ok(answer("failed", false)));
    assert_eq!(
        r.gen.begin_job(Need::default()),
        Err(GenFailure::StartFailed)
    );
    assert!(!r.gen.ours(), "the hub took its record line away");
    assert_eq!(r.gen.deadline(), None);
    assert_eq!(r.gen.on_quit(), Quit::Nothing);
    assert_eq!(
        r.hub.calls(),
        [START],
        "no stop is asked for what is not ours"
    );
    // The same after a service that was ours, then a failed start.
    let r = rig();
    up(&r);
    r.gen.end_job();
    r.hub.start(Ok(answer("failed", false)));
    assert_eq!(
        r.gen.begin_job(Need::default()),
        Err(GenFailure::StartFailed)
    );
    assert!(!r.gen.ours());
    r.time.pass(120);
    assert!(!r.gen.on_deadline());
    assert_eq!(r.hub.calls(), [START, START]);
}

#[test]
fn a_stop_the_hub_refuses_leaves_it_ours_and_is_not_retried_by_polling() {
    let r = rig();
    up(&r);
    r.gen.end_job();
    r.hub.stop(Err(RpcError::new(5, "no")));
    r.time.pass(60);
    assert!(r.gen.on_deadline());
    assert!(r.gen.ours());
    assert_eq!(r.gen.deadline(), None);
    assert!(!r.gen.on_deadline());
    assert_eq!(r.hub.calls(), [START, STOP]);
}

// ---- gaming ----

#[test]
fn gaming_holds_every_start() {
    let r = rig();
    r.gen.on_gaming(true);
    assert_eq!(r.gen.begin_job(Need::default()), Err(GenFailure::Gaming));
    assert!(r.hub.calls().is_empty());
    assert!(r.gate.asked.lock().unwrap().is_empty(), "no card is taken");
    // Off again: the next job starts.
    r.gen.on_gaming(false);
    up(&r);
    assert!(r.gen.running());
}

#[test]
fn gaming_turning_on_stops_an_idle_service_of_ours_at_once() {
    let r = rig();
    up(&r);
    r.gen.end_job();
    assert!(r.gen.deadline().is_some());
    r.hub.stop(Ok(answer("stopped", true)));
    r.gen.on_gaming(true);
    assert!(!r.gen.ours());
    assert_eq!(r.gen.deadline(), None);
    assert_eq!(r.hub.calls(), [START, STOP]);
    // The same word again changes nothing.
    r.gen.on_gaming(true);
    assert_eq!(r.hub.calls(), [START, STOP]);
}

#[test]
fn gaming_during_a_job_cuts_nothing_and_the_end_stops_it_before_the_card_goes_back() {
    let r = rig();
    up(&r);
    r.gen.on_gaming(true);
    assert!(r.gen.running(), "the job is not cut");
    assert_eq!(r.hub.calls(), [START]);
    r.hub.stop(Ok(answer("stopped", true)));
    r.gen.end_job();
    assert_eq!(
        r.hub.calls(),
        [START, STOP],
        "stopped at once, no idle wait"
    );
    assert_eq!(r.gen.deadline(), None);
    assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
    // The stop is asked of the hub before the card is given back.
    assert_eq!(*r.order.lock().unwrap(), [START, STOP, "gate done"]);
    assert!(!r.gen.ours());
}

#[test]
fn the_gate_can_say_gaming_the_card_a_reservation_busy_or_too_little_room() {
    let cases = [
        (Admit::Gaming, GenFailure::Gaming),
        (Admit::Reserved, GenFailure::Reserved),
        (Admit::Busy, GenFailure::GpuBusy),
        (
            Admit::Room {
                need_mib: 20_000,
                free_mib: 4_000,
            },
            GenFailure::Room {
                need_mib: 20_000,
                free_mib: 4_000,
            },
        ),
    ];
    for (admit, failure) in cases {
        let r = rig();
        r.gate.next.lock().unwrap().push_back(admit);
        assert_eq!(r.gen.begin_job(Need { mib: Some(20_000) }), Err(failure));
        assert!(r.hub.calls().is_empty(), "nothing is asked of the hub");
        assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
        assert_eq!(*r.gate.asked.lock().unwrap(), [Need { mib: Some(20_000) }]);
    }
}

#[test]
fn a_game_that_begins_during_the_start_stops_the_service_and_refuses_the_job() {
    let r = rig();
    let g = r.gen.clone();
    // The event arrives while the hub's start is out: it must not wait for the start.
    *r.hub.on_start.lock().unwrap() = Some(Box::new(move || g.on_gaming(true)));
    r.hub.start(Ok(answer("running", true)));
    r.hub.stop(Ok(answer("stopped", true)));
    assert_eq!(r.gen.begin_job(Need::default()), Err(GenFailure::Gaming));
    assert_eq!(r.hub.calls(), [START, STOP]);
    assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
    assert!(!r.gen.ours() && !r.gen.running());
    assert_eq!(*r.order.lock().unwrap(), [START, STOP, "gate done"]);
}

#[test]
fn a_game_the_gate_sees_after_the_start_is_refused_the_same_way() {
    for (admit, failure) in [
        (Admit::Gaming, GenFailure::Gaming),
        (Admit::Reserved, GenFailure::Reserved),
    ] {
        let r = rig();
        r.gate.rechecks.lock().unwrap().push_back(admit);
        r.hub.start(Ok(answer("running", true)));
        r.hub.stop(Ok(answer("stopped", true)));
        assert_eq!(r.gen.begin_job(Need::default()), Err(failure));
        assert_eq!(r.hub.calls(), [START, STOP]);
        assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
        assert!(!r.gen.running());
    }
}

#[test]
fn a_quit_during_the_start_does_not_wait_and_stops_it_when_it_settles() {
    let r = rig();
    let g = r.gen.clone();
    let seen = Arc::new(Mutex::new(None));
    let s2 = seen.clone();
    *r.hub.on_start.lock().unwrap() = Some(Box::new(move || {
        *s2.lock().unwrap() = Some(g.on_quit());
    }));
    r.hub.start(Ok(answer("running", true)));
    r.hub.stop(Ok(answer("stopped", true)));
    assert_eq!(r.gen.begin_job(Need::default()), Err(GenFailure::Quitting));
    assert_eq!(*seen.lock().unwrap(), Some(Quit::JobRunning));
    assert_eq!(r.hub.calls(), [START, STOP]);
    assert!(!r.gen.ours());
    assert_eq!(r.gate.held.load(Ordering::SeqCst), 0);
}

#[test]
fn gaming_and_quit_events_never_wait_on_a_start_that_is_out() {
    let r = rig();
    let g = r.gen.clone();
    *r.hub.on_start.lock().unwrap() = Some(Box::new(move || {
        // All of these take Gen's lock: with it held across the start this would never return.
        g.on_gaming(true);
        g.on_gaming(false);
        assert!(!g.running());
        let _ = g.ours();
        let _ = g.deadline();
        assert!(!g.on_deadline());
    }));
    r.hub.start(Ok(answer("running", true)));
    r.gen.begin_job(Need::default()).unwrap();
    assert!(r.gen.running());
}

#[test]
fn a_start_that_never_settled_is_recorded_so_a_quit_stops_it() {
    let r = rig();
    r.hub.start(Ok(answer("starting", false)));
    r.hub.settle(None);
    assert_eq!(
        r.gen.begin_job(Need::default()),
        Err(GenFailure::StartFailed)
    );
    assert!(r.gen.ours(), "never left running unrecorded");
    r.hub.stop(Ok(answer("stopped", true)));
    assert_eq!(r.gen.on_quit(), Quit::Stopped);
    assert_eq!(r.hub.calls().last().map(String::as_str), Some(STOP));
    assert!(!r.gen.ours());
}

/// What the hub really answers a stop it refuses: not its record, or not running, with `ours: false`.
fn refusals() -> Vec<Value> {
    vec![
        json!({"service": SERVICE, "state": "running", "ours": false,
               "reason": "Hideout didn't start it, so it was left as it is"}),
        json!({"service": SERVICE, "state": "running", "ours": false,
               "reason": "another program answers there now, so it was left as it is"}),
        json!({"service": SERVICE, "state": "stopped", "ours": false, "reason": "it isn't running"}),
    ]
}

#[test]
fn a_stop_the_hub_refuses_with_ours_false_clears_the_flag_and_is_not_reported_as_stopped() {
    for refusal in refusals() {
        // A start that never settled is soft-ours; the hub's refusal ends that for good.
        let r = rig();
        r.hub.start(Ok(answer("starting", false)));
        r.hub.settle(None);
        let _ = r.gen.begin_job(Need::default());
        assert!(r.gen.ours());
        r.hub.stop(Ok(refusal.clone()));
        assert_eq!(r.gen.on_quit(), Quit::Nothing, "nothing stopped: {refusal}");
        assert!(!r.gen.ours());
        // Nothing sends it again: not a second quit, not gaming.
        assert_eq!(r.gen.on_quit(), Quit::Nothing);
        r.gen.on_gaming(true);
        assert_eq!(r.hub.calls(), [START, "settle", STOP]);
    }
}

#[test]
fn a_stop_that_leaves_it_answering_with_ours_true_stays_ours() {
    let r = rig();
    up(&r);
    r.gen.end_job();
    r.hub.stop(Ok(
        json!({"service": SERVICE, "state": "starting", "ours": true,
        "reason": "it is still starting, so it was left running"}),
    ));
    r.time.pass(60);
    assert!(r.gen.on_deadline());
    assert!(r.gen.ours());
}

#[test]
fn no_job_begins_while_a_stop_is_out_and_none_stops_under_a_job() {
    // Order 1: a job is asked while the idle stop is out: Busy, and nothing is started.
    let r = rig();
    up(&r);
    r.gen.end_job();
    r.time.pass(60);
    let g = r.gen.clone();
    let seen = Arc::new(Mutex::new(None));
    let s2 = seen.clone();
    *r.hub.on_stop.lock().unwrap() = Some(Box::new(move || {
        *s2.lock().unwrap() = Some(g.begin_job(Need::default()));
    }));
    r.hub.stop(Ok(answer("stopped", true)));
    assert!(r.gen.on_deadline());
    assert_eq!(*seen.lock().unwrap(), Some(Err(GenFailure::Busy)));
    assert_eq!(
        r.hub.calls(),
        [START, STOP],
        "no start went out under the stop"
    );
    // Once it is answered a job begins as usual.
    r.hub.start(Ok(answer("running", true)));
    r.gen.begin_job(Need::default()).unwrap();
    // Order 2: the stop is asked while a start is out: it waits for the start (a quit is
    // deferred, the deadline does not fire), so nothing ends a job that is being admitted.
    let r = rig();
    let g = r.gen.clone();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    *r.hub.on_start.lock().unwrap() = Some(Box::new(move || {
        s2.lock().unwrap().push(g.on_deadline());
        s2.lock().unwrap().push(g.on_quit() == Quit::Stopped);
    }));
    r.hub.start(Ok(answer("running", true)));
    r.hub.stop(Ok(answer("stopped", true)));
    r.gen.begin_job(Need::default()).unwrap_err();
    assert_eq!(*seen.lock().unwrap(), [false, false]);
}

// ---- quit ----

#[test]
fn a_quit_stops_an_idle_service_of_ours_and_says_when_a_job_runs() {
    let r = rig();
    assert_eq!(r.gen.on_quit(), Quit::Nothing);
    up(&r);
    assert_eq!(r.gen.on_quit(), Quit::JobRunning);
    assert_eq!(
        r.hub.calls(),
        [START],
        "a job is the job client's to interrupt first"
    );
    r.gen.end_job();
    r.hub.stop(Ok(answer("stopped", true)));
    assert_eq!(r.gen.on_quit(), Quit::Stopped);
    assert_eq!(r.gen.deadline(), None);
    assert_eq!(r.hub.calls(), [START, STOP]);
}

// ---- the log lines ----

#[test]
fn log_lines_name_the_service_and_never_the_hubs_words_or_a_path() {
    let r = rig();
    r.hub.start(Err(denied()));
    let _ = r.gen.begin_job(Need::default());
    r.hub.start(Ok(answer("failed", false)));
    let _ = r.gen.begin_job(Need::default());
    r.hub.start(Ok(answer("running", false)));
    let _ = r.gen.begin_job(Need::default());
    up(&r);
    r.gen.on_gaming(true);
    r.hub.stop(Err(denied()));
    r.gen.end_job();
    let lines = r.lines.lock().unwrap().clone();
    assert!(lines.len() >= 8, "{lines:?}");
    for l in &lines {
        assert!(l.starts_with("workbench: comfyui: "), "{l}");
        assert!(!l.contains(":\\") && !l.contains('\\'), "a path in {l}");
        assert!(
            !l.contains("Users") && !l.contains("fox") && !l.contains("secret"),
            "{l}"
        );
        assert!(l.chars().count() <= 240);
    }
    assert!(
        lines.iter().any(|l| l.contains("code 5 id local.denied")),
        "{lines:?}"
    );
}

// ---- the stand-in gate ----

struct Card {
    gaming: AtomicBool,
    reserved: AtomicBool,
    free: AtomicU64,
    /// The lock is held by someone else.
    taken: AtomicBool,
    locks: AtomicUsize,
    live: Arc<AtomicUsize>,
    /// Runs while the lock is waited for (a game starting).
    during_wait: Mutex<Option<Box<dyn FnMut() + Send>>>,
    waits: Mutex<Vec<Duration>>,
}

struct Guard(Arc<AtomicUsize>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Card {
    fn new() -> Arc<Card> {
        Arc::new(Card {
            gaming: AtomicBool::new(false),
            reserved: AtomicBool::new(false),
            free: AtomicU64::new(0),
            taken: AtomicBool::new(false),
            locks: AtomicUsize::new(0),
            live: Arc::new(AtomicUsize::new(0)),
            during_wait: Mutex::new(None),
            waits: Mutex::new(Vec::new()),
        })
    }
}

impl Machine for Card {
    fn list(&self, _limit: Duration) -> Option<Value> {
        None
    }
    fn tool_present(&self) -> bool {
        false
    }
    fn run_tool(&self, _args: &[String], _limit: Duration) -> Ran {
        Ran::NotStarted
    }
    fn free_vram_mib(&self) -> Option<u64> {
        match self.free.load(Ordering::SeqCst) {
            0 => None,
            n => Some(n),
        }
    }
    fn reserved_file(&self) -> bool {
        self.reserved.load(Ordering::SeqCst)
    }
    fn gaming(&self) -> bool {
        self.gaming.load(Ordering::SeqCst)
    }
    fn lock(&self, purpose: &str, wait: Duration, waiting: &mut dyn FnMut()) -> Option<Held> {
        assert_eq!(purpose, "Workbench: make a picture or video");
        self.locks.fetch_add(1, Ordering::SeqCst);
        self.waits.lock().unwrap().push(wait);
        if let Some(f) = self.during_wait.lock().unwrap().as_mut() {
            f();
        }
        if self.taken.load(Ordering::SeqCst) {
            waiting();
            return None;
        }
        self.live.fetch_add(1, Ordering::SeqCst);
        Some(Held::new(Guard(self.live.clone())))
    }
}

fn gate(card: &Arc<Card>) -> LockGate {
    LockGate::new(card.clone(), Duration::from_secs(120))
}

#[test]
fn the_gate_holds_the_lock_for_the_whole_job_and_gives_it_back_once() {
    let card = Card::new();
    let g = gate(&card);
    assert_eq!(g.admit(Need::default()), Admit::Go);
    assert_eq!(card.live.load(Ordering::SeqCst), 1);
    assert_eq!(*card.waits.lock().unwrap(), [Duration::from_secs(120)]);
    // One job at a time: a second ask is busy without a second lock.
    assert_eq!(g.admit(Need::default()), Admit::Busy);
    assert_eq!(card.locks.load(Ordering::SeqCst), 1);
    g.done();
    assert_eq!(card.live.load(Ordering::SeqCst), 0);
    g.done();
    assert_eq!(g.admit(Need::default()), Admit::Go);
}

#[test]
fn the_gate_reads_gaming_and_the_reservation_before_and_under_the_lock() {
    let card = Card::new();
    let g = gate(&card);
    card.gaming.store(true, Ordering::SeqCst);
    assert_eq!(g.admit(Need::default()), Admit::Gaming);
    assert_eq!(
        card.locks.load(Ordering::SeqCst),
        0,
        "no lock is waited for"
    );
    assert_eq!(g.recheck(), Admit::Gaming);
    card.gaming.store(false, Ordering::SeqCst);
    assert_eq!(g.recheck(), Admit::Go);
    card.reserved.store(true, Ordering::SeqCst);
    assert_eq!(g.recheck(), Admit::Reserved);
    assert_eq!(g.admit(Need::default()), Admit::Reserved);
    assert_eq!(card.locks.load(Ordering::SeqCst), 0);
    card.reserved.store(false, Ordering::SeqCst);
    // A game starts while the lock is waited for: the lock is given back at once.
    let c = card.clone();
    *card.during_wait.lock().unwrap() =
        Some(Box::new(move || c.gaming.store(true, Ordering::SeqCst)));
    assert_eq!(g.admit(Need::default()), Admit::Gaming);
    assert_eq!(card.live.load(Ordering::SeqCst), 0);
    *card.during_wait.lock().unwrap() = None;
    let c = card.clone();
    card.gaming.store(false, Ordering::SeqCst);
    *card.during_wait.lock().unwrap() =
        Some(Box::new(move || c.reserved.store(true, Ordering::SeqCst)));
    assert_eq!(g.admit(Need::default()), Admit::Reserved);
    assert_eq!(card.live.load(Ordering::SeqCst), 0);
}

#[test]
fn the_gate_is_busy_when_the_lock_stays_held_by_another_job() {
    let card = Card::new();
    card.taken.store(true, Ordering::SeqCst);
    let g = gate(&card);
    assert_eq!(g.admit(Need::default()), Admit::Busy);
    assert_eq!(card.live.load(Ordering::SeqCst), 0);
    card.taken.store(false, Ordering::SeqCst);
    assert_eq!(
        g.admit(Need::default()),
        Admit::Go,
        "the failed ask left nothing held"
    );
}

#[test]
fn the_gate_refuses_only_a_known_need_above_a_known_free_reading() {
    let card = Card::new();
    let g = gate(&card);
    card.free.store(4_000, Ordering::SeqCst);
    assert_eq!(
        g.admit(Need { mib: Some(20_000) }),
        Admit::Room {
            need_mib: 20_000,
            free_mib: 4_000
        }
    );
    assert_eq!(
        card.live.load(Ordering::SeqCst),
        0,
        "the lock is given back"
    );
    // An unknown need runs, a fitting need runs, an unknown reading runs.
    assert_eq!(g.admit(Need::default()), Admit::Go);
    g.done();
    assert_eq!(g.admit(Need { mib: Some(4_000) }), Admit::Go);
    g.done();
    card.free.store(0, Ordering::SeqCst);
    assert_eq!(g.admit(Need { mib: Some(20_000) }), Admit::Go);
}

#[test]
fn gen_with_the_stand_in_gate_holds_the_card_across_the_job() {
    let card = Card::new();
    let hub = Arc::new(FakeHub::default());
    let time = Time::new();
    let gen = Gen::new(
        &Pin::shipped().unwrap(),
        hub.clone(),
        Arc::new(gate(&card)),
        time.clock(),
        Arc::new(|_: &str| {}),
        Arc::new(|| Verdict::Ok),
    );
    hub.start(Ok(answer("running", true)));
    gen.begin_job(Need::default()).unwrap();
    assert_eq!(card.live.load(Ordering::SeqCst), 1);
    // Gaming through the hub's fact: the machine's flag is the gate's, the app sets both.
    card.gaming.store(true, Ordering::SeqCst);
    gen.on_gaming(true);
    hub.stop(Ok(answer("stopped", true)));
    gen.end_job();
    assert_eq!(card.live.load(Ordering::SeqCst), 0);
    assert_eq!(gen.begin_job(Need::default()), Err(GenFailure::Gaming));
}

// ---- the start check of the pinned copy (G4f part 2) ----

type Checked = (Gen, Arc<FakeHub>, Arc<FakeGate>, Arc<Mutex<Vec<String>>>);

fn gen_checked(verdict: Verdict) -> Checked {
    let hub = Arc::new(FakeHub::default());
    let gate = FakeGate::new(&hub.log.clone());
    let time = Time::new();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let gen = Gen::new(
        &Pin::shipped().unwrap(),
        hub.clone(),
        gate.clone(),
        time.clock(),
        Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_string())),
        Arc::new(move || verdict.clone()),
    );
    (gen, hub, gate, lines)
}

#[test]
fn a_start_reads_the_pinned_copy_first_and_a_missing_or_changed_one_starts_nothing() {
    for (verdict, want) in [
        (Verdict::NotInstalled, GenFailure::NotSetUp),
        (
            Verdict::NeedsRepair {
                first: r"C:\secret\main.py".into(),
            },
            GenFailure::Changed,
        ),
    ] {
        let (gen, hub, gate, lines) = gen_checked(verdict);
        hub.start(Ok(answer("running", true)));
        assert_eq!(gen.begin_job(Need::default()), Err(want));
        // The card isn't taken, the hub isn't asked, nothing is marked ours, no idle stop is armed.
        assert!(hub.calls().is_empty(), "{:?}", hub.calls());
        assert_eq!(gate.held.load(Ordering::SeqCst), 0);
        assert!(!gen.ours() && !gen.running());
        assert_eq!(gen.deadline(), None);
        // The log says which way, and never the first difference (it can hold a path).
        let log = lines.lock().unwrap().join(
            "
",
        );
        assert!(log.contains("job not started"), "{log}");
        assert!(!log.contains("secret"), "{log}");
        // Nothing is left started: the next ask is not Busy.
        assert_ne!(gen.begin_job(Need::default()), Err(GenFailure::Busy));
    }
}

#[test]
fn a_copy_that_matches_its_record_starts_as_before() {
    let (gen, hub, _, _) = gen_checked(Verdict::Ok);
    hub.start(Ok(answer("running", true)));
    gen.begin_job(Need::default()).expect("starts");
    assert!(gen.ours() && gen.running());
    assert_eq!(hub.calls(), [START]);
}
