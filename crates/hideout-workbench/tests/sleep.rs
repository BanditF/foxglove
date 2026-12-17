//! SD3 through the app: the sleep setting and the wake words. Window-free and mock-only: the
//! fake ACP agent, a recorded machine standing in for the model server and its `lms` tool, a
//! hand-set clock, isolated stores in scratch folders next to the test binary. No GPU, no LM
//! Studio, no window.
//!
//! What must hold:
//! - The setting is one choice under Test with the data default (or the file's value, or a
//!   value written by hand in its place), a line when the stored value couldn't be used, and a
//!   note; a pick is saved through `settings::save` with every other key kept, and applies at
//!   once: the timer counts again from the pick on the hand clock, with no restart.
//! - The Engines value says asleep, waking or awake only when Claude is ready and neither
//!   Gaming mode nor the reservation holds it.
//! - A first Send during a wake and a Send during a spindown say "Waking Claude on this PC…",
//!   never "The first load can take"; one deadline at 30 seconds changes the words once, adds no
//!   other wakeup, and goes with Ready, a failure or Gaming mode.
//! - A panic in the model check before a Send, and the ordinary start's thread failure, say what
//!   happened, that nothing was lost and what to do; the log carries the cause on one line.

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
    let path = w.root.join("sc.json");
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    let parent: BTreeMap<String, OsString> = ["SYSTEMROOT", "PATH"]
        .into_iter()
        .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v)))
        .collect();
    let route = Arc::new(Mutex::new(LocalRoute::new(LocalSpec::shipped())));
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

/// The timer runs out and the spindown unloads the model; the engine lives on.
fn spin_down(w: &World, a: &mut Service, idle: u64) {
    pass(w, a, idle);
    assert!(w.machine.wait_for("unload", 1), "{:?}", w.machine.runs());
    assert!(w.machine.ours().is_empty());
}

use hideout_workbench::live::panic_message;
use hideout_workbench::long::{save_locked_words, STALE};
use hideout_workbench::page::{failure_words, status};
use hideout_workbench::route_local::warm::words as wake;
use hideout_workbench::route_local::Readiness;
use hideout_workbench::sleep;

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

fn prop(a: &Service, id: &str, prop: &str) -> Value {
    find_node(&a.page_tree(), id).map_or(Value::Null, |n| n["props"][prop].clone())
}

/// The ids under the Engines section, in order.
fn engines_ids(a: &Service) -> Vec<String> {
    find_node(&a.page_tree(), "wb-engines").unwrap()["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect()
}

/// The Engines value, as the page says it.
fn engines_value(a: &Service) -> String {
    prop(a, "wb-engine-local", "value")
        .as_str()
        .unwrap()
        .to_string()
}

/// The local status line on the Workbench page, if any.
fn local_line(a: &Service) -> Option<String> {
    find_node(&a.page_tree(), "wb-local").map(|n| n["props"]["value"].as_str().unwrap().into())
}

fn page_event(a: &mut Service, node: &str, value: Value) -> Value {
    let out = hub(
        a,
        call(
            "ui.event",
            json!({"panel": PANEL, "node": node, "kind": "change", "value": value}),
        ),
    );
    answer(&out).clone()
}

fn pick(a: &mut Service, said: &str) -> Value {
    page_event(a, sleep::CHOICE, json!(said))
}

fn settings_file(w: &World) -> PathBuf {
    w.data.join("workbench.toml")
}

fn write_settings(w: &World, text: &str) {
    std::fs::write(settings_file(w), text).unwrap();
}

fn toml_of(w: &World) -> toml::Table {
    toml::from_str(&std::fs::read_to_string(settings_file(w)).unwrap()).unwrap()
}

/// Every load waits at the gate until it is dropped (or sent to): a wake that takes as long as
/// the test wants.
fn hold_loads(w: &World) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    let rx = Mutex::new(rx);
    *w.machine.in_load.lock().unwrap() = Some(Box::new(move || {
        let _ = rx.lock().unwrap().recv_timeout(WAIT);
    }));
    tx
}

fn conv_words(a: &Service, id: &str) -> String {
    status(a.conversation(id).unwrap()).0
}

