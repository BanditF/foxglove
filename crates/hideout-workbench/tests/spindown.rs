//! SD1 through the app: the idle spindown, and a Send on a conversation whose engine still runs
//! after its model was let go. Window-free and mock-only: the fake ACP agent (`hideout-fake-acp`,
//! built by hideout-acp, a pinned copy in a scratch install folder), a recorded machine standing
//! in for the model server and its `lms` tool, a hand-set clock, isolated stores in scratch
//! folders next to the test binary. No GPU, no LM Studio, no window.
//!
//! What must hold:
//! - After the idle time with nothing holding it the model of ours is unloaded and the running
//!   engine stays; the next Send on it loads the model again under the same name and context
//!   (one load, no new engine) and the reply comes. With the model still loaded a Send loads
//!   nothing.
//! - A reload that memory no longer allows closes the idle engine and starts as usual: a new
//!   load at a size that fits, the session resumed, the shorter-memory line said, the model not
//!   unloaded for the engine that goes.
//! - Gaming wins: no reload while it is on (the existing words, with Retry), and a reload whose
//!   load ends after it began is unloaded and refused.
//! - A Stop during a reload frees the page at once; the engine and the model stay.
//! - A running reply holds the timer; another app's model is never unloaded.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::engine::FilePin;
use hideout_acp::model::{Failure, TurnEnd};
use hideout_acp::scenario::{from_transcript, Scenario, Step};
use hideout_acp::{EngineSpec, Lifecycle, Limits};
use hideout_workbench::live::{Input, Setup};
use hideout_workbench::route_local::warm::{Alarm, Warm, Warmth};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
use hideout_workbench::service::{Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const OTHER_MODEL: &str = "qwen/qwen3.8-27b";
const FAKE: &str = "hideout-fake-acp.exe";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");

/// The server and its tool: loads and unloads instances by identifier, as `lms` does.
struct Fake {
    models: Mutex<Vec<Value>>,
    runs: Mutex<Vec<Vec<String>>>,
    ran: Condvar,
    gaming: AtomicBool,
    /// The next list read panics (a bug in a thread of the app).
    panic_on_list: AtomicBool,
    free: Mutex<Option<u64>>,
    /// The free memory once something is unloaded (None keeps it).
    free_after_unload: Mutex<Option<u64>>,
    /// Run while a load runs, after the instance is listed.
    in_load: Mutex<Option<Box<dyn FnMut() + Send>>>,
}

impl Fake {
    fn new() -> Fake {
        let entry = |key: &str, gib: u64| json!({"key": key, "size_bytes": gib << 30, "loaded_instances": []});
        Fake {
            models: Mutex::new(vec![entry(MODEL, 21), entry(OTHER_MODEL, 17)]),
            runs: Mutex::new(vec![]),
            ran: Condvar::new(),
            gaming: AtomicBool::new(false),
            panic_on_list: AtomicBool::new(false),
            free: Mutex::new(Some(30_000)),
            free_after_unload: Mutex::new(None),
            in_load: Mutex::new(None),
        }
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }

    fn of(&self, verb: &str) -> Vec<Vec<String>> {
        self.runs().into_iter().filter(|r| r[0] == verb).collect()
    }

    fn wait_for(&self, verb: &str, n: usize) -> bool {
        let runs = self.runs.lock().unwrap();
        let (runs, _) = self
            .ran
            .wait_timeout_while(runs, WAIT, |r| {
                r.iter().filter(|x| x[0] == verb).count() < n
            })
            .unwrap();
        runs.iter().filter(|x| x[0] == verb).count() >= n
    }

    /// The instances loaded now, as (model, identifier).
    fn instances(&self) -> Vec<(String, String)> {
        let mut v = vec![];
        for m in self.models.lock().unwrap().iter() {
            for i in m["loaded_instances"].as_array().into_iter().flatten() {
                v.push((
                    m["key"].as_str().unwrap().into(),
                    i["id"].as_str().unwrap().into(),
                ));
            }
        }
        v
    }

    fn ours(&self) -> Vec<String> {
        self.instances()
            .into_iter()
            .filter(|(m, _)| m == MODEL)
            .map(|(_, i)| i)
            .collect()
    }

    /// Another app loaded `model` as `instance`.
    fn other_app_loads(&self, model: &str, instance: &str) {
        for m in self.models.lock().unwrap().iter_mut() {
            if m["key"] == model {
                m["loaded_instances"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id": instance, "config": {"context_length": 8192}}));
            }
        }
    }

    /// The server lets our instances go by itself (its TTL).
    fn ttl_unloads_ours(&self) {
        for m in self.models.lock().unwrap().iter_mut() {
            if m["key"] == MODEL {
                m["loaded_instances"] = json!([]);
            }
        }
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        if self.panic_on_list.swap(false, Ordering::SeqCst) {
            panic!("a panic in the reload thread, on purpose");
        }
        Some(json!({"models": self.models.lock().unwrap().clone()}))
    }
    fn tool_present(&self) -> bool {
        true
    }
    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        let mut models = self.models.lock().unwrap();
        match args.first().map(String::as_str) {
            Some("load") => {
                let pos = |k: &str| args.iter().position(|a| a == k).unwrap();
                let ctx: u64 = args[pos("--context-length") + 1].parse().unwrap();
                for m in models.iter_mut() {
                    if m["key"] == args[1].as_str() {
                        m["loaded_instances"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"id": args[pos("--identifier") + 1],
                                   "config": {"context_length": ctx}}));
                    }
                }
            }
            Some("unload") => {
                if let Some(f) = *self.free_after_unload.lock().unwrap() {
                    *self.free.lock().unwrap() = Some(f);
                }
                for m in models.iter_mut() {
                    m["loaded_instances"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|i| i["id"] != args[1].as_str());
                }
            }
            _ => {}
        }
        drop(models);
        self.runs.lock().unwrap().push(args.to_vec());
        self.ran.notify_all();
        if args.first().map(String::as_str) == Some("load") {
            if let Some(f) = self.in_load.lock().unwrap().as_mut() {
                f();
            }
        }
        Ran::Exited(0)
    }
    fn free_vram_mib(&self) -> Option<u64> {
        *self.free.lock().unwrap()
    }
    fn reserved_file(&self) -> bool {
        false
    }
    fn gaming(&self) -> bool {
        self.gaming.load(Ordering::SeqCst)
    }
    fn set_gaming(&self, on: bool) {
        self.gaming.store(on, Ordering::SeqCst);
    }
    fn lock(&self, _: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        Some(Held::new(()))
    }
}

