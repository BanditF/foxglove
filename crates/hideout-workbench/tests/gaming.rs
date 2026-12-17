//! Gaming mode (the gaming-fact plan, slice 2): while the hub's `hub.gaming` fact is on, the
//! Workbench issues no model load by any path. Window-free and mock-only: the fake ACP agent
//! (`hideout-fake-acp`, built by hideout-acp, a pinned copy in a scratch install folder), a
//! recorded machine standing in for the model server and its `lms` tool (it counts every load
//! and every GPU lock taken), no GPU, no LM Studio, isolated stores in scratch folders next to
//! the test binary (never %TEMP%).
//!
//! What must hold:
//! - With gaming on, none of Send on a new conversation, Send on one whose engine closed, Retry,
//!   the prewarm, a conversation that waited for room, or the Engines section's Test runs
//!   `lms load` or takes the GPU lock. The prewarm asks the hub for nothing either.
//! - A refused turn says "Paused while you're gaming. Turn off Gaming mode in the tray menu to
//!   continue.", keeps the user's message in the transcript, and has Retry.
//! - The fact is read live by the route: gaming that begins between the list read and the lock,
//!   or during the lock wait, loads nothing.
//! - Gaming turning on closes idle engines and unloads what the route loaded, as the reservation
//!   does; a running reply isn't cut.
//! - Gaming off again: the page redraws without the refusal, Retry and Send load once, and a
//!   page in sight warms up again. No fact (an older hub) is not gaming.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::{RpcError, Session};
use hideout_acp::engine::FilePin;
use hideout_acp::model::{Failure, TurnEnd};
use hideout_acp::scenario::{from_transcript, Scenario, Step};
use hideout_acp::{EngineSpec, Lifecycle, Limits};
use hideout_workbench::conversation::Phase;
use hideout_workbench::engines::{GAMING_LINE, GAMING_TURN_WORDS, GAMING_WORDS};
use hideout_workbench::live::{Input, Setup};
use hideout_workbench::route_local::warm::{Alarm, Warm, Warmth};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, NotPrepared, Ran};
use hideout_workbench::service::{self, Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const FAKE: &str = "hideout-fake-acp.exe";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");
/// The status line's and the Engines line's words, and the failed turn's own.
const WORDS: &str =
    "Paused while you're gaming. Turn off Gaming mode in the tray menu to continue.";
const TURN_WORDS: &str =
    "Paused while you're gaming. Turn off Gaming mode in the tray menu, then press Retry.";

// ---------------------------------------------------------------------------------------------
// The machine the route acts on: one server with the route's model and a tool that loads and
// unloads. It counts what must be zero while gaming: loads and GPU locks.

struct Fake {
    models: Mutex<Vec<Value>>,
    runs: Mutex<Vec<Vec<String>>>,
    ran: Condvar,
    /// GPU locks taken to load a model.
    locks: AtomicUsize,
    gaming: AtomicBool,
    /// The server answers its list.
    up: AtomicBool,
    /// Run after each list read, and inside the lock wait (before it is had).
    after_list: Mutex<Option<Box<dyn FnMut() + Send>>>,
    in_lock_wait: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Run while a load is running (after the tool is asked to load).
    in_load: Mutex<Option<Box<dyn FnMut() + Send>>>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: Mutex::new(vec![json!({"key": MODEL, "size_bytes": 21u64 << 30,
                                          "loaded_instances": []})]),
            runs: Mutex::new(vec![]),
            ran: Condvar::new(),
            locks: AtomicUsize::new(0),
            gaming: AtomicBool::new(false),
            up: AtomicBool::new(true),
            after_list: Mutex::new(None),
            in_lock_wait: Mutex::new(None),
            in_load: Mutex::new(None),
        }
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }

    fn count(&self, verb: &str) -> usize {
        self.runs().iter().filter(|r| r[0] == verb).count()
    }

    fn loaded_now(&self) -> bool {
        self.models.lock().unwrap().iter().any(|m| {
            m["loaded_instances"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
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

    /// Nothing was loaded and no GPU lock was taken, by anything.
    fn assert_untouched(&self, what: &str) {
        assert_eq!(self.count("load"), 0, "{what}: a model load ran");
        assert_eq!(
            self.locks.load(Ordering::SeqCst),
            0,
            "{what}: a lock was taken"
        );
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        let body = self
            .up
            .load(Ordering::SeqCst)
            .then(|| json!({"models": self.models.lock().unwrap().clone()}));
        if let Some(f) = self.after_list.lock().unwrap().as_mut() {
            f();
        }
        body
    }
    fn tool_present(&self) -> bool {
        true
    }
    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        let mut models = self.models.lock().unwrap();
        match args.first().map(String::as_str) {
            Some("load") => {
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                for m in models.iter_mut() {
                    if m["key"] == args[1].as_str() {
                        m["loaded_instances"] = json!([{"id": args[at + 1],
                            "config": {"context_length": 262_144}}]);
                    }
                }
            }
            Some("unload") => {
                for m in models.iter_mut() {
                    if let Some(a) = m["loaded_instances"].as_array_mut() {
                        a.retain(|i| i["id"] != args[1].as_str());
                    }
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
        Some(30_000)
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
    fn lock(&self, purpose: &str, _: Duration, _: &mut dyn FnMut()) -> Option<Held> {
        // Only the lock a load takes is counted: unloading takes it too, and must (it is how a
        // model comes off the GPU when gaming begins).
        if !purpose.contains("load a model") {
            return Some(Held::new(()));
        }
        if let Some(f) = self.in_lock_wait.lock().unwrap().as_mut() {
            f();
        }
        self.locks.fetch_add(1, Ordering::SeqCst);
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
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-gaming-{name}-{}",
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

/// The app on `w`'s store, its engine the fake agent playing `sc`; with the page's warm-up when
/// `warm` (it shares the route and the machine, as the real app does).
fn app(
    w: &World,
    sc: &Scenario,
    lifecycle: Option<Lifecycle>,
    warm: bool,
) -> (Service, Option<Warm>) {
    app_over(w, sc, lifecycle, warm, Store::open(&w.data).0, false)
}

/// [`app`] over `store`; `wired` also gives the route a load record and the app the search
/// pause file, both in `w.data`, as the shipped app does when it may write there.
fn app_over(
    w: &World,
    sc: &Scenario,
    lifecycle: Option<Lifecycle>,
    warm: bool,
    store: Store,
    wired: bool,
) -> (Service, Option<Warm>) {
    let path = w.root.join("sc.json");
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    let parent: BTreeMap<String, OsString> = ["SYSTEMROOT", "PATH"]
        .into_iter()
        .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v)))
        .collect();
    let mut local = LocalRoute::new(LocalSpec::shipped());
    if wired {
        local = local.with_record(w.data.join("local-loads.json"));
    }
    let route = Arc::new(Mutex::new(local));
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
        search: wired.then(|| hideout_workbench::search::Search::new(&w.data, None, None)),
        settings: None,
    };
    let mut a = Service::live(store, Engine::claude_local(MODEL), "i1", setup);
    if let Some(l) = lifecycle {
        a.set_lifecycle(l);
    }
    if !warm {
        return (a, None);
    }
    let tx = a.sender();
    let warm = Warm::shared(
        route,
        w.machine.clone(),
        Arc::new(move || {
            let _ = tx.send(Input::Wake);
        }),
        Arc::new(Instant::now),
    );
    (a.with_local(warm.clone(), Alarm::default()), Some(warm))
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

fn refused(app: &Service, id: &str, n: usize) -> bool {
    end_of(app, id, n) == Some(TurnEnd::Failed(Failure::Gaming))
}

fn find<'a>(n: &'a Value, id: &str) -> Option<&'a Value> {
    if n["id"] == id {
        return Some(n);
    }
    n["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find(c, id))
}

fn tree(app: &Service, id: &str) -> Value {
    service::conversation_tree(app.conversation(id).unwrap())
}

/// The refusal as the page shows it: its words, Retry's label, and the message kept.
fn assert_refusal_shown(app: &Service, id: &str, n: usize, message: &str) {
    let t = tree(app, id);
    let why = find(&t, &format!("t{n}-why")).expect("the refusal's line");
    assert_eq!(why["props"]["text"], TURN_WORDS);
    assert_eq!(why["props"]["tone"], "attention");
    assert_eq!(
        find(&t, &format!("t{n}-retry")).unwrap()["props"]["label"],
        "Retry"
    );
    assert_eq!(app.conversation(id).unwrap().thread.turns[n].user, message);
    let lines = app.store().read_transcript(id).unwrap();
    assert!(
        lines.iter().any(|l| l["text"] == message),
        "the message stays in the transcript"
    );
}

fn page(out: &[Value]) -> Value {
    out.iter()
        .rev()
        .find(|m| m["method"] == "ui.register")
        .map(|m| m["params"]["panels"][0]["tree"].clone())
        .expect("the page was drawn")
}

// ---------------------------------------------------------------------------------------------

#[test]
fn the_words_are_the_plans_and_the_engines_section_says_paused() {
    assert_eq!(GAMING_WORDS, WORDS);
    assert_eq!(GAMING_TURN_WORDS, TURN_WORDS);
    let w = world("words");
    let (mut a, _) = app(&w, &quick(), None, false);
    let out = gaming(&mut a, true);
    let p = page(&out);
    let line = find(&p, GAMING_LINE).expect("the Engines section's line");
    assert_eq!(line["props"]["text"], WORDS);
    assert_eq!(line["props"]["tone"], "attention");
    assert_eq!(
        find(&p, "wb-engine-local").unwrap()["props"]["value"],
        "Not checked yet. Press Test.",
        "a state that isn't Ready keeps its own words, which say what to do"
    );
    // The fact turning off redraws the page and the refusal is gone, with nothing polled.
    let out = gaming(&mut a, false);
    assert!(find(&page(&out), GAMING_LINE).is_none());
    a.shutdown();
}

#[test]
fn send_on_a_new_conversation_loads_nothing_while_gaming_then_retry_loads_once() {
    let w = world("send");
    let (mut a, _) = app(&w, &quick(), None, false);
    gaming(&mut a, true);
    let id = send_new(&mut a, &w, "Hello");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert!(refused(&a, &id, 0), "{:?}", end_of(&a, &id, 0));
    assert_refusal_shown(&a, &id, 0, "Hello");
    assert!(!a.is_live(&id));
    w.machine.assert_untouched("Send");

    // Retry while still gaming: the same words, announced again, and still nothing loads.
    retry(&mut a, &id, 0);
    until(&mut a, "the second refusal", |a| ended(a, &id, 1));
    assert!(refused(&a, &id, 1));
    assert_refusal_shown(&a, &id, 1, "Hello");
    w.machine.assert_untouched("Retry while gaming");

    // Gaming off: the page redraws without the refusal's line under Engines; Retry loads once.
    let out = gaming(&mut a, false);
    assert!(find(&page(&out), GAMING_LINE).is_none());
    retry(&mut a, &id, 1);
    until(&mut a, "the reply", |a| ended(a, &id, 2));
    assert!(replied(&a, &id, 2), "{:?}", end_of(&a, &id, 2));
    assert_eq!(w.machine.count("load"), 1, "{:?}", w.machine.runs());
    assert_eq!(w.machine.locks.load(Ordering::SeqCst), 1);
    a.shutdown();
}

#[test]
fn send_on_an_open_conversation_whose_engine_closed_loads_nothing_while_gaming() {
    let w = world("closed");
    let (mut a, _) = app(&w, &quick(), None, false);
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the reply", |a| ended(a, &id, 0));
    assert_eq!(w.machine.count("load"), 1);
    // Gaming turns on: the idle engine closes and what the route loaded is unloaded.
    gaming(&mut a, true);
    assert!(!a.is_live(&id));
    until(&mut a, "the engine to close", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.phase == Phase::Closed)
    });
    assert!(w.machine.wait_for("unload", 1));
    assert!(!w.machine.loaded_now());
    // Send now: refused with the words; no second load, no second lock.
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    assert!(refused(&a, &id, 1));
    assert_refusal_shown(&a, &id, 1, "Again");
    assert_eq!(w.machine.count("load"), 1, "{:?}", w.machine.runs());
    assert_eq!(w.machine.locks.load(Ordering::SeqCst), 1);
    // Off again: Send works.
    gaming(&mut a, false);
    send(&mut a, &id, "Once more");
    until(&mut a, "the reply", |a| ended(a, &id, 2));
    assert!(replied(&a, &id, 2), "{:?}", end_of(&a, &id, 2));
    assert_eq!(w.machine.count("load"), 2);
    a.shutdown();
}

#[test]
fn a_running_reply_is_not_cut_and_a_conversation_waiting_for_room_loads_nothing() {
    let w = world("room");
    let sc = scenario(vec![
        vec![chunk("Working on it."), Step::Stall],
        vec![chunk("Two.")],
    ]);
    let (mut a, _) = app(
        &w,
        &sc,
        Some(Lifecycle::new(Duration::from_secs(600), 1)),
        false,
    );
    let first = send_new(&mut a, &w, "One");
    until(&mut a, "the first reply", |a| {
        a.conversation(&first)
            .is_some_and(|c| c.thread.turns.first().is_some_and(|t| !t.items.is_empty()))
    });
    let second = send_new(&mut a, &w, "Two");
    assert!(!a.is_live(&second), "no room: it waits");
    assert_eq!(w.machine.count("load"), 1);
    // Gaming begins while the first replies: nothing is cut, nothing unloaded (a reply runs).
    gaming(&mut a, true);
    assert!(a.is_live(&first), "a running reply isn't cut");
    assert_eq!(w.machine.count("unload"), 0);
    // The first stops: room is made, the waiting one is admitted, and is refused. No load.
    hub(&mut a, event(&first, "wb-stop", "click", Value::Null));
    until(&mut a, "the waiting one's refusal", |a| {
        ended(a, &second, 0)
    });
    assert!(refused(&a, &second, 0), "{:?}", end_of(&a, &second, 0));
    assert_refusal_shown(&a, &second, 0, "Two");
    assert_eq!(w.machine.count("load"), 1, "{:?}", w.machine.runs());
    assert_eq!(
        w.machine.locks.load(Ordering::SeqCst),
        1,
        "no lock for the queue"
    );
    a.shutdown();
}

#[test]
fn the_prewarm_loads_nothing_and_asks_the_hub_for_nothing_while_gaming() {
    let w = world("prewarm");
    // The server is down, so a prewarm outside gaming would ask the hub to start it.
    w.machine.up.store(false, Ordering::SeqCst);
    let (mut a, warm) = app(&w, &quick(), None, true);
    let warm = warm.unwrap();
    gaming(&mut a, true);
    let out = visible(&mut a);
    assert!(
        !out.iter().any(|m| m["method"] == "local.service.start"),
        "{out:?}"
    );
    assert_eq!(warm.warmth(), Warmth::Gaming);
    assert_eq!(warm.words(), Some((WORDS.to_string(), "attention")));
    assert_eq!(w.machine.runs().len(), 0);
    w.machine.assert_untouched("the prewarm");
    // A child page coming into sight doesn't warm either.
    hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": format!("{PANEL}.c1"), "state": "visible"}}),
    );
    w.machine.assert_untouched("a child page's prewarm");
    assert_eq!(warm.warmth(), Warmth::Gaming);
    // Gaming off with the page in sight (#1946): cold, and nothing loads until a Send.
    w.machine.up.store(true, Ordering::SeqCst);
    gaming(&mut a, false);
    assert_eq!(warm.warmth(), Warmth::Cold);
    w.machine
        .assert_untouched("gaming ending with the page in sight");
    assert_eq!(w.machine.count("load"), 0);
    a.shutdown();
}

#[test]
fn gaming_turning_on_while_a_model_is_ready_unloads_it_and_the_next_send_loads_nothing() {
    let w = world("ready");
    let (mut a, warm) = app(&w, &quick(), None, true);
    let warm = warm.unwrap();
    visible(&mut a);
    until(&mut a, "the warm-up", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    assert_eq!(w.machine.count("load"), 1);
    gaming(&mut a, true);
    assert_eq!(warm.warmth(), Warmth::Gaming);
    assert!(w.machine.wait_for("unload", 1));
    // Send: the turn is refused with the words, at no load and no lock beyond the first.
    let id = send_new(&mut a, &w, "Hello");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert!(refused(&a, &id, 0));
    assert_eq!(w.machine.count("load"), 1);
    assert_eq!(w.machine.locks.load(Ordering::SeqCst), 1);
    a.shutdown();
}

#[test]
fn the_machines_flag_alone_stops_a_start_even_when_the_app_was_not_told() {
    // The route reads the fact live where it loads: with the app's own check out of the way
    // (the flag flipped on the machine directly), both the warm-up's path and the plain path
    // refuse before any load.
    for warm in [false, true] {
        let w = world(if warm { "flag-warm" } else { "flag-plain" });
        let (mut a, _) = app(&w, &quick(), None, warm);
        w.machine.gaming.store(true, Ordering::SeqCst);
        let id = send_new(&mut a, &w, "Hello");
        until(&mut a, "the refusal", |a| ended(a, &id, 0));
        assert!(refused(&a, &id, 0), "warm={warm}: {:?}", end_of(&a, &id, 0));
        w.machine
            .assert_untouched(if warm { "warm path" } else { "plain path" });
        a.shutdown();
    }
}

#[test]
fn gaming_beginning_between_the_list_read_and_the_lock_loads_nothing() {
    let w = world("between");
    let route = LocalRoute::new(LocalSpec::shipped());
    let mut route = route;
    let m = w.machine.clone();
    *w.machine.after_list.lock().unwrap() = Some(Box::new(move || {
        m.gaming.store(true, Ordering::SeqCst);
    }));
    let stop = AtomicBool::new(false);
    let got = route.prepare(&*w.machine, false, &stop, &mut |_| {});
    assert_eq!(got.unwrap_err(), NotPrepared::Refused(Failure::Gaming));
    w.machine.assert_untouched("between the list and the lock");
}

#[test]
fn gaming_beginning_during_the_lock_wait_loads_nothing_and_lets_go_of_the_lock() {
    let w = world("lockwait");
    let mut route = LocalRoute::new(LocalSpec::shipped());
    let m = w.machine.clone();
    *w.machine.in_lock_wait.lock().unwrap() = Some(Box::new(move || {
        m.gaming.store(true, Ordering::SeqCst);
    }));
    let stop = AtomicBool::new(false);
    let got = route.prepare(&*w.machine, false, &stop, &mut |_| {});
    assert_eq!(got.unwrap_err(), NotPrepared::Refused(Failure::Gaming));
    assert_eq!(w.machine.count("load"), 0, "{:?}", w.machine.runs());
    // The control: with gaming off a prepare loads once.
    w.machine.gaming.store(false, Ordering::SeqCst);
    *w.machine.in_lock_wait.lock().unwrap() = None;
    assert!(route
        .prepare(&*w.machine, false, &stop, &mut |_| {})
        .is_ok());
    assert_eq!(w.machine.count("load"), 1);
}

#[test]
fn the_engines_test_loads_nothing_while_gaming() {
    let w = world("engines");
    let (mut a, _) = app(&w, &quick(), None, false);
    gaming(&mut a, true);
    hub(
        &mut a,
        call(
            "ui.event",
            json!({"panel": PANEL, "node": "wb-engine-test",
                                         "kind": "click", "value": null}),
        ),
    );
    until(&mut a, "the test's answer", |a| {
        !matches!(
            find(&a.page_tree(), "wb-engine-local").unwrap()["props"]["value"].as_str(),
            Some("Checking…")
        )
    });
    w.machine.assert_untouched("Test");
    let p = a.page_tree();
    // Test says Ready underneath; while gaming the section says Paused with the words.
    assert_eq!(
        find(&p, "wb-engine-local").unwrap()["props"]["value"],
        "Paused"
    );
    assert!(
        !p.to_string().to_lowercase().contains("failed"),
        "Test never says failed while gaming"
    );
    assert_eq!(find(&p, GAMING_LINE).unwrap()["props"]["text"], WORDS);
    a.shutdown();
}

#[test]
fn no_fact_is_not_gaming_and_the_start_reads_the_fact_once_then_follows_changes() {
    let w = world("start");
    let (mut a, _) = app(&w, &quick(), None, false);
    // An older hub: the app's own read fails (no such fact, or refused). Not gaming.
    a.gaming_requested(11);
    a.answered(11, "facts.get", Err(RpcError::new(5, "no such fact")));
    assert!(!a.gaming());
    // A value of null is not gaming either.
    a.gaming_requested(12);
    a.answered(12, "facts.get", Ok(json!({"value": null})));
    assert!(!a.gaming());
    // The hub says it is: the read answers true, and the route's flag follows.
    a.gaming_requested(13);
    a.answered(13, "facts.get", Ok(json!({"value": true})));
    assert!(a.gaming());
    assert!(w.machine.gaming(), "the route reads the same fact");
    gaming(&mut a, false);
    assert!(!a.gaming());
    assert!(!w.machine.gaming());
    let id = send_new(&mut a, &w, "Hello");
    until(&mut a, "the reply", |a| ended(a, &id, 0));
    assert!(replied(&a, &id, 0), "{:?}", end_of(&a, &id, 0));
    assert_eq!(w.machine.count("load"), 1);
    a.shutdown();
}

#[test]
fn the_reservations_answer_is_never_taken_for_gaming_and_odd_values_are_off() {
    let w = world("ids");
    let (mut a, warm) = app(&w, &quick(), None, true);
    let warm = warm.unwrap();
    // The app's read of Gaming mode is out as request 13; the reservation's is another request.
    a.gaming_requested(13);
    gaming(&mut a, true);
    assert!(a.gaming());
    a.answered(14, "facts.get", Ok(json!({"value": false})));
    assert!(
        a.gaming(),
        "another request's answer is the reservation's, not Gaming mode's"
    );
    assert_eq!(warm.warmth(), Warmth::Gaming);
    // A string, a number, an object or a missing value is not gaming, in the read and in a change.
    for odd in [json!("true"), json!(1), json!({"on": true}), json!([true])] {
        gaming(&mut a, false);
        a.gaming_requested(20);
        a.answered(20, "facts.get", Ok(json!({"value": odd.clone()})));
        assert!(!a.gaming(), "read {odd}");
        assert!(!w.machine.gaming());
        gaming(&mut a, true);
        hub(
            &mut a,
            json!({"jsonrpc": "2.0", "method": "facts.changed",
                   "params": {"subscription": 2, "key": "hub.gaming", "value": odd}}),
        );
        assert!(!a.gaming(), "change {odd}");
    }
    a.gaming_requested(21);
    a.answered(21, "facts.get", Ok(json!({})));
    assert!(!a.gaming(), "no value");
    a.shutdown();
}

#[test]
fn a_page_opened_before_the_first_read_is_answered_loads_nothing_until_it_is() {
    for told in [true, false] {
        let w = world(if told { "wait-on" } else { "wait-off" });
        let (mut a, warm) = app(&w, &quick(), None, true);
        let warm = warm.unwrap();
        a.gaming_requested(30);
        // The page comes into sight, and a message is sent, before the hub has answered.
        visible(&mut a);
        let id = send_new(&mut a, &w, "Hello");
        assert_eq!(
            warm.warmth(),
            Warmth::Cold,
            "the warm-up waits for the answer"
        );
        w.machine.assert_untouched("before the answer");
        assert!(w.machine.runs().is_empty());
        // The answer: gaming (a game was running), or not.
        a.answered(30, "facts.get", Ok(json!({"value": told})));
        if told {
            until(&mut a, "the refusal", |a| ended(a, &id, 0));
            assert!(refused(&a, &id, 0));
            w.machine.assert_untouched("after a gaming answer");
        } else {
            until(&mut a, "the reply", |a| ended(a, &id, 0));
            assert!(replied(&a, &id, 0));
            assert_eq!(w.machine.count("load"), 1);
        }
        a.shutdown();
    }
}

#[test]
fn a_refused_first_read_fails_open_and_lets_the_held_start_go() {
    let w = world("failopen");
    let (mut a, _) = app(&w, &quick(), None, false);
    a.gaming_requested(31);
    let id = send_new(&mut a, &w, "Hello");
    w.machine.assert_untouched("before the answer");
    a.answered(31, "facts.get", Err(RpcError::new(5, "not allowed")));
    until(&mut a, "the reply", |a| ended(a, &id, 0));
    assert!(replied(&a, &id, 0));
    a.shutdown();
}

#[test]
fn gaming_beginning_during_a_starts_load_keeps_no_model_and_no_reply() {
    let w = world("midload");
    let (mut a, _) = app(&w, &quick(), None, false);
    let m = w.machine.clone();
    *w.machine.in_load.lock().unwrap() = Some(Box::new(move || {
        m.gaming.store(true, Ordering::SeqCst);
    }));
    let id = send_new(&mut a, &w, "Hello");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert!(refused(&a, &id, 0), "{:?}", end_of(&a, &id, 0));
    assert!(
        !a.is_live(&id),
        "no reply runs on a model loaded during the game"
    );
    // What the start loaded is unloaded.
    assert!(w.machine.wait_for("unload", 1));
    assert!(!w.machine.loaded_now());
    // Gaming off: a Retry loads again and replies.
    *w.machine.in_load.lock().unwrap() = None;
    w.machine.gaming.store(false, Ordering::SeqCst);
    retry(&mut a, &id, 0);
    until(&mut a, "the reply", |a| ended(a, &id, 1));
    assert!(replied(&a, &id, 1));
    assert_eq!(w.machine.count("load"), 2);
    a.shutdown();
}

#[test]
fn gaming_beginning_during_the_prewarm_load_is_not_ready_and_the_model_is_unloaded() {
    let w = world("midwarm");
    let (mut a, warm) = app(&w, &quick(), None, true);
    let warm = warm.unwrap();
    let m = w.machine.clone();
    *w.machine.in_load.lock().unwrap() = Some(Box::new(move || {
        m.gaming.store(true, Ordering::SeqCst);
    }));
    visible(&mut a);
    until(&mut a, "the warm-up to settle", |_| {
        !matches!(warm.warmth(), Warmth::Starting)
    });
    assert_eq!(
        warm.warmth(),
        Warmth::Gaming,
        "never ready for a model that is going"
    );
    assert!(w.machine.wait_for("unload", 1));
    assert!(!w.machine.loaded_now());
    // The app is told, then told it is over: (#1946) nothing loads again by itself.
    *w.machine.in_load.lock().unwrap() = None;
    gaming(&mut a, true);
    gaming(&mut a, false);
    assert_eq!(warm.warmth(), Warmth::Cold);
    assert_eq!(w.machine.count("load"), 1);
    a.shutdown();
}

#[test]
fn a_running_reply_on_the_warm_path_is_not_cut_and_nothing_unloads_under_it() {
    let w = world("warmreply");
    let sc = scenario(vec![vec![chunk("Working on it."), Step::Stall]]);
    let (mut a, warm) = app(&w, &sc, None, true);
    let warm = warm.unwrap();
    visible(&mut a);
    until(&mut a, "the warm-up", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    let id = send_new(&mut a, &w, "One");
    until(&mut a, "the reply to start", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.thread.turns.first().is_some_and(|t| !t.items.is_empty()))
    });
    gaming(&mut a, true);
    assert!(a.is_live(&id), "a running reply isn't cut");
    assert!(
        matches!(warm.warmth(), Warmth::Ready { .. }),
        "the model stays while a turn runs on it: {:?}",
        warm.warmth()
    );
    assert_eq!(w.machine.count("unload"), 0);
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| ended(a, &id, 0));
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// Gaming v2, PR C: the lines name the game or the toggle, and a check that can't say holds
// nothing. The two facts only choose words; `hub.gaming` alone holds.

/// The hub tells the app a fact's value (a `facts.changed`).
fn told(app: &mut Service, key: &str, value: Value) -> Vec<Value> {
    hub(
        app,
        json!({"jsonrpc": "2.0", "method": "facts.changed",
               "params": {"subscription": 3, "key": key, "value": value}}),
    )
}

fn why(app: &mut Service, token: &str) {
    told(app, "hub.gaming.why", json!(token));
}

fn games(app: &mut Service, check: &str, running: &[&str], aside: &[&str]) {
    told(
        app,
        "hub.gaming.games",
        json!({"check": check, "running": running, "set_aside": aside}),
    );
}

/// The Workbench page now (as the hub would draw it).
fn now_page(app: &mut Service) -> Value {
    app.page_tree()
}

fn engines_line(p: &Value) -> Option<(String, String)> {
    find(p, GAMING_LINE).map(|l| {
        (
            l["props"]["text"].as_str().unwrap().to_string(),
            l["props"]["tone"].as_str().unwrap().to_string(),
        )
    })
}

/// The pages held for the patch rate go out (a page is sent at most every 100 ms).
fn settle(app: &mut Service) {
    std::thread::sleep(Duration::from_millis(150));
    told(app, "unrelated.fact", json!(1));
}

fn turn_line(app: &Service, id: &str, n: usize) -> String {
    let t = tree(app, id);
    find(&t, &format!("t{n}-why")).unwrap()["props"]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn the_engines_line_the_prewarm_line_and_a_failed_turn_name_the_game_then_the_toggle() {
    let w = world("say");
    w.machine.up.store(false, Ordering::SeqCst);
    let (mut a, warm) = app(&w, &quick(), None, true);
    let warm = warm.unwrap();
    // A game holds, and the app was told which.
    why(&mut a, "game");
    games(&mut a, "ok", &["Escape from Tarkov"], &[]);
    gaming(&mut a, true);
    let out = visible(&mut a);
    assert!(!out.iter().any(|m| m["method"] == "local.service.start"));
    let tarkov = "Paused while Escape from Tarkov is running. Not playing? Choose \"I'm not gaming\" in the tray menu.";
    let p = now_page(&mut a);
    assert_eq!(
        engines_line(&p),
        Some((tarkov.to_string(), "attention".to_string()))
    );
    assert_eq!(
        find(&p, "wb-engine-local").unwrap()["props"]["value"],
        "Not checked yet. Press Test.",
        "the value keeps its words, Paused shows once Claude is ready"
    );
    assert_eq!(warm.warmth(), Warmth::Gaming);
    assert_eq!(warm.words(), Some((tarkov.to_string(), "attention")));
    // A turn the game held says the same, with Retry.
    let id = send_new(&mut a, &w, "Hello");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert!(refused(&a, &id, 0));
    assert_eq!(
        turn_line(&a, &id, 0),
        "Paused while Escape from Tarkov is running. Not playing? Choose \"I'm not gaming\" in the tray menu, then press Retry."
    );
    // Two games, then three: the words follow the facts, with nothing polled.
    games(&mut a, "ok", &["Escape from Tarkov", "Rust"], &[]);
    settle(&mut a);
    assert!(
        turn_line(&a, &id, 0).starts_with("Paused while Escape from Tarkov and Rust are running."),
        "{}",
        turn_line(&a, &id, 0)
    );
    games(
        &mut a,
        "ok",
        &["Escape from Tarkov", "Rust", "Arc Raiders"],
        &[],
    );
    settle(&mut a);
    assert!(
        turn_line(&a, &id, 0)
            .starts_with("Paused while Escape from Tarkov and 2 other games are running."),
        "{}",
        turn_line(&a, &id, 0)
    );
    assert_eq!(
        warm.words().unwrap().0,
        "Paused while Escape from Tarkov and 2 other games are running. Not playing? Choose \"I'm not gaming\" in the tray menu."
    );
    // The toggle holds too (the hub names it first): the toggle's words, on every page.
    why(&mut a, "toggle");
    settle(&mut a);
    assert_eq!(
        turn_line(&a, &id, 0),
        "Paused because you turned on Gaming mode. Turn it off in the tray menu, then press Retry."
    );
    assert_eq!(
        engines_line(&now_page(&mut a)).unwrap().0,
        "Paused because you turned on Gaming mode. Turn it off in the tray menu to continue."
    );
    assert_eq!(
        warm.words().unwrap().0,
        "Paused because you turned on Gaming mode. Turn it off in the tray menu to continue."
    );
    w.machine.assert_untouched("a held start");
    // Off again: the line goes and nothing was held by the words.
    gaming(&mut a, false);
    assert!(engines_line(&now_page(&mut a)).is_none());
    a.shutdown();
}

#[test]
fn the_log_names_the_game_that_held_the_start() {
    let w = world("saylog");
    w.machine.up.store(false, Ordering::SeqCst);
    let (mut a, warm) = app(&w, &quick(), None, true);
    let warm = warm.unwrap();
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    warm.set_diag(Arc::new(move |l: &str| {
        sink.lock().unwrap().push(l.to_string())
    }));
    why(&mut a, "game");
    games(&mut a, "ok", &["Escape from Tarkov"], &[]);
    gaming(&mut a, true);
    visible(&mut a);
    assert_eq!(
        lines.lock().unwrap().last().map(String::as_str),
        Some("workbench: local start not asked: Escape from Tarkov is running")
    );
    a.shutdown();
}

#[test]
fn without_the_two_reads_or_on_an_older_hub_today_s_words_stay() {
    let w = world("sayold");
    w.machine.up.store(false, Ordering::SeqCst);
    let (mut a, warm) = app(&w, &quick(), None, true);
    let warm = warm.unwrap();
    // The app's reads were refused (no permission yet) or had no value (an older hub).
    a.gaming_reasons_requested(41, 42);
    a.answered(41, "facts.get", Err(RpcError::new(5, "not allowed")));
    a.answered(42, "facts.get", Ok(json!({"value": null})));
    assert!(a.games().is_none());
    gaming(&mut a, true);
    visible(&mut a);
    assert_eq!(warm.warmth(), Warmth::Gaming);
    assert_eq!(warm.words(), Some((WORDS.to_string(), "attention")));
    told(&mut a, "hub.gaming.games", json!("odd"));
    assert!(a.games().is_none(), "a shape not known is no reading");
    told(&mut a, "hub.gaming.why", json!(null));
    assert_eq!(
        engines_line(&now_page(&mut a)),
        Some((WORDS.to_string(), "attention".to_string()))
    );
    let id = send_new(&mut a, &w, "Hello");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert_refusal_shown(&a, &id, 0, "Hello");
    // The reasons the app doesn't know say nothing new either.
    why(&mut a, "keyboard");
    assert_eq!(
        engines_line(&now_page(&mut a)).unwrap().0,
        WORDS,
        "a held start with a reason that isn't a cause keeps today's words"
    );
    a.shutdown();
}

#[test]
fn a_check_that_cant_say_and_a_game_set_aside_hold_nothing_and_say_so() {
    let checking = "Checking whether a game is running. If this stays, quit Hideout from the tray menu and start it again.";
    let unavailable = "Hideout can't check for games right now, so nothing pauses for them. Turn on Gaming mode in the tray menu while you play.";
    for (name, check, aside, line) in [
        ("checking", "checking", vec![], Some(checking)),
        ("unavailable", "unavailable", vec![], Some(unavailable)),
        // Row 6: the user said they aren't gaming: nothing on the page, and work runs.
        ("aside", "ok", vec!["Escape from Tarkov"], None),
    ] {
        let w = world(&format!("saynone-{name}"));
        let (mut a, warm) = app(&w, &quick(), None, true);
        let warm = warm.unwrap();
        told(
            &mut a,
            "hub.gaming.why",
            json!(if name == "aside" {
                "not_gaming"
            } else {
                "none"
            }),
        );
        games(&mut a, check, &[], &aside);
        assert!(!a.gaming(), "{name}");
        let p = now_page(&mut a);
        let got = engines_line(&p);
        match line {
            Some(l) => assert_eq!(got, Some((l.to_string(), "info".to_string())), "{name}"),
            None => assert_eq!(got, None, "{name}"),
        }
        assert_ne!(
            find(&p, "wb-engine-local").unwrap()["props"]["value"],
            "Paused",
            "{name}"
        );
        // Nothing is held: the page's warm-up goes ahead, and a Send loads once and replies.
        visible(&mut a);
        until(&mut a, "the warm-up", |_| {
            matches!(warm.warmth(), Warmth::Ready { .. })
        });
        assert_eq!(w.machine.count("load"), 1, "{name}: the warm-up loads");
        let id = send_new(&mut a, &w, "Hello");
        until(&mut a, "the reply", |a| ended(a, &id, 0));
        assert!(replied(&a, &id, 0), "{name}: {:?}", end_of(&a, &id, 0));
        a.shutdown();
    }
}

#[test]
fn the_toggle_with_the_check_unknown_still_holds_and_says_the_toggle() {
    // Row 10: the toggle holds whatever the check says.
    for check in ["checking", "unavailable"] {
        let w = world(&format!("say10-{check}"));
        let (mut a, _) = app(&w, &quick(), None, false);
        told(&mut a, "hub.gaming.why", json!("toggle"));
        games(&mut a, check, &[], &[]);
        gaming(&mut a, true);
        assert_eq!(
            engines_line(&now_page(&mut a)),
            Some((
                "Paused because you turned on Gaming mode. Turn it off in the tray menu to continue."
                    .to_string(),
                "attention".to_string()
            )),
            "{check}: one line only, the hold's"
        );
        let id = send_new(&mut a, &w, "Hello");
        until(&mut a, "the refusal", |a| ended(a, &id, 0));
        assert!(refused(&a, &id, 0));
        w.machine.assert_untouched(check);
        a.shutdown();
    }
}

#[test]
fn a_failed_turn_keeps_a_step_that_is_still_right_once_the_hold_ends() {
    let held = "Paused while Escape from Tarkov is running. Not playing? Choose \"I'm not gaming\" in the tray menu, then press Retry.";
    let toggle =
        "Paused because you turned on Gaming mode. Turn it off in the tray menu, then press Retry.";
    // (name, the cause that held, the facts when the hold ends)
    for (name, cause_is_toggle, end) in [
        // The hub's bool goes off first; the reason and games still say the game.
        (
            "game-closes",
            false,
            ("game", "ok", vec!["Escape from Tarkov"], vec![]),
        ),
        (
            "set-aside",
            false,
            ("not_gaming", "ok", vec![], vec!["Escape from Tarkov"]),
        ),
        ("toggle-off", true, ("game", "ok", vec![], vec![])),
    ] {
        let w = world(&format!("sayend-{name}"));
        let (mut a, _) = app(&w, &quick(), None, false);
        if cause_is_toggle {
            why(&mut a, "toggle");
            games(&mut a, "ok", &[], &[]);
        } else {
            why(&mut a, "game");
            games(&mut a, "ok", &["Escape from Tarkov"], &[]);
        }
        gaming(&mut a, true);
        let id = send_new(&mut a, &w, "Hello");
        until(&mut a, "the refusal", |a| ended(a, &id, 0));
        assert_eq!(
            turn_line(&a, &id, 0),
            if cause_is_toggle { toggle } else { held }
        );
        // The hold ends: the hub says off, and its reason and games move.
        gaming(&mut a, false);
        why(&mut a, end.0);
        games(&mut a, end.1, &end.2, &end.3);
        assert!(!a.gaming(), "{name}");
        assert_eq!(
            a.cause(),
            hideout_workbench::gaming::Cause::Unnamed,
            "{name}"
        );
        settle(&mut a);
        let line = turn_line(&a, &id, 0);
        assert!(line.ends_with("then press Retry."), "{name}: {line}");
        assert!(!line.contains("Turn off Gaming mode"), "{name}: {line}");
        assert_eq!(line, if cause_is_toggle { toggle } else { held }, "{name}");
        // And Retry works.
        retry(&mut a, &id, 0);
        until(&mut a, "the reply", |a| ended(a, &id, 1));
        assert!(replied(&a, &id, 1), "{name}: {:?}", end_of(&a, &id, 1));
        a.shutdown();
    }
}

/// Every file and folder under `dir`, with bytes (a missing folder is empty).
fn tree_of(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    fn go(d: &std::path::Path, base: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().display().to_string();
            if p.is_dir() {
                out.push((format!("{rel}/"), Vec::new()));
                go(&p, base, out);
            } else {
                out.push((rel, std::fs::read(&p).unwrap_or_default()));
            }
        }
    }
    let mut out = Vec::new();
    go(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn an_unfinished_copy_keeps_every_file_out_of_the_old_folder_whatever_the_user_does() {
    let w = world("unfinished");
    // The old folder does not exist; the unfinished copy is a folder beside it.
    let old = w.root.join("old");
    let copy = w.root.join("root");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join("migrating.partial"), b"x").unwrap();
    std::fs::write(copy.join("conversations.json"), b"{}").unwrap();
    let w = World {
        data: old.clone(),
        ..w
    };
    let before = tree_of(&copy);
    let (store, _) = Store::open_unfinished(&old, hideout_workbench::store::replace_file);
    // The route has a load record and the app a search handle here, the way a writable start
    // wires them: the app itself must keep them from writing.
    let (mut a, warm) = app_over(&w, &quick(), None, true, store, true);
    assert!(warm.is_some());
    let none = |a: &mut Service, what: &str| {
        assert!(!old.exists(), "{what}: the old folder was made");
        w.machine.assert_untouched(what);
        assert_eq!(tree_of(&copy), before, "{what}");
        let _ = a;
    };
    none(&mut a, "start");
    // The page, coming into sight and the Gaming fact both ways.
    visible(&mut a);
    gaming(&mut a, true);
    gaming(&mut a, false);
    none(&mut a, "page and gaming");
    // Typing in the composer, and the warm line's Retry.
    hub(
        &mut a,
        call(
            "ui.activity",
            json!({"panel": PANEL, "node": "wb-composer", "kind": "typing"}),
        ),
    );
    hub(
        &mut a,
        call(
            "ui.event",
            json!({"panel": PANEL, "node": "wb-local-retry", "kind": "click", "value": null}),
        ),
    );
    none(&mut a, "typing and Retry");
    // New conversation is refused, Send on any id too, with the page's words.
    let out = hub(
        &mut a,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    assert_eq!(
        answer(&out)["error"]["data"]["reason"],
        service::words::UNFINISHED,
        "{out:?}"
    );
    let out = hub(
        &mut a,
        event(
            "c0000000000000000000000000000001",
            "wb-composer",
            "submit",
            json!("Hello"),
        ),
    );
    assert_eq!(
        answer(&out)["error"]["data"]["reason"],
        service::words::UNFINISHED,
        "{out:?}"
    );
    none(&mut a, "new conversation and Send");
    // A setting change has its own words.
    let out = hub(
        &mut a,
        call(
            "ui.event",
            json!({"panel": PANEL, "node": "wb-lc-search", "kind": "change", "value": true}),
        ),
    );
    assert_eq!(
        answer(&out)["error"]["data"]["reason"],
        service::words::SETTINGS_UNFINISHED,
        "{out:?}"
    );
    none(&mut a, "a setting");
    a.shutdown();
    none(&mut a, "shutdown");
    // Nothing named in the old folder, by any of the names the app writes there.
    for f in [
        "local-loads.json",
        "search",
        "conversations.lock",
        "workbench.toml",
    ] {
        assert!(!old.join(f).exists(), "{f}");
    }
}