/// The app with the model ready and Engines checked: a first reply done.
fn ready_app(name: &str) -> (World, Service, Warm, String) {
    let w = world(name);
    let (mut a, warm, id) = first_reply(&w, &quick());
    a.on_input(Input::Tested(Readiness::Ready));
    (w, a, warm, id)
}

// ---------------------------------------------------------------------------------------------
// The setting

#[test]
fn the_rows_sit_under_test_with_the_data_default_and_no_default_tag() {
    let w = world("rows");
    let (a, warm) = app(&w, &quick());
    let ids = engines_ids(&a);
    let at = |id: &str| {
        ids.iter()
            .position(|i| i == id)
            .unwrap_or_else(|| panic!("{ids:?}"))
    };
    assert!(at("wb-engine-buttons") < at(sleep::CHOICE), "{ids:?}");
    assert!(at(sleep::CHOICE) < at(sleep::NOTE), "{ids:?}");
    assert!(!ids.contains(&sleep::DAMAGED.to_string()), "{ids:?}");
    let tree = a.page_tree();
    let c = find_node(&tree, sleep::CHOICE).unwrap();
    assert_eq!(c["type"], "choice");
    assert_eq!(
        c["props"]["label"],
        "Claude on this PC sleeps when unused for"
    );
    assert_eq!(c["props"]["value"], "2 minutes");
    assert_eq!(
        c["props"]["options"],
        json!([
            "30 seconds",
            "1 minute",
            "2 minutes",
            "5 minutes",
            "10 minutes",
            "30 minutes",
            "1 hour"
        ])
    );
    assert_eq!(
        prop(&a, sleep::NOTE, "text"),
        "Claude on this PC sleeps when you aren't using it, so games and other apps get the \
         graphics card. It wakes when you open the Workbench or a conversation, or send a \
         message, and the first reply waits for it. A shorter time frees the graphics card \
         sooner; a longer one means fewer waits."
    );
    assert_eq!(warm.idle_s(), 120, "the data's");
    // The file isn't made by looking.
    assert!(!settings_file(&w).exists());
}

#[test]
fn a_hand_set_value_is_shown_in_its_place_and_counts_at_the_next_draw() {
    let w = world("hand");
    write_settings(&w, "local_sleep_after_s = 45\n");
    let (mut a, warm) = app(&w, &quick());
    // Seen at the app's start (no restart is needed for a pick, a start is the file's moment).
    assert_eq!(warm.idle_s(), 45);
    assert_eq!(prop(&a, sleep::CHOICE, "value"), "45 seconds");
    let options = prop(&a, sleep::CHOICE, "options");
    assert_eq!(options[1], "45 seconds", "in its place: {options}");
    assert_eq!(options.as_array().unwrap().len(), 8);
    // A hand edit while the app runs is seen at the next draw of the page.
    write_settings(&w, "local_sleep_after_s = 90\n");
    assert_eq!(prop(&a, sleep::CHOICE, "value"), "1 minute 30 seconds");
    assert_eq!(warm.idle_s(), 90);
    write_settings(&w, "local_sleep_after_s = 900\n");
    assert_eq!(prop(&a, sleep::CHOICE, "value"), "15 minutes");
    // The key removed: the data's again.
    write_settings(&w, "project_search = true\n");
    assert_eq!(prop(&a, sleep::CHOICE, "value"), "2 minutes");
    assert_eq!(warm.idle_s(), 120);
    a.shutdown();
}