// ---------------------------------------------------------------------------------------------
// The world: a scratch root with the store, a folder to work in, the fake agent's install.

struct World {
    root: PathBuf,
    data: PathBuf,
    den: PathBuf,
    spec: EngineSpec,
    install: PathBuf,
    machine: Arc<Fake>,
    /// How far the hand-set clock has gone.
    clock: Arc<Mutex<Duration>>,
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-spindown-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let fake = exe.parent().unwrap().parent().unwrap().join(FAKE);
    assert!(
        fake.is_file(),
        "{} isn't built: run the workspace's tests (cargo test --workspace) or build hideout-acp \
         first",
        fake.display()
    );
    fake
}

fn world(name: &str) -> World {
    let root = scratch(name);
    let (data, den, install) = (
        root.join("data"),
        root.join("fox den"),
        root.join("install"),
    );
    for d in [&data, &den, &install] {
        std::fs::create_dir_all(d).unwrap();
    }
    let bytes = std::fs::read(fake_exe()).unwrap();
    std::fs::write(install.join(FAKE), &bytes).unwrap();
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let claude = hideout_acp::claude_agent();
    let mut env = BTreeMap::new();
    env.insert("CLAUDE_AGENT_ACP_PROTOCOL".to_string(), "v1".to_string());
    let spec = EngineSpec {
        id: claude.id.clone(),
        name: claude.name.clone(),
        version: claude.version.clone(),
        program: FAKE.into(),
        args: vec![],
        env,
        key_var: claude.key_var.clone(),
        route_var: claude.route_var.clone(),
        config_dir_var: claude.config_dir_var.clone(),
        safe_mode: claude.safe_mode.clone(),
        memory_mib: 512,
        archive: None,
        files: vec![FilePin {
            path: FAKE.into(),
            sha256,
        }],
        session_meta: claude.session_meta.clone(),
        notes_files: claude.notes_files.clone(),
        routes: claude.routes.clone(),
        short_name: claude.short_name.clone(),
    };
    World {
        root,
        data,
        den,
        spec,
        install,
        machine: Arc::new(Fake::new()),
        clock: Arc::new(Mutex::new(Duration::ZERO)),
    }
}

fn scenario(turns: Vec<Vec<Step>>) -> Scenario {
    Scenario {
        session: from_transcript(A0_S1)[0].session.clone(),
        resume: true,
        load: true,
        close: Some("ok".into()),
        turns,
        ..Scenario::default()
    }
}

fn chunk(t: &str) -> Step {
    Step::Update(
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}),
    )
}

/// Three quick replies, for the turns the fake agent really gets.
fn quick() -> Scenario {
    scenario(vec![
        vec![chunk("One.")],
        vec![chunk("Two.")],
        vec![chunk("Three.")],
    ])
}

/// The app on `w`'s store with the page's warm-up on a hand-set clock (it shares the route and
/// the machine, as the real app does).
fn app(w: &World, sc: &Scenario) -> (Service, Warm) {
    app_with(w, sc, None)
}

fn app_with(w: &World, sc: &Scenario, lifecycle: Option<Lifecycle>) -> (Service, Warm) {
    let route = Arc::new(Mutex::new(LocalRoute::new(LocalSpec::shipped())));
    app_on(w, sc, lifecycle, route)
}

/// [`app_with`] on a route the test keeps, to hold its lock.
fn app_on(
    w: &World,
    sc: &Scenario,
    lifecycle: Option<Lifecycle>,
    route: Arc<Mutex<LocalRoute>>,
) -> (Service, Warm) {
    let path = w.root.join("sc.json");
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    let parent: BTreeMap<String, OsString> = ["SYSTEMROOT", "PATH"]
        .into_iter()
        .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v)))
        .collect();
    let setup = Setup {
        spec: w.spec.clone(),
        install: Some(w.install.clone()),
        lookup: None,
        config_dir: w.root.join("engine-config"),
        extra_args: vec![path.display().to_string()],
        parent: Some(Arc::new(move |n: &str| parent.get(n).cloned())),
        limits: Limits {
            call: WAIT,
            ..Limits::default()
        },
        route: route.clone(),
        machine: w.machine.clone(),
        search: None,
        settings: None,
    };
    let mut a = Service::live(
        Store::open(&w.data).0,
        Engine::claude_local(MODEL),
        "i1",
        setup,
    );
    if let Some(l) = lifecycle {
        a.set_lifecycle(l);
    }
    let tx = a.sender();
    let (base, clock) = (Instant::now(), w.clock.clone());
    let warm = Warm::shared(
        route,
        w.machine.clone(),
        Arc::new(move || {
            let _ = tx.send(Input::Wake);
        }),
        Arc::new(move || base + *clock.lock().unwrap()),
    );
    (a.with_local(warm.clone(), Alarm::default()), warm)
}

