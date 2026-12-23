//! W3-3 through the app: the Memory picker (Engines default and conversation header), the
//! stored choice, and the swap of our smaller load at a start and at a message. Window-free and
//! mock-only: the fake ACP agent, a recorded machine standing in for the model server and its
//! `lms` tool, isolated stores and model files in scratch folders next to the test binary. No GPU,
//! no LM Studio, no window.
//!
//! What must hold:
//! - Long is offered (the Engines box and the header's box) only with a recorded pass for exactly
//!   that model and size, and the file size of the last list the app read; otherwise nothing is
//!   drawn. Drawing changes no file.
//! - A pick saves only its own key; a press the page no longer shows is stale; a damaged value
//!   shows Everyday with its line; a lost pass says so and keeps the pick.
//! - A new conversation keeps the default as it was; a missing field is Everyday.
//! - A change in a conversation closes its idle engine and says what the next message does; it is
//!   refused while a reply runs here and when the conversation is too long for Everyday with
//!   Summarize off, never for want of a reading.
//! - A start that asks for more than our own load holds swaps it (other idle engines closed
//!   first) unless another conversation is answering; a message in a short start upgrades it once
//!   it fits; an Everyday conversation on a Long load keeps its Everyday window.
//! - A panic in a swap ends as a refusal with no hold, no turn count and no wake left behind.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::engine::FilePin;
use hideout_acp::model::{Failure, TurnEnd};
use hideout_acp::scenario::{from_transcript, Scenario, Step};
use hideout_acp::{EngineSpec, Limits};
use hideout_workbench::live::{Input, Setup};
use hideout_workbench::long::{LIST_CHANGED, STALE};
use hideout_workbench::memory;
use hideout_workbench::page::failure_words;
use hideout_workbench::route_local::warm::{words as wake, Alarm, Sleep, Warm, Warmth};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Memory, Ran};
use hideout_workbench::service::{conversation_tree, Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const OTHER_MODEL: &str = "qwen/qwen3.8-27b";
const FAKE: &str = "hideout-fake-acp.exe";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");
const GIB: u64 = 1 << 30;
const LONG: u64 = 1_048_576;
const WINDOW: &str = "CLAUDE_CODE_MAX_CONTEXT_TOKENS";

type LoadHook = Arc<dyn Fn(u64) + Send + Sync>;

/// The server and its tool: loads and unloads instances by identifier, as `lms` does.
struct Fake {
    models: Mutex<Vec<Value>>,
    runs: Mutex<Vec<Vec<String>>>,
    ran: Condvar,
    gaming: AtomicBool,
    free: Mutex<Option<u64>>,
    free_reads: AtomicUsize,
    /// Run when an unload begins, before its effect (a test panics here on purpose).
    on_unload: Mutex<Option<Box<dyn FnMut() + Send>>>,
    /// Run with the context of every load that has just been done (a test turns Gaming mode on
    /// or sets the reservation while a Long load runs).
    on_load: Mutex<Option<LoadHook>>,
    reserved: AtomicBool,
    /// A Long load exits with a failure and loads nothing.
    fail_long: AtomicBool,
    /// The name of the thread that ran each unload, in order: where an unload ran says which
    /// code path did it (the swap's own thread, or a release queued behind it).
    unload_threads: Mutex<Vec<String>>,
}

impl Fake {
    fn new() -> Fake {
        let entry = |key: &str, gib: u64| json!({"key": key, "size_bytes": gib * GIB, "loaded_instances": []});
        Fake {
            models: Mutex::new(vec![entry(MODEL, 21), entry(OTHER_MODEL, 17)]),
            runs: Mutex::new(vec![]),
            ran: Condvar::new(),
            gaming: AtomicBool::new(false),
            free: Mutex::new(Some(30_000)),
            free_reads: AtomicUsize::new(0),
            on_unload: Mutex::new(None),
            on_load: Mutex::new(None),
            reserved: AtomicBool::new(false),
            fail_long: AtomicBool::new(false),
            unload_threads: Mutex::new(vec![]),
        }
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }

    fn of(&self, verb: &str) -> Vec<Vec<String>> {
        self.runs().into_iter().filter(|r| r[0] == verb).collect()
    }

    /// The contexts the loads were asked for, in order.
    fn loads(&self) -> Vec<u64> {
        self.of("load")
            .iter()
            .map(|r| {
                let at = r.iter().position(|a| a == "--context-length").unwrap();
                r[at + 1].parse().unwrap()
            })
            .collect()
    }

    fn set_free(&self, mib: Option<u64>) {
        *self.free.lock().unwrap() = mib;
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

    /// The instances of our model loaded now, as (identifier, context).
    fn ours(&self) -> Vec<(String, u64)> {
        let models = self.models.lock().unwrap();
        models
            .iter()
            .filter(|m| m["key"] == MODEL)
            .flat_map(|m| m["loaded_instances"].as_array().unwrap().clone())
            .map(|i| {
                (
                    i["id"].as_str().unwrap().to_string(),
                    i["config"]["context_length"].as_u64().unwrap(),
                )
            })
            .collect()
    }
}

impl Machine for Fake {
    fn list(&self, _: Duration) -> Option<Value> {
        Some(json!({"models": self.models.lock().unwrap().clone()}))
    }
    fn tool_present(&self) -> bool {
        true
    }
    fn run_tool(&self, args: &[String], _: Duration) -> Ran {
        if args.first().map(String::as_str) == Some("unload") {
            self.unload_threads
                .lock()
                .unwrap()
                .push(std::thread::current().name().unwrap_or("").to_string());
            // Taken out first: a panic in it must not poison the fake.
            let hook = self.on_unload.lock().unwrap().take();
            if let Some(mut f) = hook {
                f();
            }
        }
        if args.first().map(String::as_str) == Some("load")
            && self.fail_long.load(Ordering::SeqCst)
            && args.iter().any(|a| a == "1048576")
        {
            self.runs.lock().unwrap().push(args.to_vec());
            self.ran.notify_all();
            return Ran::Exited(1);
        }
        let mut models = self.models.lock().unwrap();
        let mut loaded = None;
        match args.first().map(String::as_str) {
            Some("load") => {
                let pos = |k: &str| args.iter().position(|a| a == k).unwrap();
                let ctx: u64 = args[pos("--context-length") + 1].parse().unwrap();
                loaded = Some(ctx);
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
        let hook = self.on_load.lock().unwrap().clone();
        if let (Some(f), Some(ctx)) = (hook, loaded) {
            f(ctx);
        }
        self.runs.lock().unwrap().push(args.to_vec());
        self.ran.notify_all();
        Ran::Exited(0)
    }
    fn free_vram_mib(&self) -> Option<u64> {
        self.free_reads.fetch_add(1, Ordering::SeqCst);
        *self.free.lock().unwrap()
    }
    fn reserved_file(&self) -> bool {
        self.reserved.load(Ordering::SeqCst)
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
    /// The warm-up's hand-set clock (nothing idles in these tests).
    clock: Arc<Mutex<Duration>>,
}

fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-memory-{name}-{}",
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
        "{} isn't built: run the workspace's tests (cargo test --workspace) or build hideout-acp first",
        fake.display()
    );
    fake
}

/// What the per-PC model file says.
#[derive(Clone, Copy, PartialEq)]
enum Pass {
    /// A pass for exactly the model, 1M and its 21 GiB file.
    Yes,
    /// No file at all.
    NoFile,
    /// A recorded fail.
    Fail,
    /// A pass whose size is not the Long size.
    OtherSize,
    /// A pass for another file size (the model changed on this PC since).
    OtherFile,
}

fn model_file(p: Pass) -> Option<String> {
    let (long, recall, bytes, result) = match p {
        Pass::NoFile => return None,
        Pass::Yes => (LONG, LONG, 21 * GIB, "pass"),
        Pass::Fail => (LONG, LONG, 21 * GIB, "fail"),
        Pass::OtherSize => (LONG, 524_288, 21 * GIB, "pass"),
        Pass::OtherFile => (LONG, LONG, 20 * GIB, "pass"),
    };
    Some(format!(
        "version = 1\n\n[[model]]\nid = \"{MODEL}\"\nlong_context = {long}\n\n[model.recall]\nlong_context = {recall}\nfile_bytes = {bytes}\nresult = \"{result}\"\nat = 1765400000\n"
    ))
}

fn world(name: &str, pass: Pass) -> World {
    let root = scratch(name);
    let (data, den, install) = (
        root.join("data"),
        root.join("fox den"),
        root.join("install"),
    );
    for d in [&data, &den, &install] {
        std::fs::create_dir_all(d).unwrap();
    }
    if let Some(text) = model_file(pass) {
        std::fs::write(data.join("local-models.toml"), text).unwrap();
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

fn env_turn() -> Vec<Step> {
    vec![Step::EchoEnv(vec![WINDOW.to_string()])]
}

fn usage(used: u64, size: u64) -> Step {
    Step::Update(json!({"sessionUpdate": "usage_update", "used": used, "size": size}))
}

/// Every first turn says its window; a second one stalls until Stop.
fn window_then_stall() -> Scenario {
    scenario(vec![env_turn(), vec![Step::Stall]])
}

/// Every turn says its window.
fn windows() -> Scenario {
    scenario(vec![env_turn(), env_turn(), env_turn()])
}

fn app(w: &World, sc: &Scenario) -> (Service, Warm) {
    let path = w.root.join("sc.json");
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    let parent: BTreeMap<String, OsString> = ["SYSTEMROOT", "PATH"]
        .into_iter()
        .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v)))
        .collect();
    let route = Arc::new(Mutex::new(
        LocalRoute::new(LocalSpec::shipped()).with_models(w.data.join("local-models.toml")),
    ));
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
        settings: Some(w.data.join("workbench.toml")),
    };
    let a = Service::live(
        Store::open(&w.data).0,
        Engine::claude_local(MODEL),
        "i1",
        setup,
    );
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

fn event(panel: &str, node: &str, kind: &str, value: Value) -> Value {
    call(
        "ui.event",
        json!({"panel": panel, "node": node, "kind": kind, "value": value}),
    )
}

fn child(id: &str) -> String {
    format!("{PANEL}.{id}")
}

fn answer(out: &[Value]) -> &Value {
    out.iter().find(|m| m["id"] == 7).expect("an answer")
}

fn visible(app: &mut Service) {
    hub(
        app,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": PANEL, "state": "visible"}}),
    );
    // (#1946) A page coming into sight starts no warm-up: these tests need one running, so
    // the user's wake is stood in for here.
    if let Some(w) = app.warm() {
        w.begin();
    }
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
        event(
            &child(&id),
            "wb-pick",
            "picked",
            json!(w.den.display().to_string()),
        ),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    send(app, &id, text);
    id
}

fn send(app: &mut Service, id: &str, text: &str) {
    let r = try_send(app, id, text);
    assert!(r.get("error").is_none(), "{r}");
}

fn try_send(app: &mut Service, id: &str, text: &str) -> Value {
    let out = hub(app, event(&child(id), "wb-composer", "submit", json!(text)));
    answer(&out).clone()
}

fn until(app: &mut Service, what: &str, mut done: impl FnMut(&Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left);
        let mut s = Session::new(io::empty(), Vec::new());
        app.flush(&mut s).unwrap();
    }
}

fn flush(app: &mut Service) {
    let mut s = Session::new(io::empty(), Vec::new());
    app.flush(&mut s).unwrap();
}

fn end_of(app: &Service, id: &str, n: usize) -> Option<TurnEnd> {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .and_then(|t| t.end.clone())
}

fn ended(app: &Service, id: &str, n: usize) -> bool {
    end_of(app, id, n).is_some()
}

fn text_of(app: &Service, id: &str, n: usize) -> String {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .map(|t| {
            t.items
                .iter()
                .filter_map(|i| match i {
                    hideout_acp::model::Item::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The window the engine of turn `n` was told.
fn window_of(app: &Service, id: &str, n: usize) -> String {
    let said = text_of(app, id, n);
    said.rsplit('=')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn find_node<'a>(tree: &'a Value, id: &str) -> Option<&'a Value> {
    if tree["id"] == id {
        return Some(tree);
    }
    tree["children"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| find_node(c, id))
}

fn prop(tree: &Value, id: &str, prop: &str) -> Value {
    find_node(tree, id).map_or(Value::Null, |n| n["props"][prop].clone())
}

fn engines_ids(a: &Service) -> Vec<String> {
    find_node(&a.page_tree(), "wb-engines").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect()
}

fn conv(a: &Service, id: &str) -> Value {
    conversation_tree(a.conversation(id).expect("the conversation"))
}

fn conv_ids(a: &Service, id: &str) -> Vec<String> {
    conv(a, id)["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect()
}

fn pick_default(a: &mut Service, said: impl serde::Serialize) -> Value {
    let out = hub(a, event(PANEL, memory::CHOICE, "change", json!(said)));
    answer(&out).clone()
}

fn pick_here(a: &mut Service, id: &str, said: &str) -> Value {
    let out = hub(a, event(&child(id), memory::HEADER, "change", json!(said)));
    answer(&out).clone()
}

fn settings(w: &World) -> toml::Table {
    toml::from_str(&std::fs::read_to_string(w.data.join("workbench.toml")).unwrap()).unwrap()
}

fn write_settings(w: &World, text: &str) {
    std::fs::write(w.data.join("workbench.toml"), text).unwrap();
}

/// The app with the page in sight and the model ready (the list is read, Long may be offered).
fn ready(w: &World, sc: &Scenario) -> (Service, Warm) {
    let (mut a, warm) = app(w, sc);
    visible(&mut a);
    until(&mut a, "the model ready", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    (a, warm)
}

fn first_reply(a: &mut Service, w: &World) -> String {
    let id = send_new(a, w, "Hi");
    until(a, "the first reply", |a| ended(a, &id, 0));
    assert!(
        matches!(end_of(a, &id, 0), Some(TurnEnd::Stopped(_))),
        "{:?}",
        end_of(a, &id, 0)
    );
    id
}

// ---------------------------------------------------------------------------------------------
// What is offered

#[test]
fn long_is_offered_only_on_a_pass_for_this_model_size_and_file_and_a_list_read() {
    for pass in [Pass::NoFile, Pass::Fail, Pass::OtherSize, Pass::OtherFile] {
        let w = world("none", pass);
        let (mut a, _) = ready(&w, &windows());
        let ids = engines_ids(&a);
        for id in [memory::CHOICE, memory::NOTE, memory::DAMAGED, memory::GONE] {
            assert!(!ids.contains(&id.to_string()), "{id}: {ids:?}");
        }
        let id = first_reply(&mut a, &w);
        assert!(!conv_ids(&a, &id).contains(&memory::HEADER.to_string()));
        a.shutdown();
    }
    // A pass, but no list read yet this run: an unknown is never a pass.
    let w = world("nolist", Pass::Yes);
    let (a, _) = app(&w, &windows());
    assert!(!engines_ids(&a).contains(&memory::CHOICE.to_string()));
    // The page never changes the files: no settings file, no model file touched.
    assert!(!w.data.join("workbench.toml").exists());
    assert!(w.data.join("local-models.toml").exists());
}

#[test]
fn drawing_never_sets_a_damaged_model_file_aside() {
    let w = world("damaged-file", Pass::NoFile);
    std::fs::write(w.data.join("local-models.toml"), "nonsense = [").unwrap();
    let (a, _) = ready(&w, &windows());
    let _ = a.page_tree();
    assert!(w.data.join("local-models.toml").exists());
    assert!(!w.data.join("local-models.toml.bad").exists());
    assert!(!engines_ids(&a).contains(&memory::CHOICE.to_string()));
}

#[test]
fn the_engines_box_sits_after_the_sleep_note_and_before_long_conversations() {
    let w = world("rows", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    let tree = a.page_tree();
    let c = find_node(&tree, memory::CHOICE).expect("the box");
    assert_eq!(c["type"], "choice");
    assert_eq!(c["props"]["label"], "Memory for new conversations");
    assert_eq!(c["props"]["value"], "Everyday (262K)");
    assert_eq!(
        c["props"]["options"],
        json!(["Everyday (262K)", "Long (1M)"])
    );
    assert!(c["props"].get("repick").is_none());
    assert_eq!(prop(&tree, memory::NOTE, "text"), memory::NOTE_WORDS);
    assert_eq!(
        memory::NOTE_WORDS,
        "Long lets Claude keep more of a long conversation in mind before it summarizes. It takes more graphics memory, so Claude on this PC is slower to wake and leaves less for games while it's awake. If there isn't enough free graphics memory, Claude starts with a shorter memory and says so. Each conversation can change its own Context size at the top of its page."
    );
    let ids = engines_ids(&a);
    let at = |id: &str| {
        ids.iter()
            .position(|i| i == id)
            .unwrap_or_else(|| panic!("{ids:?}"))
    };
    assert!(at("wb-engine-sleep-note") < at(memory::CHOICE), "{ids:?}");
    assert!(at(memory::CHOICE) < at(memory::NOTE), "{ids:?}");
    let root = a.page_tree();
    let order: Vec<&str> = root["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(
        order.iter().position(|i| *i == "wb-engines") < order.iter().position(|i| *i == "wb-lc"),
        "{order:?}"
    );
    // Gaming mode doesn't hide it: a pick saves and nothing loads.
    hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "facts.changed",
               "params": {"subscription": 2, "key": "hub.gaming", "value": true}}),
    );
    assert!(engines_ids(&a).contains(&memory::CHOICE.to_string()));
    a.shutdown();
}

#[test]
fn the_stored_default_is_shown_and_a_hand_edit_is_seen_at_the_next_draw() {
    let w = world("hand", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    write_settings(&w, &format!("[memory]\n'{MODEL}' = 'long'\n"));
    assert_eq!(prop(&a.page_tree(), memory::CHOICE, "value"), "Long (1M)");
    write_settings(&w, &format!("[memory]\n'{MODEL}' = 'everyday'\n"));
    assert_eq!(
        prop(&a.page_tree(), memory::CHOICE, "value"),
        "Everyday (262K)"
    );
    a.shutdown();
}

#[test]
fn a_value_that_cannot_be_used_shows_everyday_says_so_and_a_pick_saves_it_again() {
    for (name, text) in [
        ("word", format!("[memory]\n'{MODEL}' = 'huge'\n")),
        ("number", format!("[memory]\n'{MODEL}' = 5\n")),
        ("not-a-table", "memory = 'long'\n".to_string()),
        ("broken", "engine_install = [\n".to_string()),
    ] {
        let w = world(&format!("bad-{name}"), Pass::Yes);
        write_settings(&w, &text);
        let (mut a, warm) = ready(&w, &windows());
        let tree = a.page_tree();
        assert_eq!(
            prop(&tree, memory::CHOICE, "value"),
            "Everyday (262K)",
            "{name}"
        );
        assert_eq!(prop(&tree, memory::CHOICE, "repick"), true, "{name}");
        assert_eq!(
            prop(&tree, memory::DAMAGED, "text"),
            "The saved memory couldn't be used, so new conversations use Everyday (262K). Pick one above to save it again.",
            "{name}"
        );
        assert_eq!(prop(&tree, memory::DAMAGED, "tone"), "attention");
        // C4a's line doesn't count this key.
        if name != "broken" {
            assert!(find_node(&tree, "wb-lc-damaged").is_none(), "{name}");
        }
        let _ = warm;
        let r = pick_default(&mut a, "Everyday (262K)");
        assert!(r.get("error").is_none(), "{name}: {r}");
        let t = a.page_tree();
        assert!(find_node(&t, memory::DAMAGED).is_none(), "{name}");
        assert_eq!(
            settings(&w)["memory"][MODEL].as_str(),
            Some("everyday"),
            "{name}"
        );
        a.shutdown();
    }
}

#[test]
fn a_long_default_whose_pass_went_stale_says_so_draws_no_box_and_is_kept() {
    let w = world("gone", Pass::OtherFile);
    let text = format!("[memory]\n'{MODEL}' = 'long'\n");
    write_settings(&w, &text);
    let (a, _) = ready(&w, &windows());
    let tree = a.page_tree();
    assert!(find_node(&tree, memory::CHOICE).is_none());
    assert!(find_node(&tree, memory::NOTE).is_none());
    assert_eq!(
        prop(&tree, memory::GONE, "text"),
        format!("Long memory isn't offered for {MODEL} on this PC now, so new conversations use Everyday (262K). Your pick of Long is kept and used again when Long is offered.")
    );
    assert_eq!(prop(&tree, memory::GONE, "tone"), "off");
    assert_eq!(
        std::fs::read_to_string(w.data.join("workbench.toml")).unwrap(),
        text
    );
    // A conversation made now is Everyday, and its start asks for the everyday size.
    assert_eq!(a.store().entries().len(), 0);
}

#[test]
fn a_pick_saves_its_own_key_keeps_the_others_and_a_press_not_shown_is_stale() {
    let w = world("save", Pass::Yes);
    write_settings(
        &w,
        "project_search = false\nlocal_sleep_after_s = 120\n[memory]\nother = 'long'\n[context.claude-agent]\nauto_compact = false\n",
    );
    let (mut a, warm) = ready(&w, &windows());
    let r = pick_default(&mut a, "Long (1M)");
    assert!(r.get("error").is_none(), "{r}");
    let t = settings(&w);
    assert_eq!(t["memory"][MODEL].as_str(), Some("long"));
    assert_eq!(t["memory"]["other"].as_str(), Some("long"));
    assert_eq!(t["project_search"].as_bool(), Some(false));
    assert_eq!(t["local_sleep_after_s"].as_integer(), Some(120));
    assert_eq!(
        t["context"]["claude-agent"]["auto_compact"].as_bool(),
        Some(false)
    );
    assert!(w.data.join("workbench.toml.bak").is_file());
    assert_eq!(prop(&a.page_tree(), memory::CHOICE, "value"), "Long (1M)");
    let _ = warm;
    // Everyday is written too: an explicit pick is the user's.
    let r = pick_default(&mut a, "Everyday (262K)");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(settings(&w)["memory"][MODEL].as_str(), Some("everyday"));
    // Words the page doesn't show are stale, and nothing is written.
    let before = std::fs::read_to_string(w.data.join("workbench.toml")).unwrap();
    for said in [json!("Long"), json!("Long (2M)"), json!(1), json!(null)] {
        let r = pick_default(&mut a, said.clone());
        assert_eq!(r["error"]["data"]["reason"], STALE, "{said}: {r}");
    }
    assert_eq!(
        std::fs::read_to_string(w.data.join("workbench.toml")).unwrap(),
        before
    );
    a.shutdown();
}

#[test]
fn a_press_after_the_offer_went_is_stale_too() {
    let w = world("offer-went", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    assert!(prop(&a.page_tree(), memory::CHOICE, "value").is_string());
    // The pass is replaced by a fail on disk after the page was drawn.
    std::fs::write(
        w.data.join("local-models.toml"),
        model_file(Pass::Fail).unwrap(),
    )
    .unwrap();
    let r = pick_default(&mut a, "Long (1M)");
    assert_eq!(r["error"]["data"]["reason"], STALE, "{r}");
    assert!(!w.data.join("workbench.toml").exists());
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// The choice of a conversation

#[test]
fn a_new_conversation_keeps_the_default_it_was_made_with() {
    let w = world("creation", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    let first = first_reply(&mut a, &w);
    assert_eq!(a.store().get(&first).unwrap().memory, Memory::Everyday);
    pick_default(&mut a, "Long (1M)");
    let second = first_reply(&mut a, &w);
    assert_eq!(a.store().get(&second).unwrap().memory, Memory::Long);
    // Changing the default later changes neither.
    pick_default(&mut a, "Everyday (262K)");
    assert_eq!(a.store().get(&second).unwrap().memory, Memory::Long);
    assert_eq!(a.store().get(&first).unwrap().memory, Memory::Everyday);
    a.shutdown();
    // It is on disk (only Long is written), and survives a restart.
    let raw = std::fs::read_to_string(w.data.join("conversations.json")).unwrap();
    let raw: String = raw.split_whitespace().collect();
    assert_eq!(raw.matches("\"memory\":\"long\"").count(), 1, "{raw}");
    let (s, _) = Store::open(&w.data);
    assert_eq!(s.get(&second).unwrap().memory, Memory::Long);
}

#[test]
fn a_missing_or_odd_stored_memory_is_everyday() {
    let w = world("missing", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    let id = first_reply(&mut a, &w);
    let entry = a.store().get(&id).unwrap().clone();
    a.shutdown();
    let mut v = serde_json::to_value(&entry).unwrap();
    assert!(v.get("memory").is_none(), "Everyday writes nothing: {v}");
    for odd in [json!("huge"), json!(3), json!(null), json!(["long"])] {
        v["memory"] = odd.clone();
        let e: hideout_workbench::store::Entry = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(e.memory, Memory::Everyday, "{odd}");
    }
    v["memory"] = json!("long");
    let e: hideout_workbench::store::Entry = serde_json::from_value(v).unwrap();
    assert_eq!(e.memory, Memory::Long);
}

#[test]
fn the_header_shows_memory_after_model_where_long_is_offered_and_never_otherwise() {
    let w = world("header", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    let id = first_reply(&mut a, &w);
    let ids = conv_ids(&a, &id);
    let at = |i: &str| {
        ids.iter()
            .position(|x| x == i)
            .unwrap_or_else(|| panic!("{ids:?}"))
    };
    assert!(at("wb-model") < at(memory::HEADER), "{ids:?}");
    assert!(at(memory::HEADER) < at("wb-state"), "{ids:?}");
    let t = conv(&a, &id);
    let c = find_node(&t, memory::HEADER).unwrap();
    assert_eq!(c["type"], "choice");
    assert_eq!(c["props"]["label"], "Context size");
    assert_eq!(c["props"]["value"], "Everyday (262K)");
    assert_eq!(
        c["props"]["options"],
        json!(["Everyday (262K)", "Long (1M)"])
    );
    assert!(find_node(&t, memory::NEXT).is_none());
    a.shutdown();
}

#[test]
fn a_change_saves_closes_the_idle_engine_and_says_what_the_next_message_does() {
    let w = world("change", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    let id = first_reply(&mut a, &w);
    assert!(a.is_live(&id));
    let r = pick_here(&mut a, &id, "Long (1M)");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(a.store().get(&id).unwrap().memory, Memory::Long);
    assert!(!a.is_live(&id), "the idle engine is closed at once");
    let t = conv(&a, &id);
    assert_eq!(
        prop(&t, memory::NEXT, "text"),
        "Claude starts with Long memory, 1M, at your next message."
    );
    assert_eq!(prop(&t, memory::NEXT, "live"), true);
    assert_eq!(prop(&t, memory::NEXT, "tone"), "off");
    assert_eq!(prop(&t, memory::HEADER, "value"), "Long (1M)");
    // The context line keeps its form.
    assert!(prop(&t, "wb-context", "text")
        .as_str()
        .unwrap()
        .starts_with("Context:"));
    // The next message starts Claude at the new size, swapping the smaller load, and the line goes.
    send(&mut a, &id, "More");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    // The engine's close did not unload the model (a Memory change is about to use it again), so
    // this message's start swaps it: one unload, one load at 1M, and the first reply is at 1M.
    assert_eq!(window_of(&a, &id, 1), "1048576", "{:?}", w.machine.runs());
    assert!(find_node(&conv(&a, &id), memory::NEXT).is_none());
    assert_eq!(w.machine.loads(), [262_144, LONG], "{:?}", w.machine.runs());
    assert_eq!(w.machine.of("unload").len(), 1, "{:?}", w.machine.runs());
    let ours = w.machine.ours();
    assert!(
        ours.len() == 1 && ours[0].1 == LONG,
        "one copy, at 1M: {ours:?}"
    );
    a.shutdown();
}

#[test]
fn the_idle_timer_still_ends_the_model_after_a_change_on_the_last_conversation() {
    let w = world("change-then-idle", Pass::Yes);
    let (mut a, warm) = ready(&w, &windows());
    let id = first_reply(&mut a, &w);
    let r = pick_here(&mut a, &id, "Long (1M)");
    assert!(r.get("error").is_none(), "{r}");
    assert!(!a.is_live(&id), "the idle engine is closed");
    // The close did not unload the model (the next message is about to use it again)...
    assert_eq!(w.machine.of("unload").len(), 0, "{:?}", w.machine.runs());
    assert_eq!(w.machine.ours().len(), 1, "{:?}", w.machine.ours());
    // ...and nobody comes: the idle time passes and the timer ends it, once, on its own thread.
    *w.clock.lock().unwrap() += Duration::from_secs(warm.idle_s() + 1);
    assert!(warm.tick(), "the timer is counting");
    assert!(w.machine.wait_for("unload", 1), "{:?}", w.machine.runs());
    assert_eq!(
        *w.machine.unload_threads.lock().unwrap(),
        ["workbench-idle"],
        "{:?}",
        w.machine.runs()
    );
    assert!(w.machine.ours().is_empty(), "{:?}", w.machine.ours());
    a.shutdown();
}

#[test]
fn a_change_to_everyday_says_what_it_does_with_and_without_summarize() {
    let w = world("to-everyday", Pass::Yes);
    // The conversation's last reading is 300,000 of 1M: above Everyday.
    let sc = scenario(vec![vec![
        usage(300_000, LONG),
        Step::EchoEnv(vec![WINDOW.into()]),
    ]]);
    write_settings(&w, &format!("[memory]\n'{MODEL}' = 'long'\n"));
    let (mut a, _) = ready(&w, &sc);
    let id = first_reply(&mut a, &w);
    assert_eq!(a.store().get(&id).unwrap().memory, Memory::Long);
    let r = pick_here(&mut a, &id, "Everyday (262K)");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        prop(&conv(&a, &id), memory::NEXT, "text"),
        "Claude summarizes this conversation at your next message, to fit Everyday memory, 262K."
    );
    a.shutdown();
    // The same with Summarize off: refused, with the step.
    let w = world("to-everyday-off", Pass::Yes);
    write_settings(
        &w,
        &format!("[memory]\n'{MODEL}' = 'long'\n[context.claude-agent]\nauto_compact = false\n"),
    );
    let (mut a, _) = ready(&w, &sc);
    let id = first_reply(&mut a, &w);
    let r = pick_here(&mut a, &id, "Everyday (262K)");
    assert_eq!(
        r["error"]["data"]["reason"],
        "This conversation is too long for Everyday. Turn on Summarize automatically under Long conversations on the Workbench page, or keep Long."
    );
    assert_eq!(
        a.store().get(&id).unwrap().memory,
        Memory::Long,
        "unchanged"
    );
    assert!(a.is_live(&id), "nothing was closed");
    a.shutdown();
}

#[test]
fn with_no_reading_or_one_under_everyday_nothing_is_too_long() {
    // No usage reading: never 0, never a refusal.
    let w = world("no-reading", Pass::Yes);
    write_settings(
        &w,
        &format!("[memory]\n'{MODEL}' = 'long'\n[context.claude-agent]\nauto_compact = false\n"),
    );
    let (mut a, _) = ready(&w, &windows());
    let id = first_reply(&mut a, &w);
    assert!(a.conversation(&id).unwrap().thread.usage.is_none());
    let r = pick_here(&mut a, &id, "Everyday (262K)");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        prop(&conv(&a, &id), memory::NEXT, "text"),
        "Claude starts with Everyday memory, 262K, at your next message."
    );
    a.shutdown();
    // A reading under Everyday.
    let w = world("small-reading", Pass::Yes);
    write_settings(
        &w,
        &format!("[memory]\n'{MODEL}' = 'long'\n[context.claude-agent]\nauto_compact = false\n"),
    );
    let sc = scenario(vec![vec![
        usage(40_000, LONG),
        Step::EchoEnv(vec![WINDOW.into()]),
    ]]);
    let (mut a, _) = ready(&w, &sc);
    let id = first_reply(&mut a, &w);
    let r = pick_here(&mut a, &id, "Everyday (262K)");
    assert!(r.get("error").is_none(), "{r}");
    a.shutdown();
}

#[test]
fn a_change_is_refused_while_a_reply_runs_and_a_stale_press_says_the_list_changed() {
    let w = world("refused", Pass::Yes);
    let (mut a, _) = ready(&w, &window_then_stall());
    let id = first_reply(&mut a, &w);
    send(&mut a, &id, "Keep going");
    until(&mut a, "the reply to be running", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Working)
    });
    let r = pick_here(&mut a, &id, "Long (1M)");
    assert_eq!(
        r["error"]["data"]["reason"],
        "Wait for Claude to finish, or press Stop, then change Context size."
    );
    assert_eq!(a.store().get(&id).unwrap().memory, Memory::Everyday);
    assert!(a.is_live(&id));
    // Stop, then the same press works; a press for words not shown is stale.
    hub(&mut a, event(&child(&id), "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| ended(a, &id, 1));
    let r = pick_here(&mut a, &id, "Long (2M)");
    assert_eq!(r["error"]["data"]["reason"], LIST_CHANGED, "{r}");
    let r = pick_here(&mut a, &id, "Long (1M)");
    assert!(r.get("error").is_none(), "{r}");
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// The swap

#[test]
fn a_long_start_swaps_the_smaller_load_closes_the_other_idle_engine_and_loads_once() {
    let w = world("swap-start", Pass::Yes);
    let (mut a, warm) = ready(&w, &windows());
    assert_eq!(w.machine.loads(), [262_144]);
    let first = first_reply(&mut a, &w);
    assert_eq!(window_of(&a, &first, 0), "262144");
    assert!(a.is_live(&first));
    // Long becomes the default; a new conversation asks for it.
    pick_default(&mut a, "Long (1M)");
    let reads = w.machine.free_reads.load(Ordering::SeqCst);
    let second = first_reply(&mut a, &w);
    assert_eq!(window_of(&a, &second, 0), "1048576");
    assert_eq!(
        w.machine.loads(),
        [262_144, LONG],
        "one load at the larger size"
    );
    assert_eq!(w.machine.of("unload").len(), 1);
    assert_eq!(w.machine.ours().len(), 1);
    assert_eq!(w.machine.ours()[0].1, LONG);
    assert_eq!(
        w.machine.free_reads.load(Ordering::SeqCst) - reads,
        1,
        "one free-memory read for the swap"
    );
    assert!(!a.is_live(&first), "the other idle engine was closed first");
    assert!(a.is_live(&second));
    // No line: Long was got.
    assert!(find_node(&conv(&a, &second), "wb-memory-short").is_none());
    // The first conversation (Everyday) resumes on the larger load: no second copy, its own
    // window.
    send(&mut a, &first, "Again");
    until(&mut a, "its second reply", |a| ended(a, &first, 1));
    assert_eq!(window_of(&a, &first, 1), "262144");
    assert_eq!(w.machine.loads(), [262_144, LONG], "no second copy");
    assert!(find_node(&conv(&a, &first), "wb-memory-short").is_none());
    assert!(!warm.busy(0, 0));
    a.shutdown();
}

#[test]
fn another_conversation_answering_keeps_the_smaller_load_with_its_own_line_and_a_message_upgrades_later(
) {
    let w = world("busy", Pass::Yes);
    let (mut a, warm) = ready(&w, &window_then_stall());
    let first = first_reply(&mut a, &w);
    // The first conversation's second turn stalls: Claude is answering here.
    send(&mut a, &first, "Work");
    until(&mut a, "the reply to be running", |a| {
        a.conversation(&first)
            .is_some_and(|c| c.phase == hideout_workbench::conversation::Phase::Working)
    });
    pick_default(&mut a, "Long (1M)");
    let second = first_reply(&mut a, &w);
    assert_eq!(
        w.machine.of("unload").len(),
        0,
        "nothing was unloaded under a reply"
    );
    assert_eq!(w.machine.loads(), [262_144]);
    assert_eq!(window_of(&a, &second, 0), "262144");
    let said = prop(&conv(&a, &second), "wb-memory-short", "text");
    assert_eq!(
        said,
        "Started with a shorter memory, 262K, because Claude was answering in another conversation. To get 1M, send your next message here when that reply is done."
    );
    assert!(a.is_live(&first), "its reply was not touched");
    // After that reply, the next message here gets the larger size by itself.
    hub(
        &mut a,
        event(&child(&first), "wb-stop", "click", Value::Null),
    );
    until(&mut a, "the stop", |a| ended(a, &first, 1));
    send(&mut a, &second, "Now");
    until(&mut a, "the second reply", |a| ended(a, &second, 1));
    assert_eq!(window_of(&a, &second, 1), "1048576");
    assert_eq!(w.machine.loads(), [262_144, LONG]);
    assert_eq!(w.machine.of("unload").len(), 1);
    assert!(find_node(&conv(&a, &second), "wb-memory-short").is_none());
    assert!(!warm.busy(0, 0));
    a.shutdown();
}

#[test]
fn not_enough_free_memory_keeps_the_load_says_memory_and_one_read_a_message_decides_again() {
    let w = world("memory-line", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    // A game now holds most of the card.
    w.machine.set_free(Some(10_000));
    let reads = w.machine.free_reads.load(Ordering::SeqCst);
    let id = first_reply(&mut a, &w);
    assert_eq!(window_of(&a, &id, 0), "262144");
    assert_eq!(w.machine.free_reads.load(Ordering::SeqCst) - reads, 1);
    assert_eq!(w.machine.of("unload").len(), 0);
    assert_eq!(
        prop(&conv(&a, &id), "wb-memory-short", "text"),
        "Started with a shorter memory, 262K, because there wasn't enough free graphics memory, so Claude keeps less of a long conversation in mind. To get 1M, close games or apps that use the graphics card, then send your next message here."
    );
    // Still not enough at the next message: one more read, nothing run, the line stays.
    let reads = w.machine.free_reads.load(Ordering::SeqCst);
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    assert_eq!(w.machine.free_reads.load(Ordering::SeqCst) - reads, 1);
    assert_eq!(w.machine.of("unload").len(), 0);
    assert!(find_node(&conv(&a, &id), "wb-memory-short").is_some());
    // The game closes: the next message swaps, restarts Claude on the larger load and the line goes.
    w.machine.set_free(Some(30_000));
    send(&mut a, &id, "Once more");
    until(&mut a, "the third reply", |a| ended(a, &id, 2));
    assert_eq!(window_of(&a, &id, 2), "1048576");
    assert_eq!(w.machine.loads(), [262_144, LONG]);
    assert!(find_node(&conv(&a, &id), "wb-memory-short").is_none());
    a.shutdown();
}

#[test]
fn another_programs_smaller_load_is_never_touched_and_keeps_its_own_words() {
    let w = world("other-app", Pass::Yes);
    // Another program has the model loaded at 32K before the app does anything.
    w.machine.models.lock().unwrap()[0]["loaded_instances"] =
        json!([{"id": "someone-else", "config": {"context_length": 32_768}}]);
    write_settings(&w, &format!("[memory]\n'{MODEL}' = 'long'\n"));
    let (mut a, _) = ready(&w, &windows());
    let r = pick_default(&mut a, "Long (1M)");
    assert!(r.get("error").is_none(), "{r}");
    let id = first_reply(&mut a, &w);
    assert_eq!(
        w.machine.runs(),
        Vec::<Vec<String>>::new(),
        "nothing run at all"
    );
    assert_eq!(window_of(&a, &id, 0), "32768");
    assert_eq!(
        prop(&conv(&a, &id), "wb-memory-short", "text"),
        "Started with a shorter memory, 32K, because another program on this PC had already loaded the model at that size, so Claude keeps less of a long conversation in mind. To get 1M, unload the model in the app that runs it, then start a new conversation."
    );
    // A later message never tries either.
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    assert_eq!(w.machine.runs(), Vec::<Vec<String>>::new());
    a.shutdown();
}

#[test]
fn a_panic_in_the_swap_at_a_start_leaves_no_hold_no_turn_and_retry_works() {
    let w = world("panic-start", Pass::Yes);
    let (mut a, warm) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    let armed = Arc::new(AtomicBool::new(true));
    let a2 = armed.clone();
    *w.machine.on_unload.lock().unwrap() = Some(Box::new(move || {
        if a2.swap(false, Ordering::SeqCst) {
            panic!("a panic in the swap, on purpose");
        }
    }));
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the turn to end", |a| ended(a, &id, 0));
    assert!(!armed.load(Ordering::SeqCst), "the swap did panic");
    // The panic is this Send's answer (no second load behind the user's back), with the plain words
    // and Retry.
    assert_eq!(
        end_of(&a, &id, 0),
        Some(TurnEnd::Failed(Failure::StartProblem))
    );
    assert_eq!(
        failure_words(&Failure::StartProblem, "Claude"),
        "The app hit a problem while starting Claude, so your message wasn't sent. Nothing was lost. Press Retry."
    );
    flush(&mut a);
    assert!(!warm.busy(0, 0), "no turn and no start is left counted");
    assert!(!warm.long_wake(), "no wake is left set");
    assert_eq!(
        w.machine.loads(),
        [262_144],
        "no load followed the panic: {:?}",
        w.machine.runs()
    );
    // The refused start's runner went with the last engine, and its release unloads the load on
    // a thread of its own (the swap's own unload panicked before it ran): it is waited for, so
    // the Retry meets a settled model, not a race.
    assert!(w.machine.wait_for("unload", 1), "{:?}", w.machine.runs());
    assert!(w.machine.ours().is_empty(), "{:?}", w.machine.ours());
    // Retry: the swap is not stuck.
    // (A Retry sends the message again, as the next turn.)
    hub(&mut a, event(&child(&id), "t0-retry", "click", Value::Null));
    until(&mut a, "the reply", |a| ended(a, &id, 1));
    assert!(matches!(end_of(&a, &id, 1), Some(TurnEnd::Stopped(_))));
    assert_eq!(
        window_of(&a, &id, 1),
        "1048576",
        "{:?} {:?}",
        w.machine.runs(),
        w.machine.unload_threads.lock().unwrap()
    );
    flush(&mut a);
    a.shutdown();
}

#[test]
fn a_panic_in_the_upgrade_at_a_message_ends_the_turn_and_leaves_nothing_counted() {
    let w = world("panic-message", Pass::Yes);
    let (mut a, warm) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    w.machine.set_free(Some(10_000));
    let id = first_reply(&mut a, &w);
    assert!(find_node(&conv(&a, &id), "wb-memory-short").is_some());
    w.machine.set_free(Some(30_000));
    *w.machine.on_unload.lock().unwrap() =
        Some(Box::new(|| panic!("a panic in the upgrade, on purpose")));
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    assert_eq!(
        end_of(&a, &id, 1),
        Some(TurnEnd::Failed(Failure::ReadyCheck))
    );
    flush(&mut a);
    assert!(!warm.busy(0, 0), "the turn count and the holds are clear");
    assert!(warm.sleep_state() != Some(hideout_workbench::route_local::warm::Sleep::Waking));
    a.shutdown();
}

#[test]
fn gaming_mode_at_a_message_loads_nothing_and_the_upgrade_waits() {
    let w = world("gaming-message", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    w.machine.set_free(Some(10_000));
    let id = first_reply(&mut a, &w);
    w.machine.set_free(Some(30_000));
    let before = w.machine.runs().len();
    hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "facts.changed",
               "params": {"subscription": 2, "key": "hub.gaming", "value": true}}),
    );
    let r = try_send(&mut a, &id, "Again");
    let _ = r;
    flush(&mut a);
    let loaded_since = w.machine.runs()[before.min(w.machine.runs().len())..]
        .iter()
        .filter(|r| r[0] == "load")
        .count();
    assert_eq!(
        loaded_since,
        0,
        "nothing loads while gaming: {:?}",
        w.machine.runs()
    );
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// A hold that begins while the Long load runs

/// `f` runs when a load at 1M has just been done.
fn on_long_load(w: &World, f: impl Fn() + Send + Sync + 'static) {
    *w.machine.on_load.lock().unwrap() = Some(Arc::new(move |ctx| {
        if ctx == LONG {
            f();
        }
    }));
}

#[test]
fn gaming_mode_turned_on_during_a_long_load_at_a_start_unloads_it_and_refuses() {
    let w = world("gaming-during-start", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    let m = w.machine.clone();
    on_long_load(&w, move || m.gaming.store(true, Ordering::SeqCst));
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert_eq!(end_of(&a, &id, 0), Some(TurnEnd::Failed(Failure::Gaming)));
    assert_eq!(w.machine.loads(), [262_144, LONG]);
    // The Long load is unloaded again (the swap's own unload, then this one).
    assert!(w.machine.wait_for("unload", 2), "{:?}", w.machine.runs());
    assert!(w.machine.ours().is_empty(), "{:?}", w.machine.ours());
    a.shutdown();
}

#[test]
fn the_reservation_set_during_a_long_load_at_a_start_unloads_it_and_refuses() {
    let w = world("reserved-during-start", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    let m = w.machine.clone();
    on_long_load(&w, move || m.reserved.store(true, Ordering::SeqCst));
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert!(
        matches!(
            end_of(&a, &id, 0),
            Some(TurnEnd::Failed(Failure::GpuReserved { .. }))
        ),
        "{:?}",
        end_of(&a, &id, 0)
    );
    assert!(w.machine.wait_for("unload", 2), "{:?}", w.machine.runs());
    assert!(w.machine.ours().is_empty(), "{:?}", w.machine.ours());
    a.shutdown();
}

#[test]
fn a_warm_up_load_that_finishes_under_thickets_reservation_file_is_unloaded() {
    // Only the file says it (no fact was told to the app): the refusal and the unload agree.
    let w = world("reserved-file-warm-up", Pass::Yes);
    let m = w.machine.clone();
    *w.machine.on_load.lock().unwrap() =
        Some(Arc::new(move |_| m.reserved.store(true, Ordering::SeqCst)));
    let (mut a, warm) = app(&w, &windows());
    visible(&mut a);
    until(&mut a, "the warm-up to be refused", |_| {
        matches!(warm.warmth(), Warmth::Reserved)
    });
    assert!(w.machine.wait_for("unload", 1), "{:?}", w.machine.runs());
    assert_eq!(
        *w.machine.unload_threads.lock().unwrap(),
        ["workbench-unload"],
        "{:?}",
        w.machine.runs()
    );
    assert!(w.machine.ours().is_empty(), "{:?}", w.machine.ours());
    a.shutdown();
}

/// A conversation whose start was short (a game held the memory), the memory free again, and a
/// hold set when the Long load of its next message has run.
fn short_then_upgrade(
    name: &str,
    hold: impl Fn(&Fake) + Send + Sync + 'static,
) -> (World, Service, String) {
    let w = world(name, Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    w.machine.set_free(Some(10_000));
    let id = first_reply(&mut a, &w);
    assert!(find_node(&conv(&a, &id), "wb-memory-short").is_some());
    w.machine.set_free(Some(30_000));
    let m = w.machine.clone();
    on_long_load(&w, move || hold(&m));
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    (w, a, id)
}

#[test]
fn gaming_mode_turned_on_during_a_long_load_at_a_message_unloads_it_and_refuses() {
    let (w, mut a, id) = short_then_upgrade("gaming-during-message", |m| {
        m.gaming.store(true, Ordering::SeqCst)
    });
    assert_eq!(end_of(&a, &id, 1), Some(TurnEnd::Failed(Failure::Gaming)));
    assert_eq!(w.machine.loads(), [262_144, LONG]);
    unloaded_by_the_swap_itself(&w);
    a.shutdown();
}

#[test]
fn the_reservation_set_during_a_long_load_at_a_message_unloads_it_and_refuses() {
    let (w, mut a, id) = short_then_upgrade("reserved-during-message", |m| {
        m.reserved.store(true, Ordering::SeqCst)
    });
    assert!(
        matches!(
            end_of(&a, &id, 1),
            Some(TurnEnd::Failed(Failure::GpuReserved { .. }))
        ),
        "{:?}",
        end_of(&a, &id, 1)
    );
    unloaded_by_the_swap_itself(&w);
    a.shutdown();
}

/// The Long load was unloaded again by the message's own check, on its own thread, before the
/// turn was refused: the turn is counted, so no later hold would do it. Where the unload ran is
/// asserted, not only that it happened: without the check a release queued behind the refused
/// start would unload it a moment later on another thread, and a count taken at the end of the
/// turn would pass or fail on that race.
fn unloaded_by_the_swap_itself(w: &World) {
    assert!(w.machine.wait_for("unload", 2), "{:?}", w.machine.runs());
    assert_eq!(
        *w.machine.unload_threads.lock().unwrap(),
        ["workbench-reload", "workbench-reload"],
        "{:?}",
        w.machine.runs()
    );
    assert!(w.machine.ours().is_empty(), "{:?}", w.machine.ours());
}

// ---------------------------------------------------------------------------------------------
// The swap is a wake

/// What the warm-up says while a Long load runs, and 31 s into it (the hand clock).
type Seen = Arc<Mutex<Vec<(Option<Sleep>, Option<String>, bool, Option<String>)>>>;

fn watch_the_wake(w: &World, warm: &Warm) -> Seen {
    let seen: Seen = Arc::new(Mutex::new(vec![]));
    let (wm, clock, s2) = (warm.clone(), w.clock.clone(), seen.clone());
    on_long_load(w, move || {
        let (state, words) = (wm.sleep_state(), wm.words().map(|x| x.0));
        *clock.lock().unwrap() += Duration::from_secs(31);
        wm.tick();
        s2.lock()
            .unwrap()
            .push((state, words, wm.long_wake(), wm.words().map(|x| x.0)));
    });
    seen
}

fn assert_waking(seen: &Seen, warm: &Warm) {
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "one Long load");
    let (state, words, long, long_words) = &seen[0];
    assert_eq!(*state, Some(Sleep::Waking), "Engines says waking");
    assert_eq!(words.as_deref(), Some(wake::WAKING));
    assert!(*long, "the long-wake words come at 30 s");
    assert_eq!(long_words.as_deref(), Some(wake::STILL_WAKING));
    assert_eq!(warm.sleep_state(), Some(Sleep::Awake), "the wake ended");
    assert!(!warm.long_wake());
}

#[test]
fn a_swap_at_a_start_reads_as_waking_and_says_the_long_words_at_thirty_seconds() {
    let w = world("wake-start", Pass::Yes);
    let (mut a, warm) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    let seen = watch_the_wake(&w, &warm);
    let _ = first_reply(&mut a, &w);
    assert_waking(&seen, &warm);
    a.shutdown();
}

#[test]
fn a_swap_at_a_message_reads_as_waking_and_says_the_long_words_at_thirty_seconds() {
    let w = world("wake-message", Pass::Yes);
    let (mut a, warm) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    w.machine.set_free(Some(10_000));
    let id = first_reply(&mut a, &w);
    w.machine.set_free(Some(30_000));
    let seen = watch_the_wake(&w, &warm);
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| ended(a, &id, 1));
    assert_waking(&seen, &warm);
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// A failed Long load

#[test]
fn a_failed_long_load_is_this_sends_answer_and_retry_says_restart_and_never_upgrades() {
    let w = world("long-failed", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    w.machine.fail_long.store(true, Ordering::SeqCst);
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert!(
        matches!(
            end_of(&a, &id, 0),
            Some(TurnEnd::Failed(Failure::LoadFailed { .. }))
        ),
        "{:?}",
        end_of(&a, &id, 0)
    );
    // Not tried again in the same Send, nor smaller behind the user's back.
    assert_eq!(w.machine.loads(), [262_144, LONG], "{:?}", w.machine.runs());
    // Retry: Everyday, and the line says what is true.
    hub(&mut a, event(&child(&id), "t0-retry", "click", Value::Null));
    until(&mut a, "the reply", |a| ended(a, &id, 1));
    assert!(matches!(end_of(&a, &id, 1), Some(TurnEnd::Stopped(_))));
    assert_eq!(window_of(&a, &id, 1), "262144");
    assert_eq!(
        prop(&conv(&a, &id), "wb-memory-short", "text"),
        "Started with a shorter memory, 262K, because Long memory, 1M, didn't load on this PC, so Claude keeps less of a long conversation in mind. To try 1M again, restart the app, then send your next message here."
    );
    // The next message does not try Long again, even with the memory free.
    send(&mut a, &id, "Again");
    until(&mut a, "the next reply", |a| ended(a, &id, 2));
    assert_eq!(w.machine.loads().iter().filter(|c| **c == LONG).count(), 1);
    assert_eq!(window_of(&a, &id, 2), "262144");
    a.shutdown();
}

#[test]
fn a_long_load_that_fails_at_a_message_says_restart_at_once_and_never_upgrades_again() {
    let w = world("long-failed-message", Pass::Yes);
    let (mut a, _) = ready(&w, &windows());
    pick_default(&mut a, "Long (1M)");
    // The start is short: a game holds the memory.
    w.machine.set_free(Some(10_000));
    let id = first_reply(&mut a, &w);
    assert!(prop(&conv(&a, &id), "wb-memory-short", "text")
        .as_str()
        .unwrap()
        .contains("close games or apps"));
    // The memory is free again, the message swaps, and the Long load fails.
    w.machine.set_free(Some(30_000));
    w.machine.fail_long.store(true, Ordering::SeqCst);
    send(&mut a, &id, "Again");
    until(&mut a, "the failure", |a| ended(a, &id, 1));
    assert!(
        matches!(
            end_of(&a, &id, 1),
            Some(TurnEnd::Failed(Failure::LoadFailed { .. }))
        ),
        "{:?}",
        end_of(&a, &id, 1)
    );
    // The line is right at once, not only after the next start.
    let said = prop(&conv(&a, &id), "wb-memory-short", "text");
    assert_eq!(
        said,
        "Started with a shorter memory, 262K, because Long memory, 1M, didn't load on this PC, so Claude keeps less of a long conversation in mind. To try 1M again, restart the app, then send your next message here."
    );
    // Retry loads the old size; no later message tries Long again.
    hub(&mut a, event(&child(&id), "t1-retry", "click", Value::Null));
    until(&mut a, "the retry", |a| ended(a, &id, 2));
    send(&mut a, &id, "More");
    until(&mut a, "the next reply", |a| ended(a, &id, 3));
    assert_eq!(
        w.machine.loads().iter().filter(|c| **c == LONG).count(),
        1,
        "{:?}",
        w.machine.runs()
    );
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// Words

#[test]
fn the_new_words_are_plain_and_name_no_machinery() {
    let mut all = vec![
        memory::LABEL.to_string(),
        memory::HEADER_LABEL.to_string(),
        memory::NOTE_WORDS.to_string(),
        memory::REFUSE_RUNNING.to_string(),
        memory::REFUSE_TOO_LONG.to_string(),
        memory::damaged_words(262_144),
        memory::gone_words(MODEL, 262_144),
        memory::label(MODEL, 2),
        LIST_CHANGED.to_string(),
    ];
    for to in [Memory::Everyday, Memory::Long] {
        for summarize in [false, true] {
            all.push(memory::next_words(to, 262_144, LONG, summarize));
        }
    }
    for cause in [
        hideout_workbench::route_local::Cause::Memory,
        hideout_workbench::route_local::Cause::Loaded,
        hideout_workbench::route_local::Cause::Busy,
        hideout_workbench::route_local::Cause::LongFailed,
    ] {
        all.push(hideout_workbench::route_local::ladder::short_words(
            &hideout_workbench::route_local::Short {
                asked: LONG,
                got: 262_144,
                cause,
            },
        ));
    }
    for text in all {
        let l = text.to_lowercase();
        for banned in [
            "lm studio",
            "vram",
            "token",
            "recall",
            "sdk",
            "acp",
            "thicket",
            "on-call",
            "module",
            "plugin",
            "hash",
            "provider",
            "runner",
            "vendor",
            "mcp",
            "error",
            "failed",
        ] {
            assert!(!l.contains(banned), "{banned:?} in {text:?}");
        }
        // The GPU lock, the model server and the tool never appear.
        assert!(!l.contains("lms") && !l.contains("lock"), "{text:?}");
    }
}