#[test]
fn a_value_that_cannot_be_used_shows_the_default_says_so_and_times_at_the_default() {
    for (name, text) in [
        ("string", "local_sleep_after_s = \"ten\"\n"),
        ("five", "local_sleep_after_s = 5\n"),
        ("big", "local_sleep_after_s = 4000\n"),
        ("fraction", "local_sleep_after_s = 30.5\n"),
        ("negative", "local_sleep_after_s = -30\n"),
        ("broken", "engine_install = [\n"),
    ] {
        let w = world(&format!("damaged-{name}"));
        write_settings(&w, text);
        let (mut a, warm) = app(&w, &quick());
        assert_eq!(prop(&a, sleep::CHOICE, "value"), "2 minutes", "{name}");
        assert_eq!(
            prop(&a, sleep::DAMAGED, "text"),
            "The saved sleep time couldn't be used, so Claude on this PC sleeps when unused for \
             2 minutes. Pick a time above to save it again.",
            "{name}"
        );
        assert_eq!(prop(&a, sleep::DAMAGED, "tone"), "attention");
        assert_eq!(prop(&a, sleep::CHOICE, "repick"), true, "{name}");
        assert_eq!(warm.idle_s(), 120, "{name}: the timer is at the default");
        // The line sits between the choice and the note.
        let ids = engines_ids(&a);
        let at = |id: &str| ids.iter().position(|i| i == id).unwrap();
        assert!(at(sleep::CHOICE) < at(sleep::DAMAGED) && at(sleep::DAMAGED) < at(sleep::NOTE));
        // A pick rewrites the key and the line goes.
        let r = pick(&mut a, "5 minutes");
        assert!(r.get("error").is_none(), "{name}: {r}");
        assert_eq!(prop(&a, sleep::DAMAGED, "text"), Value::Null, "{name}");
        assert_eq!(prop(&a, sleep::CHOICE, "value"), "5 minutes");
        assert_eq!(toml_of(&w)[sleep::KEY].as_integer(), Some(300), "{name}");
        a.shutdown();
    }
}

#[test]
fn the_shown_time_can_be_picked_to_save_it_only_while_the_saved_one_is_damaged() {
    let w = world("repick");
    write_settings(&w, "local_sleep_after_s = \"ten\"\n");
    let (mut a, _) = app(&w, &quick());
    assert_eq!(prop(&a, sleep::CHOICE, "repick"), true);
    // The shown time itself: it is saved, the line goes and so does the prop.
    let r = pick(&mut a, "2 minutes");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(prop(&a, sleep::DAMAGED, "text"), Value::Null);
    assert_eq!(toml_of(&w)[sleep::KEY].as_integer(), Some(120));
    assert_eq!(prop(&a, sleep::CHOICE, "repick"), Value::Null);
    a.shutdown();
    // Nothing saved and a good value: never set.
    for (name, text) in [("unset", ""), ("good", "local_sleep_after_s = 600\n")] {
        let w = world(&format!("repick-{name}"));
        write_settings(&w, text);
        let (a, _) = app(&w, &quick());
        assert_eq!(prop(&a, sleep::CHOICE, "repick"), Value::Null, "{name}");
    }
}

#[test]
fn the_longer_conversations_line_does_not_count_this_key() {
    let w = world("not-counted");
    write_settings(&w, "local_sleep_after_s = \"ten\"\n");
    let (a, _) = app(&w, &quick());
    assert!(
        find_node(&a.page_tree(), "wb-lc-damaged").is_none(),
        "its \"Change one here\" would point at the wrong section"
    );
}

#[test]
fn a_pick_is_saved_with_every_other_key_kept_and_the_data_default_is_a_pick_too() {
    let w = world("save");
    write_settings(
        &w,
        "project_search = false\nsearch_max_files = 20000\n[context.claude-agent]\nauto_compact = false\n",
    );
    let (mut a, _) = app(&w, &quick());
    let r = pick(&mut a, "2 minutes");
    assert!(r.get("error").is_none(), "{r}");
    let t = toml_of(&w);
    assert_eq!(t[sleep::KEY].as_integer(), Some(120));
    assert_eq!(t["project_search"].as_bool(), Some(false));
    assert_eq!(t["search_max_files"].as_integer(), Some(20_000));
    assert_eq!(
        t["context"]["claude-agent"]["auto_compact"].as_bool(),
        Some(false)
    );
    assert!(w.data.join("workbench.toml.bak").is_file());
    // The current default is an option and picking it saves it: it keeps it when the data's
    // default moves later.
    let r = pick(&mut a, "2 minutes");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(toml_of(&w)[sleep::KEY].as_integer(), Some(120));
    assert_eq!(prop(&a, sleep::CHOICE, "value"), "2 minutes");
    a.shutdown();
}