// ---------------------------------------------------------------------------------------------
// The hub's side, in process.

fn sent(w: &[u8]) -> Vec<Value> {
    String::from_utf8(w.to_vec())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn hub(app: &mut Service, msg: Value) -> Vec<Value> {
    let mut s = Session::new(io::empty(), Vec::new());
    s.handle_line(&msg.to_string(), app).unwrap();
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
}

fn call(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
}

fn event(id: &str, node: &str, kind: &str, value: Value) -> Value {
    call(
        "ui.event",
        json!({"panel": format!("{PANEL}.{id}"), "node": node, "kind": kind, "value": value}),
    )
}

fn answer(out: &[Value]) -> &Value {
    out.iter().find(|m| m["id"] == 7).expect("an answer")
}

/// The hub tells the app the fact's value (a `facts.changed` it subscribed to).
fn gaming(app: &mut Service, on: bool) -> Vec<Value> {
    hub(
        app,
        json!({"jsonrpc": "2.0", "method": "facts.changed",
               "params": {"subscription": 2, "key": "hub.gaming", "value": on}}),
    )
}

fn visible(app: &mut Service) -> Vec<Value> {
    let out = hub(
        app,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": PANEL, "state": "visible"}}),
    );
    // (#1946) A page coming into sight starts no warm-up: these tests need one running, so
    // the user's wake is stood in for here.
    if let Some(w) = app.warm() {
        w.begin();
    }
    out
}

fn send_new(app: &mut Service, w: &World, text: &str) -> String {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let id = answer(&out)["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let out = hub(
        app,
        event(&id, "wb-pick", "picked", json!(w.den.display().to_string())),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    send(app, &id, text);
    id
}

fn send(app: &mut Service, id: &str, text: &str) {
    let out = hub(app, event(id, "wb-composer", "submit", json!(text)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
}

fn retry(app: &mut Service, id: &str, turn: usize) {
    let out = hub(
        app,
        event(id, &format!("t{turn}-retry"), "click", Value::Null),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
}

fn until(app: &mut Service, what: &str, mut done: impl FnMut(&Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left);
        // The app's loop flushes after every input: the timer's holds are set there.
        let mut s = Session::new(io::empty(), Vec::new());
        app.flush(&mut s).unwrap();
    }
}

fn end_of(app: &Service, id: &str, n: usize) -> Option<TurnEnd> {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .and_then(|t| t.end.clone())
}

fn ended(app: &Service, id: &str, n: usize) -> bool {
    end_of(app, id, n).is_some()
}

fn replied(app: &Service, id: &str, n: usize) -> bool {
    matches!(end_of(app, id, n), Some(TurnEnd::Stopped(_)))
}

/// The hand-set clock goes on by `secs` and the loop looks at the timer (a flush).
fn pass(w: &World, a: &mut Service, secs: u64) {
    *w.clock.lock().unwrap() += Duration::from_secs(secs);
    let mut s = Session::new(io::empty(), Vec::new());
    a.flush(&mut s).unwrap();
}

/// One conversation with a first reply, the model loaded and ready.
fn first_reply(w: &World, sc: &Scenario) -> (Service, Warm, String) {
    let (mut a, warm) = app(w, sc);
    visible(&mut a);
    let id = send_new(&mut a, w, "Hi");
    until(&mut a, "the first reply", |a| ended(a, &id, 0));
    assert!(replied(&a, &id, 0), "{:?}", end_of(&a, &id, 0));
    assert!(a.is_live(&id));
    (a, warm, id)
}

/// The identifier a load run was given, and its context.
fn load_of(run: &[String]) -> (String, String) {
    let at = |k: &str| run.iter().position(|a| a == k).unwrap();
    (
        run[at("--identifier") + 1].clone(),
        run[at("--context-length") + 1].clone(),
    )
}

/// The timer runs out and the spindown unloads the model; the engine lives on.
fn spin_down(w: &World, a: &mut Service, idle: u64) {
    pass(w, a, idle);
    assert!(w.machine.wait_for("unload", 1), "{:?}", w.machine.runs());
    assert!(w.machine.ours().is_empty());
}

// ---------------------------------------------------------------------------------------------

#[test]
fn a_send_after_the_spindown_loads_the_model_again_for_the_running_engine() {
    let w = world("reload");
    let (mut a, warm, id) = first_reply(&w, &quick());
    let first = w.machine.of("load")[0].clone();
    // Not before the idle time (120 s in the data).
    pass(&w, &mut a, 119);
    assert!(w.machine.of("unload").is_empty());
    spin_down(&w, &mut a, 1);
    assert!(a.is_live(&id), "the engine lives on its own 10-minute rule");
    assert_eq!(warm.warmth(), Warmth::Cold);
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    assert!(replied(&a, &id, 1), "{:?}", end_of(&a, &id, 1));
    let loads = w.machine.of("load");
    assert_eq!(loads.len(), 2, "{:?}", w.machine.runs());
    assert_eq!(loads[0], first);
    assert_eq!(
        loads[1], first,
        "the same model, name, TTL, context and share"
    );
    let verbs: Vec<_> = w.machine.runs().iter().map(|r| r[0].clone()).collect();
    assert_eq!(verbs, ["load", "unload", "load"]);
    assert_eq!(
        w.machine.ours(),
        [load_of(&first).0],
        "one instance, under the same name"
    );
    assert!(
        matches!(warm.warmth(), Warmth::Ready { .. }),
        "ready again, so idle counts"
    );
    // And the next idle period unloads it again.
    pass(&w, &mut a, 120);
    assert!(w.machine.wait_for("unload", 2));
    a.shutdown();
}

#[test]
fn a_send_while_the_model_is_still_loaded_loads_nothing_and_a_ttl_unload_is_found_too() {
    let w = world("present");
    let (mut a, _, id) = first_reply(&w, &quick());
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    assert!(replied(&a, &id, 1));
    assert_eq!(
        (w.machine.of("load").len(), w.machine.of("unload").len()),
        (1, 0)
    );
    // The server's own TTL let it go (the app never unloaded it): the same reload.
    w.machine.ttl_unloads_ours();
    send(&mut a, &id, "Once more");
    until(&mut a, "the third reply", |a| ended(a, &id, 2));
    assert!(replied(&a, &id, 2), "{:?}", end_of(&a, &id, 2));
    assert_eq!(w.machine.of("load").len(), 2);
    assert_eq!(w.machine.ours().len(), 1);
    a.shutdown();
}

#[test]
fn when_memory_no_longer_allows_it_the_idle_engine_is_closed_and_the_start_is_the_usual_one() {
    let w = world("memory");
    let (mut a, warm, id) = first_reply(&w, &quick());
    let session = a.conversation(&id).unwrap().session.clone();
    let first = w.machine.of("load")[0].clone();
    spin_down(&w, &mut a, 600);
    // A game took graphics memory meanwhile: the whole context no longer fits, 131K does.
    *w.machine.free.lock().unwrap() = Some(26_000);
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    assert!(replied(&a, &id, 1), "{:?}", end_of(&a, &id, 1));
    let loads = w.machine.of("load");
    assert_eq!(loads.len(), 2, "{:?}", w.machine.runs());
    let (second_id, second_ctx) = load_of(&loads[1]);
    assert_ne!(second_id, load_of(&first).0, "a new load for a new engine");
    assert_eq!(second_ctx, "131072");
    assert_eq!(
        w.machine.of("unload").len(),
        1,
        "the model isn't unloaded for the engine that goes"
    );
    assert_eq!(w.machine.ours(), [second_id]);
    assert_eq!(
        a.conversation(&id).unwrap().session,
        session,
        "the session is resumed"
    );
    assert!(
        a.conversation(&id).unwrap().memory_short.is_some(),
        "the shorter-memory line says it"
    );
    assert!(a.is_live(&id));
    assert!(matches!(warm.warmth(), Warmth::Ready { .. }));
    a.shutdown();
}

#[test]
fn gaming_refuses_a_reload_with_the_words_and_retry_loads_it_after_the_game() {
    let w = world("gaming");
    let (mut a, _, id) = first_reply(&w, &quick());
    spin_down(&w, &mut a, 600);
    // Gaming mode on, the app not yet told (the route reads the flag live where it loads).
    w.machine.gaming.store(true, Ordering::SeqCst);
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    assert_eq!(end_of(&a, &id, 1), Some(TurnEnd::Failed(Failure::Gaming)));
    assert_eq!(w.machine.of("load").len(), 1, "{:?}", w.machine.runs());
    assert!(a.is_live(&id), "the engine stays");
    // Off again: Retry loads the model for it and the reply comes.
    w.machine.gaming.store(false, Ordering::SeqCst);
    retry(&mut a, &id, 1);
    until(&mut a, "the reply", |a| ended(a, &id, 2));
    assert!(replied(&a, &id, 2), "{:?}", end_of(&a, &id, 2));
    assert_eq!(w.machine.of("load").len(), 2);
    a.shutdown();
}

#[test]
fn gaming_turning_on_while_the_reload_loads_unloads_what_it_loaded_and_refuses() {
    let w = world("gaming-load");
    let (mut a, warm, id) = first_reply(&w, &quick());
    spin_down(&w, &mut a, 600);
    let m = w.machine.clone();
    *w.machine.in_load.lock().unwrap() =
        Some(Box::new(move || m.gaming.store(true, Ordering::SeqCst)));
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    assert_eq!(end_of(&a, &id, 1), Some(TurnEnd::Failed(Failure::Gaming)));
    assert_eq!(w.machine.of("load").len(), 2, "it began before gaming did");
    assert!(
        w.machine.ours().is_empty(),
        "and ended unloaded: {:?}",
        w.machine.runs()
    );
    assert_eq!(w.machine.of("unload").len(), 2);
    assert_eq!(
        warm.warmth(),
        Warmth::Cold,
        "not ready for a model that is gone"
    );
    a.shutdown();
}

#[test]
fn the_app_told_of_gaming_closes_the_idle_engine_and_the_send_is_refused_without_a_load() {
    let w = world("gaming-told");
    let (mut a, _, id) = first_reply(&w, &quick());
    spin_down(&w, &mut a, 600);
    gaming(&mut a, true);
    assert!(!a.is_live(&id), "idle engines close when gaming begins");
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    assert_eq!(end_of(&a, &id, 1), Some(TurnEnd::Failed(Failure::Gaming)));
    assert_eq!(w.machine.of("load").len(), 1);
    a.shutdown();
}

#[test]
fn stop_during_a_reload_frees_the_page_and_the_engine_and_the_model_stay() {
    let w = world("stop");
    let (mut a, warm, id) = first_reply(&w, &quick());
    spin_down(&w, &mut a, 600);
    let (loading, in_load) = mpsc::channel();
    let (go, wait_go) = mpsc::channel::<()>();
    *w.machine.in_load.lock().unwrap() = Some(Box::new(move || {
        let _ = loading.send(());
        let _ = wait_go.recv_timeout(WAIT);
    }));
    send(&mut a, &id, "Again");
    in_load
        .recv_timeout(WAIT)
        .expect("the reload's load is running");
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    assert!(
        matches!(end_of(&a, &id, 1), Some(TurnEnd::Stopped(_))),
        "{:?}",
        end_of(&a, &id, 1)
    );
    go.send(()).unwrap();
    *w.machine.in_load.lock().unwrap() = None;
    until(&mut a, "the load to end", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    assert!(a.is_live(&id), "the engine stays");
    assert_eq!(w.machine.ours().len(), 1, "and so does its model");
    assert!(
        warm.deadline().is_some(),
        "no turn is left counted: idle counts again"
    );
    // The next Send finds the model there and loads nothing.
    send(&mut a, &id, "Once more");
    until(&mut a, "the reply", |a| ended(a, &id, 2));
    assert!(replied(&a, &id, 2), "{:?}", end_of(&a, &id, 2));
    assert_eq!(w.machine.of("load").len(), 2);
    a.shutdown();
}

#[test]
fn a_running_reply_holds_the_timer_and_its_end_starts_it_again() {
    let w = world("reply");
    let sc = scenario(vec![vec![chunk("Working on it."), Step::Stall]]);
    let (mut a, warm) = app(&w, &sc);
    visible(&mut a);
    let id = send_new(&mut a, &w, "One");
    until(&mut a, "the reply to start", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.thread.turns.first().is_some_and(|t| !t.items.is_empty()))
    });
    pass(&w, &mut a, 100_000);
    assert!(
        w.machine.of("unload").is_empty(),
        "a reply (a tool, a card) runs: no spindown"
    );
    assert_eq!(warm.deadline(), None);
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| ended(a, &id, 0));
    assert!(warm.deadline().is_some());
    pass(&w, &mut a, 119);
    assert!(
        w.machine.of("unload").is_empty(),
        "counted from the reply's end"
    );
    pass(&w, &mut a, 1);
    assert!(w.machine.wait_for("unload", 1));
    a.shutdown();
}

#[test]
fn another_apps_model_is_never_unloaded_by_a_spindown_or_a_reload() {
    let w = world("other");
    let (mut a, _, id) = first_reply(&w, &quick());
    // Another app has a model loaded on the same server, and an instance of ours' model too.
    w.machine.other_app_loads(OTHER_MODEL, "their-instance");
    w.machine.other_app_loads(MODEL, "their-copy");
    let ours = w.machine.ours();
    assert_eq!(ours.len(), 2);
    pass(&w, &mut a, 600);
    assert!(w.machine.wait_for("unload", 1));
    let unloads = w.machine.of("unload");
    assert_eq!(unloads.len(), 1, "{unloads:?}");
    assert!(
        unloads[0][1].starts_with("hideout-workbench-"),
        "{unloads:?}"
    );
    let left: Vec<_> = w.machine.instances().into_iter().map(|(_, i)| i).collect();
    assert!(
        left.contains(&"their-instance".to_string()) && left.contains(&"their-copy".to_string())
    );
    // The model is loaded (by the other app's copy): a Send finds it there, whatever the
    // instance, and never loads a second copy beside it or unloads that one.
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    assert_eq!(
        w.machine.of("load").len(),
        1,
        "no second copy: {:?}",
        w.machine.runs()
    );
    assert_eq!(w.machine.of("unload").len(), 1);
    a.shutdown();
}

#[test]
fn a_quit_unloads_our_model_only_and_never_asks_the_hub_to_stop_a_server_with_others_on_it() {
    // SD7: the app's own quit path (the hub's pipe closing) is the unload by identifier; the
    // server stop is the hub's and runs from its own list, never from here.
    let w = world("quit");
    let (mut a, warm, _) = first_reply(&w, &quick());
    w.machine.other_app_loads(OTHER_MODEL, "their-instance");
    let mine = w.machine.ours();
    assert_eq!(mine.len(), 1);
    a.shutdown();
    assert_eq!(
        w.machine.of("unload"),
        [vec!["unload".to_string(), mine[0].clone()]]
    );
    let left: Vec<_> = w.machine.instances().into_iter().map(|(_, i)| i).collect();
    assert_eq!(left, ["their-instance"], "another app's model stays");
    assert!(
        w.machine
            .runs()
            .iter()
            .all(|r| r[0] == "load" || r[0] == "unload"),
        "no server or daemon command: {:?}",
        w.machine.runs()
    );
    assert!(
        !warm
            .take_asks()
            .contains(&hideout_workbench::route_local::warm::Ask::Stop),
        "a quit asks the hub for no stop"
    );
    // Nothing loaded at the quit (the server's TTL let it go): nothing is run.
    let w = world("quit-empty");
    let (mut a, _, _) = first_reply(&w, &quick());
    w.machine.ttl_unloads_ours();
    a.shutdown();
    assert!(w.machine.of("unload").is_empty(), "{:?}", w.machine.runs());
}

#[test]
fn a_conversation_waiting_for_room_holds_the_timer_too() {
    let w = world("room");
    let sc = scenario(vec![
        vec![chunk("Working on it."), Step::Stall],
        vec![chunk("Two.")],
    ]);
    let (mut a, warm) = app_with(&w, &sc, Some(Lifecycle::new(Duration::from_secs(600), 1)));
    visible(&mut a);
    let first = send_new(&mut a, &w, "One");
    until(&mut a, "the first reply to start", |a| {
        a.conversation(&first)
            .is_some_and(|c| c.thread.turns.first().is_some_and(|t| !t.items.is_empty()))
    });
    let second = send_new(&mut a, &w, "Two");
    assert!(!a.is_live(&second), "no room: it waits");
    pass(&w, &mut a, 100_000);
    assert!(w.machine.of("unload").is_empty(), "{:?}", w.machine.runs());
    assert_eq!(warm.deadline(), None);
    // The first is stopped: the second gets its room (a new engine, its own reply) and loads
    // nothing more.
    hub(&mut a, event(&first, "wb-stop", "click", Value::Null));
    until(&mut a, "the second to start", |a| {
        a.conversation(&second)
            .is_some_and(|c| c.thread.turns.first().is_some_and(|t| !t.items.is_empty()))
    });
    assert_eq!(w.machine.of("load").len(), 1, "{:?}", w.machine.runs());
    hub(&mut a, event(&second, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| ended(a, &second, 0));
    assert!(
        warm.deadline().is_some(),
        "no turn or wait is left: idle counts again"
    );
    a.shutdown();
}

#[test]
fn a_panic_in_the_reload_thread_ends_the_turn_and_releases_the_timer() {
    let w = world("panic");
    let (mut a, warm, id) = first_reply(&w, &quick());
    spin_down(&w, &mut a, 600);
    w.machine.panic_on_list.store(true, Ordering::SeqCst);
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    assert_eq!(
        end_of(&a, &id, 1),
        Some(TurnEnd::Failed(Failure::ReadyCheck)),
        "the words say the check failed, not a thread"
    );
    assert!(a.is_live(&id), "the engine stays");
    assert_eq!(w.machine.of("load").len(), 1);
    // No turn is left counted: the timer counts again (the model is gone, the server isn't
    // the hub's, so a Retry is what comes next, and it works).
    retry(&mut a, &id, 1);
    until(&mut a, "the reply", |a| ended(a, &id, 2));
    assert!(replied(&a, &id, 2), "{:?}", end_of(&a, &id, 2));
    assert!(warm.deadline().is_some());
    a.shutdown();
}

// (#1848) Another program's model in the way: the card's press.

/// Another app holds `acme/other` (not in the data) and leaves no room for either model.
fn crowded(w: &World) {
    w.machine
        .models
        .lock()
        .unwrap()
        .push(json!({"key": "acme/other", "size_bytes": 30u64 << 30,
        "loaded_instances": [{"id": "acme/other", "config": {"context_length": 8192}}]}));
    *w.machine.free.lock().unwrap() = Some(2_000);
    *w.machine.free_after_unload.lock().unwrap() = Some(30_000);
}

fn press(app: &mut Service, id: &str, node: &str) -> Value {
    let out = hub(app, event(id, node, "click", Value::Null));
    answer(&out).clone()
}

fn refused_as_other_loaded(app: &mut Service, id: &str, turn: usize) {
    until(app, "the card", |a| end_of(a, id, turn).is_some());
    match end_of(app, id, turn) {
        Some(TurnEnd::Failed(Failure::OtherLoaded {
            loads,
            can_unload: true,
            in_use: None,
            ..
        })) => assert_eq!(
            loads,
            [("acme/other".to_string(), "acme/other".to_string())]
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_press_unloads_the_named_model_once_and_the_message_is_answered() {
    let w = world("unload-press");
    crowded(&w);
    let (mut app, _) = app(&w, &quick());
    visible(&mut app);
    let id = send_new(&mut app, &w, "hello");
    refused_as_other_loaded(&mut app, &id, 0);
    assert!(
        w.machine.runs().is_empty(),
        "no press, nothing run: {:?}",
        w.machine.runs()
    );
    // A Retry is an ordinary send: it never unloads.
    retry(&mut app, &id, 0);
    refused_as_other_loaded(&mut app, &id, 1);
    assert!(w.machine.runs().is_empty());
    // The older card's press is gone; the newest one's works.
    assert!(press(&mut app, &id, "t0-unload").get("error").is_some());
    assert!(press(&mut app, &id, "t1-unload").get("error").is_none());
    until(&mut app, "the reply", |a| end_of(a, &id, 2).is_some());
    assert!(
        matches!(end_of(&app, &id, 2), Some(TurnEnd::Stopped(_))),
        "{:?}",
        end_of(&app, &id, 2)
    );
    assert_eq!(
        w.machine.of("unload"),
        [["unload".to_string(), "acme/other".to_string()]]
    );
    assert_eq!(w.machine.of("load").len(), 1);
    // Pressed again, late: no such control, nothing run.
    assert!(press(&mut app, &id, "t1-unload").get("error").is_some());
    assert_eq!(w.machine.of("unload").len(), 1);
}

#[test]
fn a_turn_that_ended_another_way_has_no_unload_control() {
    let w = world("unload-none");
    let (mut app, _) = app(&w, &quick());
    let id = send_new(&mut app, &w, "hello");
    until(&mut app, "the reply", |a| end_of(a, &id, 0).is_some());
    w.machine.other_app_loads(OTHER_MODEL, "theirs");
    assert!(press(&mut app, &id, "t0-unload").get("error").is_some());
    assert!(press(&mut app, &id, "t9-unload").get("error").is_some());
    assert!(w.machine.of("unload").is_empty());
}

#[test]
fn a_press_while_gaming_unloads_nothing() {
    let w = world("unload-gaming");
    crowded(&w);
    let (mut app, _) = app(&w, &quick());
    let id = send_new(&mut app, &w, "hello");
    refused_as_other_loaded(&mut app, &id, 0);
    gaming(&mut app, true);
    assert!(press(&mut app, &id, "t0-unload").get("error").is_none());
    until(&mut app, "the refusal", |a| end_of(a, &id, 1).is_some());
    assert_eq!(end_of(&app, &id, 1), Some(TurnEnd::Failed(Failure::Gaming)));
    assert!(w.machine.runs().is_empty(), "{:?}", w.machine.runs());
}

/// The words of the newest turn's card, as the page draws them.
fn card(app: &Service, id: &str) -> String {
    let c = app.conversation(id).unwrap();
    match c.thread.turns.last().and_then(|t| t.end.clone()) {
        Some(TurnEnd::Failed(f)) => hideout_workbench::page::failure_words_for(&f, "Claude", false),
        other => format!("{other:?}"),
    }
}

/// A second conversation, on the quick helper.
fn send_quick(app: &mut Service, w: &World, text: &str) -> String {
    let out = hub(
        app,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let id = answer(&out)["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let option = hideout_workbench::keyroute::role_option(Some("quick helper"), QUICK);
    let out = hub(app, event(&id, "wb-route", "change", json!(option)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    let out = hub(
        app,
        event(&id, "wb-pick", "picked", json!(w.den.display().to_string())),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    send(app, &id, text);
    id
}

const QUICK: &str = "inkling-2-mini";

/// Another app holds the deep thinker; the quick helper is on disk; no room for both.
fn held_by_another_app(w: &World) {
    w.machine
        .models
        .lock()
        .unwrap()
        .push(json!({"key": QUICK, "size_bytes": 17u64 << 30, "loaded_instances": []}));
    w.machine.other_app_loads(MODEL, "theirs");
    *w.machine.free.lock().unwrap() = Some(2_000);
    *w.machine.free_after_unload.lock().unwrap() = Some(30_000);
}

#[test]
fn a_load_another_conversation_replies_on_is_not_unloaded_until_that_reply_ends() {
    let w = world("unload-inuse");
    held_by_another_app(&w);
    let sc = scenario(vec![vec![Step::Stall], vec![chunk("Two.")]]);
    let (mut app, _) = app(&w, &sc);
    visible(&mut app);
    let first = send_new(&mut app, &w, "hold on");
    until(&mut app, "the first reply to run", |a| {
        a.conversation(&first)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Working)
    });
    let second = send_quick(&mut app, &w, "hello");
    until(&mut app, "the card", |a| end_of(a, &second, 0).is_some());
    let in_use = "Another conversation here is using qwen/qwen4-35b-a3b. Press Unload it and \
                  try again when its reply ends.";
    assert_eq!(card(&app, &second), in_use);
    // Pressed all the same: nothing is unloaded, the card stays with its press.
    assert!(press(&mut app, &second, "t0-unload").get("error").is_none());
    until(&mut app, "the card again", |a| {
        end_of(a, &second, 1).is_some()
    });
    assert_eq!(card(&app, &second), in_use);
    assert!(w.machine.of("unload").is_empty(), "{:?}", w.machine.runs());
    // The reply ends: the same press now unloads it.
    assert!(press(&mut app, &first, "wb-stop").get("error").is_none());
    until(&mut app, "the stop", |a| {
        a.conversation(&first)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Ready)
    });
    assert!(press(&mut app, &second, "t1-unload").get("error").is_none());
    // Pumped, not waited for: the start asks the app before it unloads.
    until(&mut app, "the load", |_| !w.machine.of("load").is_empty());
    until(&mut app, "the press's reply", |a| {
        a.conversation(&second)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Working)
    });
    assert_eq!(
        w.machine.of("unload"),
        [["unload".to_string(), "theirs".to_string()]]
    );
}

#[test]
fn a_press_that_waits_for_room_is_kept_and_checked_again_when_it_runs() {
    let w = world("unload-room");
    crowded(&w);
    let sc = scenario(vec![vec![Step::Stall]]);
    // One engine at a time.
    let (mut app, _) = app_with(&w, &sc, Some(Lifecycle::new(Duration::from_secs(3600), 1)));
    let waiting = send_new(&mut app, &w, "hello");
    refused_as_other_loaded(&mut app, &waiting, 0);
    // Another conversation takes the only place (on the key-free local route, with room).
    let free = w.machine.free.lock().unwrap().replace(40_000);
    let busy = send_new(&mut app, &w, "hold on");
    until(&mut app, "the other reply to run", |a| {
        a.conversation(&busy)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Working)
    });
    *w.machine.free.lock().unwrap() = free;
    assert!(press(&mut app, &waiting, "t0-unload")
        .get("error")
        .is_none());
    assert!(app.conversation(&waiting).unwrap().waiting_room);
    assert!(w.machine.of("unload").is_empty());
    assert!(press(&mut app, &busy, "wb-stop").get("error").is_none());
    // Pumped, not waited for: the start asks the app before it unloads.
    until(&mut app, "the unload", |_| {
        !w.machine.of("unload").is_empty()
    });
    until(&mut app, "the press's reply", |a| {
        a.conversation(&waiting)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Working)
    });
    // Ours may be released too (the stopped conversation's load): only theirs is counted.
    let theirs: Vec<_> = w
        .machine
        .of("unload")
        .into_iter()
        .filter(|r| !r[1].starts_with("hideout-workbench-"))
        .collect();
    assert_eq!(theirs, [["unload".to_string(), "acme/other".to_string()]]);
}

#[test]
fn stop_on_a_waiting_press_drops_it() {
    let w = world("unload-dropped");
    crowded(&w);
    let sc = scenario(vec![vec![Step::Stall]]);
    let (mut app, _) = app_with(&w, &sc, Some(Lifecycle::new(Duration::from_secs(3600), 1)));
    let waiting = send_new(&mut app, &w, "hello");
    refused_as_other_loaded(&mut app, &waiting, 0);
    let free = w.machine.free.lock().unwrap().replace(40_000);
    let busy = send_new(&mut app, &w, "hold on");
    until(&mut app, "the other reply to run", |a| {
        a.conversation(&busy)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Working)
    });
    *w.machine.free.lock().unwrap() = free;
    assert!(press(&mut app, &waiting, "t0-unload")
        .get("error")
        .is_none());
    assert!(press(&mut app, &waiting, "wb-stop").get("error").is_none());
    assert!(press(&mut app, &busy, "wb-stop").get("error").is_none());
    assert!(w.machine.of("unload").is_empty(), "{:?}", w.machine.runs());
}

/// (#2086) The closed engine's unload is made to run after the next conversation claimed the
/// model: the route's lock is held over both, so the order is fixed.
#[test]
fn an_unload_that_runs_after_the_next_conversation_started_is_dropped() {
    let w = world("late-unload");
    let route = Arc::new(Mutex::new(LocalRoute::new(LocalSpec::shipped())));
    // One engine at a time: the next Send closes the first conversation's engine.
    let limit = Lifecycle::new(Duration::from_secs(3600), 1);
    let (mut app, _) = app_on(&w, &quick(), Some(limit), route.clone());
    let replied = |a: &Service, id: &str| {
        a.conversation(id)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Ready)
    };
    let first = send_new(&mut app, &w, "hello");
    until(&mut app, "the first reply", |a| replied(a, &first));
    let held = route.lock().unwrap();
    let second = send_new(&mut app, &w, "hello again");
    assert_eq!(app.releases_pending(), 1);
    drop(held);
    until(&mut app, "the unload's end and the reply", |a| {
        a.releases_pending() == 0 && replied(a, &second)
    });
    assert!(w.machine.of("unload").is_empty(), "{:?}", w.machine.runs());
    assert_eq!(w.machine.ours().len(), 1);
}

/// (#2086) A warm-up begun after the close keeps the model from the closed engine's late unload,
/// whichever of the two gets the route's lock first, and the idle time still unloads it.
#[test]
fn an_unload_that_runs_after_a_warm_up_began_is_dropped_and_the_idle_time_unloads() {
    let w = world("late-unload-warm");
    let route = Arc::new(Mutex::new(LocalRoute::new(LocalSpec::shipped())));
    let (mut app, warm) = app_on(&w, &quick(), None, route.clone());
    visible(&mut app);
    let id = send_new(&mut app, &w, "hello");
    until(&mut app, "the first reply", |a| replied(a, &id, 0));
    // The model goes on the idle time, so a warm-up has something to do; the engine lives.
    spin_down(&w, &mut app, 120);
    let mut held = route.lock().unwrap();
    // Loaded again with the warm-up still cold: there is a model of ours to lose.
    let stop = AtomicBool::new(false);
    assert!(held.prepare(&*w.machine, false, &stop, &mut |_| {}).is_ok());
    assert!(delete(&mut app, &id)
        .iter()
        .all(|m| m.get("error").is_none()));
    assert_eq!(app.releases_pending(), 1);
    assert!(warm.begin());
    drop(held);
    until(&mut app, "the unload's end and the warm-up", |a| {
        a.releases_pending() == 0 && matches!(warm.warmth(), Warmth::Ready { .. })
    });
    assert_eq!(w.machine.of("unload").len(), 1, "{:?}", w.machine.runs());
    assert_eq!(w.machine.ours().len(), 1);
    pass(&w, &mut app, 120);
    assert!(w.machine.wait_for("unload", 2), "{:?}", w.machine.runs());
}

/// The hub's confirmed Delete on `id`'s row.
fn delete(app: &mut Service, id: &str) -> Vec<Value> {
    hub(
        app,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    )
}