#[test]
fn a_press_is_understood_only_as_a_value_the_page_shows() {
    let w = world("stale");
    let (mut a, warm) = app(&w, &quick());
    for said in [json!("45 seconds"), json!("soon"), json!(30), json!(null)] {
        let r = page_event(&mut a, sleep::CHOICE, said.clone());
        assert_eq!(r["error"]["data"]["reason"], STALE, "{said}: {r}");
    }
    assert!(!settings_file(&w).exists(), "nothing was saved");
    assert_eq!(warm.idle_s(), 120);
    // A hand value is one of the shown options, so it is understood.
    write_settings(&w, "local_sleep_after_s = 45\n");
    let _ = a.page_tree();
    let r = pick(&mut a, "45 seconds");
    assert!(r.get("error").is_none(), "{r}");
    // The page no longer shows it after another edit: stale.
    write_settings(&w, "local_sleep_after_s = 120\n");
    let r = pick(&mut a, "45 seconds");
    assert_eq!(r["error"]["data"]["reason"], STALE, "{r}");
    assert_eq!(toml_of(&w)[sleep::KEY].as_integer(), Some(120));
    a.shutdown();
}

#[test]
fn a_read_only_file_refuses_with_the_locked_words_and_the_box_is_put_back() {
    let w = world("locked");
    write_settings(&w, "local_sleep_after_s = 120\n");
    let (mut a, warm) = app(&w, &quick());
    let file = settings_file(&w);
    let before = std::fs::read_to_string(&file).unwrap();
    let writable = std::fs::metadata(&file).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(&file, locked).unwrap();
    let r = pick(&mut a, "30 seconds");
    std::fs::set_permissions(&file, writable).unwrap();
    assert_eq!(
        r["error"]["data"]["reason"].as_str(),
        Some(save_locked_words(&file).as_str()),
        "{r}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    assert_eq!(
        prop(&a, sleep::CHOICE, "value"),
        "2 minutes",
        "as the file says"
    );
    assert_eq!(warm.idle_s(), 120, "the timer is as it was");
    a.shutdown();
}

#[test]
fn a_pick_counts_again_from_the_pick_with_no_restart() {
    let (w, mut a, warm, id) = ready_app("rearm");
    // 29 seconds into the 2 minutes, the user picks 30 seconds: counted from the pick.
    pass(&w, &mut a, 29);
    let r = pick(&mut a, "30 seconds");
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(warm.idle_s(), 30);
    pass(&w, &mut a, 29);
    assert!(w.machine.of("unload").is_empty(), "no unload at 29 seconds");
    pass(&w, &mut a, 2);
    assert!(w.machine.wait_for("unload", 1), "unloaded at 31 seconds");
    assert!(w.machine.ours().is_empty());
    // Raised: the next idle time is the new one.
    send_again(&mut a, &id);
    let r = pick(&mut a, "1 hour");
    assert!(r.get("error").is_none(), "{r}");
    pass(&w, &mut a, 3599);
    assert_eq!(w.machine.of("unload").len(), 1);
    pass(&w, &mut a, 2);
    assert!(w.machine.wait_for("unload", 2));
    a.shutdown();
}

/// A second message in `id`'s conversation, loading the model again.
fn send_again(a: &mut Service, id: &str) {
    send(a, id, "Again");
    let n = a.conversation(id).unwrap().thread.turns.len() - 1;
    until(a, "the reply", |a| ended(a, id, n));
}

#[test]
fn a_hand_edit_is_counted_from_the_next_draw() {
    let (w, mut a, warm, _) = ready_app("hand-timer");
    write_settings(&w, "local_sleep_after_s = 60\n");
    let _ = a.page_tree();
    assert_eq!(warm.idle_s(), 60);
    pass(&w, &mut a, 59);
    assert!(w.machine.of("unload").is_empty());
    pass(&w, &mut a, 2);
    assert!(w.machine.wait_for("unload", 1));
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// The Engines value

#[test]
fn the_engines_value_says_asleep_waking_or_awake_and_gaming_or_the_reservation_wins() {
    let (w, mut a, warm, _) = ready_app("states");
    assert_eq!(engines_value(&a), "Ready, awake");
    assert_eq!(prop(&a, "wb-engine-local", "tone"), "ok");
    spin_down(&w, &mut a, 600);
    assert_eq!(engines_value(&a), "Ready, asleep");
    assert_eq!(local_line(&a), None, "no wb-local line while asleep");
    // Gaming mode wins, and the choice is still drawn.
    gaming(&mut a, true);
    assert_eq!(engines_value(&a), "Paused");
    assert!(engines_ids(&a).contains(&sleep::CHOICE.to_string()));
    gaming(&mut a, false);
    // The reservation wins too.
    a.set_reserved(true);
    assert_eq!(engines_value(&a), "Ready after the game.");
    a.set_reserved(false);
    // A problem line stands as today, and no sleep word is added to it.
    a.on_input(Input::Tested(Readiness::NotChecked));
    assert_eq!(engines_value(&a), "Not checked yet. Press Test.");
    a.on_input(Input::Tested(Readiness::Ready));
    // Leaving Gaming mode may start a warm-up on its own thread (when a page is in sight). Once
    // it settles the value is exact for what the warm-up is: awake when loaded, asleep when not.
    until(&mut a, "the warm-up settles", |_| {
        warm.warmth() != Warmth::Starting
    });
    let settled = if matches!(warm.warmth(), Warmth::Ready { .. }) {
        "Ready, awake"
    } else {
        "Ready, asleep"
    };
    assert_eq!(engines_value(&a), settled);
    drop(warm);
    a.shutdown();
}

#[test]
fn waking_shows_on_the_engines_value_and_the_status_line_and_the_long_words_come_once_at_30_s() {
    let w = world("waking");
    let gate = hold_loads(&w);
    let (mut a, warm) = app(&w, &quick());
    a.on_input(Input::Tested(Readiness::Ready));
    assert_eq!(engines_value(&a), "Ready, asleep");
    assert!(warm.deadline().is_none(), "no wakeup while asleep");
    visible(&mut a);
    assert!(w.machine.wait_for("load", 1));
    assert_eq!(warm.warmth(), Warmth::Starting);
    assert_eq!(engines_value(&a), "Ready, waking…");
    assert_eq!(prop(&a, "wb-engine-local", "tone"), "active");
    assert_eq!(local_line(&a).as_deref(), Some(wake::WAKING));
    // One one-shot deadline, 30 seconds from the start of the wake; nothing else.
    let first = warm.deadline().expect("the long-wake deadline");
    pass(&w, &mut a, 29);
    assert_eq!(warm.deadline(), Some(first), "no ticking");
    assert_eq!(local_line(&a).as_deref(), Some(wake::WAKING));
    pass(&w, &mut a, 2);
    assert_eq!(local_line(&a).as_deref(), Some(wake::STILL_WAKING));
    assert_eq!(engines_value(&a), "Ready, waking…");
    assert_eq!(
        prop(&a, "wb-local", "tone"),
        "active",
        "progress, not a fault"
    );
    assert!(warm.deadline().is_none(), "once: the deadline is gone");
    pass(&w, &mut a, 600);
    assert_eq!(local_line(&a).as_deref(), Some(wake::STILL_WAKING));
    // Ready: the words and the deadline go.
    drop(gate);
    until(&mut a, "ready", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    assert_eq!(local_line(&a).as_deref(), Some(wake::ready(MODEL).as_str()));
    assert_eq!(engines_value(&a), "Ready, awake");
    assert!(!warm.long_wake());
    a.shutdown();
}

#[test]
fn a_failed_wake_clears_the_long_words_and_their_deadline() {
    let w = world("failed-wake");
    let gate = hold_loads(&w);
    let (mut a, warm) = app(&w, &quick());
    // The tool fails: the load is refused after the hold.
    visible(&mut a);
    assert!(w.machine.wait_for("load", 1));
    pass(&w, &mut a, 31);
    assert!(warm.long_wake());
    // The model server stops answering: the warm-up fails.
    *w.machine.models.lock().unwrap() = vec![];
    drop(gate);
    until(&mut a, "the end of the wake", |_| {
        warm.warmth() != Warmth::Starting
    });
    assert!(!warm.long_wake());
    assert_ne!(local_line(&a).as_deref(), Some(wake::STILL_WAKING));
    assert!(warm.deadline().is_none() || !matches!(warm.warmth(), Warmth::Starting));
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// The wake in a conversation

#[test]
fn a_first_send_during_a_wake_says_waking_then_the_long_words_and_never_a_few_minutes() {
    let w = world("send-waking");
    let gate = hold_loads(&w);
    let (mut a, warm) = app(&w, &quick());
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the wake words", |a| {
        a.conversation(&id).unwrap().preparing.as_deref() == Some(wake::WAKING)
    });
    assert_eq!(conv_words(&a, &id), wake::WAKING);
    assert!(w.machine.wait_for("load", 1));
    pass(&w, &mut a, 29);
    assert_eq!(conv_words(&a, &id), wake::WAKING);
    pass(&w, &mut a, 2);
    assert_eq!(conv_words(&a, &id), wake::STILL_WAKING_TURN);
    assert!(wake::STILL_WAKING_TURN.contains("Press Stop to cancel; your message stays here."));
    // The message is in the transcript, Stop is there, and it is never an error.
    let c = a.conversation(&id).unwrap();
    assert_eq!(c.thread.turns.len(), 1);
    assert!(c.thread.turns[0].end.is_none());
    for said in [wake::WAKING, wake::STILL_WAKING_TURN, wake::STILL_WAKING] {
        assert!(!said.contains("first load can take"), "{said}");
    }
    drop(gate);
    until(&mut a, "the reply", |a| ended(a, &id, 0));
    assert!(replied(&a, &id, 0), "{:?}", end_of(&a, &id, 0));
    assert_eq!(conv_words(&a, &id), "Ready");
    assert!(!warm.long_wake());
    a.shutdown();
}

#[test]
fn a_send_during_a_spindown_says_waking_from_the_moment_of_the_send() {
    let (w, mut a, _, id) = ready_app("send-asleep");
    spin_down(&w, &mut a, 600);
    send(&mut a, &id, "Again");
    assert_eq!(
        a.conversation(&id).unwrap().preparing.as_deref(),
        Some(wake::WAKING),
        "one line from the Send: no 'going to sleep' first"
    );
    until(&mut a, "the reply", |a| ended(a, &id, 1));
    assert!(replied(&a, &id, 1), "{:?}", end_of(&a, &id, 1));
    a.shutdown();
}

#[test]
fn a_send_while_the_model_is_there_shows_no_wake_words() {
    let (_, mut a, _, id) = ready_app("send-awake");
    send(&mut a, &id, "Again");
    assert_eq!(a.conversation(&id).unwrap().preparing, None);
    until(&mut a, "the reply", |a| ended(a, &id, 1));
    a.shutdown();
}

#[test]
fn gaming_mode_wins_over_a_wake_and_clears_its_words_and_deadline() {
    let w = world("gaming-wins");
    let gate = hold_loads(&w);
    let (mut a, warm) = app(&w, &quick());
    a.on_input(Input::Tested(Readiness::Ready));
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the wake words", |a| {
        a.conversation(&id).unwrap().preparing.as_deref() == Some(wake::WAKING)
    });
    assert!(w.machine.wait_for("load", 1));
    assert!(warm.deadline().is_some());
    gaming(&mut a, true);
    // The same redraw: no waking line anywhere, no deadline, Engines says Paused.
    assert_eq!(a.conversation(&id).unwrap().preparing, None);
    assert_eq!(local_line(&a).as_deref(), Some(wake::GAMING));
    assert_eq!(engines_value(&a), "Paused");
    assert!(warm.deadline().is_none());
    assert!(!warm.long_wake());
    pass(&w, &mut a, 31);
    assert!(!warm.long_wake(), "the deadline is gone with it");
    assert_eq!(a.conversation(&id).unwrap().preparing, None);
    // The load ends: the turn ends with the existing words and Retry.
    drop(gate);
    until(&mut a, "the refusal", |a| ended(a, &id, 0));
    assert_eq!(end_of(&a, &id, 0), Some(TurnEnd::Failed(Failure::Gaming)));
    assert_eq!(conv_words(&a, &id), "Not running");
    assert_eq!(
        failure_words(&Failure::Gaming, "Claude"),
        "Paused while you're gaming. Turn off Gaming mode in the tray menu, then press Retry."
    );
    a.shutdown();
}

#[test]
fn a_new_conversations_page_says_waking_too() {
    let w = world("new-page");
    let gate = hold_loads(&w);
    let (mut a, warm) = app(&w, &quick());
    visible(&mut a);
    assert!(w.machine.wait_for("load", 1));
    let out = hub(
        &mut a,
        call("ui.child.open", json!({"panel": PANEL, "new": true})),
    );
    let id = answer(&out)["result"]["child"]
        .as_str()
        .unwrap()
        .to_string();
    let tree = a.draft_tree(None);
    assert_eq!(
        find_node(&tree, "wb-local").unwrap()["props"]["value"],
        wake::WAKING
    );
    drop(id);
    drop(gate);
    until(&mut a, "ready", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    assert_eq!(
        find_node(&a.draft_tree(None), "wb-local").unwrap()["props"]["value"],
        "Claude on this PC is awake."
    );
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// The reload check and the ordinary start

#[test]
fn the_ready_check_and_the_start_say_what_happened_and_that_nothing_was_lost() {
    assert_eq!(
        failure_words(&Failure::ReadyCheck, "Claude"),
        "The app hit a problem while getting Claude on this PC ready, so your message wasn't \
         sent. Nothing was lost. Press Retry. If it happens again, open Engines and press Test."
    );
    assert_eq!(
        failure_words(&Failure::StartProblem, "Claude"),
        "The app hit a problem while starting Claude, so your message wasn't sent. Nothing was \
         lost. Press Retry."
    );
}

#[test]
fn a_panic_in_the_model_check_ends_the_turn_with_the_new_words_and_retry_works() {
    let (w, mut a, warm, id) = ready_app("panic-words");
    spin_down(&w, &mut a, 600);
    w.machine.panic_on_list.store(true, Ordering::SeqCst);
    send(&mut a, &id, "Again");
    until(&mut a, "the refusal", |a| ended(a, &id, 1));
    assert_eq!(
        end_of(&a, &id, 1),
        Some(TurnEnd::Failed(Failure::ReadyCheck))
    );
    // The engine's earlier turn is intact and the wake is over.
    assert!(replied(&a, &id, 0));
    assert!(a.is_live(&id), "the engine stays");
    assert!(!warm.long_wake());
    assert_ne!(engines_value(&a), "Ready, waking…");
    retry(&mut a, &id, 1);
    until(&mut a, "the reply", |a| ended(a, &id, 2));
    assert!(replied(&a, &id, 2), "{:?}", end_of(&a, &id, 2));
    a.shutdown();
}

#[test]
fn the_panic_line_for_the_log_is_one_short_line_with_the_message_only() {
    let line = |p: Box<dyn std::any::Any + Send>| panic_message(&*p);
    assert_eq!(line(Box::new("a &str")), "a &str");
    assert_eq!(line(Box::new(String::from("a String"))), "a String");
    assert_eq!(line(Box::new(7_u32)), "(no message)");
    assert_eq!(line(Box::new("")), "(no message)");
    assert_eq!(
        line(Box::new("one\r\ntwo\nthree\tfour")),
        "one  two three four"
    );
    // Unicode line and paragraph separators and bidirectional controls can't forge a log line.
    assert_eq!(
        line(Box::new("a\u{2028}b\u{2029}c\u{202E}d\u{2066}e\u{2069}f")),
        "a b c d e f"
    );
    let long = line(Box::new("x".repeat(1024)));
    assert_eq!(long.chars().count(), 300);
    assert!(!long.contains('\n'));
}

// ---------------------------------------------------------------------------------------------
// Words

#[test]
fn the_new_words_say_app_and_claude_and_never_an_internal_word() {
    let mut said: Vec<String> = vec![
        wake::WAKING.into(),
        wake::STILL_WAKING.into(),
        wake::STILL_WAKING_TURN.into(),
        wake::READY.into(),
        wake::ready(MODEL),
        sleep::label("Claude"),
        sleep::note_words("Claude"),
        failure_words(&Failure::ReadyCheck, "Claude"),
        failure_words(&Failure::StartProblem, "Claude"),
        hideout_workbench::engines::READY_ASLEEP.into(),
        hideout_workbench::engines::READY_WAKING.into(),
        hideout_workbench::engines::READY_AWAKE.into(),
        hideout_workbench::route_local::step_words(
            &hideout_workbench::route_local::Step::Loading {
                model: MODEL.into(),
            },
        ),
    ];
    for s in [10, 30, 45, 60, 90, 600, 900, 3599, 3600] {
        said.push(sleep::words(s));
        said.push(sleep::damaged_words("Claude", s));
    }
    for text in &said {
        let lower = text.to_lowercase();
        for banned in [
            "module",
            "plugin",
            "hash",
            "grant",
            "provider",
            "runner",
            "vendor",
            "thicket",
            "lm studio",
            "vram",
            "sdk",
            "acp",
            "token",
            "thread",
            "panic",
            "daemon",
            "model server",
        ] {
            assert!(!lower.contains(banned), "{text:?} says {banned}");
        }
        assert!(!text.contains("first load can take"), "{text}");
    }
    // Every refusal says what to do next.
    for refusal in [
        failure_words(&Failure::ReadyCheck, "Claude"),
        failure_words(&Failure::StartProblem, "Claude"),
        sleep::damaged_words("Claude", 120),
    ] {
        assert!(
            refusal.contains("Press Retry") || refusal.contains("Pick a time"),
            "{refusal}"
        );
    }
}

/// A file the OS won't let anyone else read (another program has it open): the sharing
/// violation a scan or a backup causes.
#[cfg(windows)]
fn held_open(path: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn a_file_locked_for_a_moment_is_retried_and_never_read_as_damaged() {
    let dir = scratch("locked-file");
    let file = dir.join("workbench.toml");
    std::fs::write(&file, "local_sleep_after_s = 120\n").unwrap();
    // Locked throughout: the time in effect stays, nothing says damaged.
    let lock = held_open(&file);
    let got = sleep::Setting::read_keeping(&dir, 600, 300);
    assert_eq!((got.seconds, got.damaged), (300, false));
    // Let go during the retries: the file's own value is read.
    let later = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        drop(lock);
    });
    let got = sleep::Setting::read_keeping(&dir, 600, 300);
    later.join().unwrap();
    assert_eq!((got.seconds, got.damaged), (120, false));
    // A file that is really broken is still damaged.
    std::fs::write(&file, "local_sleep_after_s = [").unwrap();
    let got = sleep::Setting::read_keeping(&dir, 600, 300);
    assert_eq!((got.seconds, got.damaged), (600, true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_shipped_sleep_time_is_two_minutes_and_thirty_seconds_stays_a_choice() {
    // SD7: the data says 120 and the code's fallback says the same.
    let spec = hideout_workbench::route_local::LocalSpec::shipped();
    assert_eq!(spec.idle_s, 120);
    assert_eq!(hideout_workbench::route_local::IDLE_DEFAULT_S, 120);
    assert!(sleep::OFFERED.contains(&30), "30 seconds is a choice");
    assert!(sleep::OFFERED.contains(&spec.idle_s), "so is the default");
    assert_eq!(sleep::words(spec.idle_s), "2 minutes");
    // On the page: the default is the one shown with nothing saved, and 30 seconds is offered.
    let w = world("sd7-default");
    let (a, warm) = app(&w, &quick());
    assert_eq!(warm.idle_s(), 120);
    assert_eq!(prop(&a, sleep::CHOICE, "value"), "2 minutes");
    let options = prop(&a, sleep::CHOICE, "options");
    assert!(
        options.as_array().unwrap().contains(&json!("30 seconds")),
        "{options}"
    );
}
