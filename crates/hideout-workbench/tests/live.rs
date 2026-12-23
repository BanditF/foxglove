//! Live conversations (A3 S3) driven whole through the app, window-free and mock-only: the fake
//! ACP agent (`hideout-fake-acp`, built by hideout-acp, a pinned copy in a scratch install
//! folder, hidden in its own job), a recorded machine for the local route (no server, no tool,
//! no GPU), the engine probe's (A0) real turns, isolated stores in scratch folders next to the
//! test binary (never %TEMP%).
//!
//! What must hold:
//! - Send writes the message, then starts the engine off the page's thread; the session is in
//!   the index and the transcript (`opened`) before the first update; every event the engine
//!   sends is a transcript line, in order; the row says Working, then nothing.
//! - A card waits with its buttons and says "Waits for you" on the row; the answer is on the
//!   disk before the engine hears it; Allow goes on, Deny goes on, Stop answers no.
//! - Stop while working ends the reply; the page has no Stop after it.
//! - A key in Hideout's own environment never reaches the engine, the page or the transcript.
//! - After a restart a conversation reads from its transcript as it was drawn live (the A0
//!   turns too); a reply that was running ends once as "Hideout closed during this reply", with
//!   its card answered no; Send resumes, else loads (without its replay twice), else says to
//!   start a new conversation, with no Retry.
//! - Past the live limit a message waits for room and says so; it starts when room is made.
//! - The Mode chip sets the mode, writes it, and keeps it in the index.
//! - The gaming reservation closes idle engines and unloads only what the route loaded.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use foxglove_plugin::hideout::Session;
use hideout_acp::engine::FilePin;
use hideout_acp::model::{EngineFilesWhy, Failure, Item, TurnEnd, INTERRUPTED};
use hideout_acp::scenario::{from_transcript, RpcError, Scenario, Step};
use hideout_acp::{EngineSpec, Lifecycle, Limits};
use std::io::Write;

use hideout_workbench::conversation::Phase;
use hideout_workbench::live::{self, Input, Setup, StartJob};
use hideout_workbench::page::{closed_before_answer, INTERRUPTED_WORDS};
use hideout_workbench::route_local::{Held, LocalRoute, LocalSpec, Machine, Ran};
use hideout_workbench::search::{Search, SearchSettings, SearchSetup};
use hideout_workbench::service::{self, Engine, Service, PANEL};
use hideout_workbench::store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(30);
const MODEL: &str = "qwen/qwen4-35b-a3b";
const FAKE: &str = "hideout-fake-acp.exe";
const CANARY: &str = "sk-ant-canary-0451";
const A0_S1: &str = include_str!("../../hideout-acp/tests/a0/acp-s1.jsonl");

// ---------------------------------------------------------------------------------------------
// The machine the local route acts on: one server with the route's model, a tool that loads and
// unloads, and no GPU lock held. Thread-safe: the app calls it from its own threads.

struct Fake {
    models: Mutex<Vec<Value>>,
    runs: Mutex<Vec<Vec<String>>>,
    ran: Condvar,
    /// The context the server reports for a model loaded here (what the load asked for is 262144).
    loaded_context: std::sync::atomic::AtomicU64,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            models: Mutex::new(vec![json!({"key": MODEL, "size_bytes": 21u64 << 30,
                                          "loaded_instances": []})]),
            runs: Mutex::new(vec![]),
            ran: Condvar::new(),
            loaded_context: std::sync::atomic::AtomicU64::new(262_144),
        }
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }

    /// Waits (bounded) until a run starting with `verb` was made.
    fn wait_for(&self, verb: &str) -> bool {
        let runs = self.runs.lock().unwrap();
        let (runs, _) = self
            .ran
            .wait_timeout_while(runs, WAIT, |r| {
                !r.iter()
                    .any(|x| x.first().map(String::as_str) == Some(verb))
            })
            .unwrap();
        runs.iter()
            .any(|x| x.first().map(String::as_str) == Some(verb))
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
        let mut models = self.models.lock().unwrap();
        match args.first().map(String::as_str) {
            Some("load") => {
                let at = args.iter().position(|a| a == "--identifier").unwrap();
                for m in models.iter_mut() {
                    if m["key"] == args[1].as_str() {
                        m["loaded_instances"] = json!([{"id": args[at + 1],
                            "config": {"context_length":
                            self.loaded_context.load(std::sync::atomic::Ordering::SeqCst)}}]);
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
        Ran::Exited(0)
    }
    fn free_vram_mib(&self) -> Option<u64> {
        Some(30_000)
    }
    fn reserved_file(&self) -> bool {
        false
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
}

/// A scratch folder next to the test binary, inside the target folder (never %TEMP%).
fn scratch(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().join(format!(
        "hideout-workbench-live-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The fake agent hideout-acp builds (`cargo test --workspace` builds it before the tests).
fn fake_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let debug = exe.parent().unwrap().parent().unwrap();
    let fake = debug.join(FAKE);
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

/// The A0 session (modes and config options as the real engine sent them), with `sc`'s turns.
fn a0_session() -> Value {
    from_transcript(A0_S1)[0].session.clone()
}

fn scenario(turns: Vec<Vec<Step>>) -> Scenario {
    Scenario {
        session: a0_session(),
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

fn edit_card(path: &Path) -> Step {
    Step::Permission(json!({
    "toolCall": {"toolCallId": "t-write", "title": "Write hello.txt", "kind": "edit",
        "content": [{"type": "diff", "path": path.display().to_string(), "oldText": null,
                     "newText": "hello\n"}]},
    "options": [
        {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "a2", "name": "Always allow edits in this folder", "kind": "allow_always"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"},
        {"optionId": "r2", "name": "Never allow", "kind": "reject_always"}
    ]}))
}

/// The app on `w`'s store, its engine the fake agent playing `sc`.
fn app(w: &World, name: &str, sc: &Scenario, lifecycle: Option<Lifecycle>) -> Service {
    app_with(w, name, sc, lifecycle, |_| {})
}

/// The app's setup for the fake agent and `sc`'s scenario.
fn setup_for(w: &World, name: &str, sc: &Scenario) -> Setup {
    let path = w.root.join(format!("{name}.json"));
    std::fs::write(&path, serde_json::to_string(sc).unwrap()).unwrap();
    // The parent's own variables: what Windows needs to run a program, and a key the engine
    // must never get.
    let parent: BTreeMap<String, OsString> = [("ANTHROPIC_API_KEY", OsString::from(CANARY))]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .chain(
            ["SYSTEMROOT", "PATH"]
                .into_iter()
                .filter_map(|n| std::env::var_os(n).map(|v| (n.to_string(), v))),
        )
        .collect();
    let route = LocalSpec::shipped();
    Setup {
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
        route: Arc::new(Mutex::new(LocalRoute::new(route))),
        machine: w.machine.clone(),
        settings: Some(w.data.join("workbench.toml")),
        search: None,
    }
}

/// [`app`], with `tweak` applied to its setup.
fn app_with(
    w: &World,
    name: &str,
    sc: &Scenario,
    lifecycle: Option<Lifecycle>,
    tweak: impl FnOnce(&mut Setup),
) -> Service {
    let mut setup = setup_for(w, name, sc);
    tweak(&mut setup);
    let mut a = Service::live(
        Store::open(&w.data).0,
        Engine::claude_local(MODEL),
        "i1",
        setup,
    );
    if let Some(l) = lifecycle {
        a.set_lifecycle(l);
    }
    a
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

/// One hub call or notification, then what the app sent after it.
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

/// The answer to the one call in `out`.
fn answer(out: &[Value]) -> &Value {
    out.iter().find(|m| m["id"] == 7).expect("an answer")
}

/// A new conversation in `w.den`, `text` sent: its id.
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

/// Runs the app's loop (the starts' and engines' inputs) until `done`, bounded.
fn until(app: &mut Service, what: &str, mut done: impl FnMut(&Service) -> bool) {
    let end = Instant::now() + WAIT;
    while !done(app) {
        let left = end.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {what}");
        app.pump(left);
    }
}

fn phase(app: &Service, id: &str) -> Option<Phase> {
    app.conversation(id).map(|c| c.phase)
}

fn turn_ended(app: &Service, id: &str, n: usize) -> bool {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .is_some_and(|t| t.end.is_some())
}

fn waiting(app: &Service, id: &str) -> bool {
    app.conversation(id).is_some_and(|c| c.thread.waiting() > 0)
}

fn reply(app: &Service, id: &str, n: usize) -> String {
    app.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .map(|t| {
            t.items
                .iter()
                .filter_map(|i| match i {
                    Item::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The row's mark words in the list ("Working", "Waits for you"), if any.
fn mark(app: &Service, id: &str) -> Option<String> {
    app.children()
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .find(|r| r.id == id)
        .and_then(|r| r.said.clone())
}

fn lines(app: &Service, id: &str) -> Vec<Value> {
    app.store().read_transcript(id).unwrap()
}

fn kinds(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|l| l["kind"].as_str().unwrap_or_default().to_string())
        .collect()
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

fn status(app: &Service, id: &str) -> String {
    find(&tree(app, id), "wb-state").unwrap()["props"]["value"]
        .as_str()
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------------------------------------

#[test]
fn a_send_starts_the_engine_and_every_event_is_written_in_order() {
    let w = world("send");
    let sc = scenario(vec![vec![
        chunk("Hello "),
        chunk("from the den."),
        Step::EchoKeys,
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Say hello");
    // Sent: the row says Working while the engine starts; Stop is there from the start.
    assert_eq!(mark(&a, &id).as_deref(), Some(service::words::WORKING));
    assert!(find(&tree(&a, &id), "wb-stop").is_some());
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert_eq!(phase(&a, &id), Some(Phase::Ready));
    assert_eq!(mark(&a, &id), None);
    let text = reply(&a, &id, 0);
    assert!(text.starts_with("Hello from the den."), "{text:?}");
    assert!(
        !text.contains(CANARY),
        "the parent's key reached the engine"
    );

    // The session is in the index, and the transcript says it before the first update.
    let session = a.store().get(&id).unwrap().session.clone().unwrap();
    let l = lines(&a, &id);
    let k = kinds(&l);
    assert_eq!(k[0], "prompt");
    assert_eq!(k[1], "opened");
    assert_eq!(l[1]["session"], session.as_str());
    assert_eq!(l[1]["how"], "new");
    assert_eq!(k.last().unwrap(), "turn_end");
    assert!(k[2..k.len() - 1].iter().all(|k| k == "update"), "{k:?}");
    let all = l.iter().map(Value::to_string).collect::<String>();
    assert!(!all.contains(CANARY), "the key reached the transcript");
    // A working setup adds nothing to the hub's log.
    assert_eq!(hub_logs(&mut a), Vec::<String>::new());
    // The route's model was loaded for it; the Stop is gone.
    assert!(w.machine.runs().iter().any(|r| r[0] == "load"));
    assert!(find(&tree(&a, &id), "wb-stop").is_none());
    a.shutdown();
    assert!(w.machine.wait_for("unload"), "quit unloads what was loaded");
}

#[test]
fn a_card_waits_its_answer_is_written_first_and_allow_or_deny_go_on() {
    let w = world("card");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![vec![
        edit_card(&file),
        Step::WriteFile {
            path: "hello.txt".into(),
            text: "hello\n".into(),
        },
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Create hello.txt");
    until(&mut a, "the card", |a| waiting(a, &id));
    // The card waits with its buttons; the row and the status say so; nothing is written yet.
    assert_eq!(
        mark(&a, &id).as_deref(),
        Some("Waits for you: change hello.txt")
    );
    let t = tree(&a, &id);
    // (#2117) The card says where the change goes, before Allow.
    assert_eq!(
        find(&t, "t0-0-where").unwrap()["props"]["text"],
        "In fox den \u{b7} hello.txt"
    );
    assert!(find(&t, "t0-0-where").unwrap()["props"]
        .get("tone")
        .is_none());
    for o in 0..4 {
        assert!(find(&t, &format!("t0-0-o{o}")).is_some(), "{t:#}");
    }
    assert!(find(&t, "wb-stop").is_some());
    assert!(!file.exists(), "the fake wrote before the answer");
    assert_eq!(kinds(&lines(&a, &id)).last().unwrap(), "permission");

    // Allow: the answer line is on the disk before the engine's next word.
    let out = hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    assert_eq!(kinds(&lines(&a, &id)).last().unwrap(), "answer");
    assert_eq!(mark(&a, &id).as_deref(), Some(service::words::WORKING));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert!(reply(&a, &id, 0).contains("answer: a1"));
    assert!(file.exists());
    // Pressed again: already answered, with the next step.
    let out = hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    assert_eq!(
        answer(&out)["error"]["data"]["reason"],
        service::words::ANSWERED
    );

    // Deny on the next card.
    send(&mut a, &id, "Again");
    until(&mut a, "the second card", |a| waiting(a, &id));
    hub(&mut a, event(&id, "t1-0-o2", "click", Value::Null));
    until(&mut a, "the second reply", |a| turn_ended(a, &id, 1));
    assert!(reply(&a, &id, 1).contains("answer: r1"));
    let l = lines(&a, &id);
    let answers: Vec<&Value> = l.iter().filter(|l| l["kind"] == "answer").collect();
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[1]["option"], "r1");
    a.shutdown();
}

#[test]
fn stop_ends_the_reply_and_answers_a_waiting_card_no() {
    let w = world("stop");
    let sc = scenario(vec![
        vec![edit_card(&w.den.join("a.txt"))],
        vec![chunk("Thinking…"), Step::Stall],
    ]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Edit a");
    until(&mut a, "the card", |a| waiting(a, &id));
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| turn_ended(a, &id, 0));
    let t = tree(&a, &id);
    assert_eq!(
        find(&t, "t0-0-answer").unwrap()["props"]["text"],
        "Stopped before you answered."
    );
    assert!(find(&t, "wb-stop").is_none());
    assert_eq!(mark(&a, &id), None);

    send(&mut a, &id, "Think");
    until(&mut a, "the stall", |a| !reply(a, &id, 1).is_empty());
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the second stop", |a| turn_ended(a, &id, 1));
    let end = a.conversation(&id).unwrap().thread.turns[1].end.clone();
    assert_eq!(end, Some(TurnEnd::Stopped("cancelled".into())));
    assert!(kinds(&lines(&a, &id)).contains(&"stop".to_string()));
    a.shutdown();
}

#[test]
fn the_mode_chip_sets_writes_and_keeps_the_mode() {
    let w = world("mode");
    let sc = scenario(vec![vec![Step::EchoMode]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Which mode?");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert!(reply(&a, &id, 0).contains("mode: default"));
    let out = hub(
        &mut a,
        event(&id, "wb-mode", "change", json!("Accept edits")),
    );
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    assert_eq!(
        a.store().get(&id).unwrap().user_mode.as_deref(),
        Some("acceptEdits")
    );
    assert!(lines(&a, &id)
        .iter()
        .any(|l| l["kind"] == "mode" && l["mode"] == "acceptEdits"));
    send(&mut a, &id, "And now?");
    until(&mut a, "the second reply", |a| turn_ended(a, &id, 1));
    assert!(reply(&a, &id, 1).contains("mode: acceptEdits"));
    a.shutdown();
}

#[test]
fn after_a_restart_a_running_reply_ends_once_as_interrupted() {
    let w = world("crash");
    let sc = scenario(vec![vec![
        chunk("Let me look."),
        edit_card(&w.den.join("a.txt")),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Edit a");
    until(&mut a, "the card", |a| waiting(a, &id));
    // The app stops without a word (its engine goes with it).
    drop(a);

    let mut a = app(&w, "sc", &sc, None);
    let out = hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    let t = &answer(&out)["result"]["tree"];
    assert_eq!(
        find(t, "t0-closed").unwrap()["props"]["text"],
        INTERRUPTED_WORDS
    );
    assert_eq!(
        find(t, "t0-1-answer").unwrap()["props"]["text"],
        closed_before_answer("Claude").as_str()
    );
    assert!(find(t, "wb-stop").is_none());
    assert_eq!(mark(&a, &id), None);
    // Opened again: the end is written once.
    hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
                       "params": {"panel": format!("{PANEL}.{id}"), "state": "closed"}}),
    );
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    let ends: Vec<Value> = lines(&a, &id)
        .into_iter()
        .filter(|l| l["kind"] == "turn_end")
        .collect();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0]["stop"], INTERRUPTED);
}

#[test]
fn send_after_a_restart_resumes_else_loads_else_says_to_start_anew() {
    // Resume.
    let w = world("resume");
    let sc = scenario(vec![vec![chunk("One.")], vec![chunk("Two.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "First");
    until(&mut a, "the first reply", |a| turn_ended(a, &id, 0));
    let live = a.conversation(&id).unwrap().thread.clone();
    let session = a.store().get(&id).unwrap().session.clone().unwrap();
    a.shutdown();
    drop(a);
    let mut a = app(&w, "sc", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert_eq!(
        a.conversation(&id).unwrap().thread,
        live,
        "read back as drawn"
    );
    assert_eq!(phase(&a, &id), Some(Phase::Closed));
    send(&mut a, &id, "Second");
    until(&mut a, "the second reply", |a| turn_ended(a, &id, 1));
    let l = lines(&a, &id);
    let opened: Vec<&Value> = l.iter().filter(|l| l["kind"] == "opened").collect();
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[1]["how"], "resume");
    assert_eq!(opened[1]["session"], session.as_str());
    assert_eq!(a.conversation(&id).unwrap().thread.turns.len(), 2);
    a.shutdown();

    // Load, its replay not drawn twice.
    let w = world("load");
    let mut sc = scenario(vec![vec![chunk("One.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "First");
    until(&mut a, "the first reply", |a| turn_ended(a, &id, 0));
    a.shutdown();
    drop(a);
    sc.resume_only_error = Some(RpcError {
        code: -32603,
        message: "no resume here".into(),
    });
    sc.replay = vec![
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "One."}}),
    ];
    let mut a = app(&w, "sc2", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    send(&mut a, &id, "Second");
    until(&mut a, "the reply after a load", |a| turn_ended(a, &id, 1));
    assert_eq!(reply(&a, &id, 0), "One.", "the replay was drawn twice");
    let l = lines(&a, &id);
    assert_eq!(
        l.iter().rfind(|l| l["kind"] == "opened").unwrap()["how"],
        "load"
    );
    a.shutdown();

    // Neither: the words say to start a new conversation, and there's no Retry.
    let w = world("refused");
    let mut sc = scenario(vec![vec![chunk("One.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "First");
    until(&mut a, "the first reply", |a| turn_ended(a, &id, 0));
    a.shutdown();
    drop(a);
    sc.resume_error = Some(RpcError {
        code: -32002,
        message: "gone".into(),
    });
    let mut a = app(&w, "sc2", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    send(&mut a, &id, "Second");
    until(&mut a, "the refusal", |a| turn_ended(a, &id, 1));
    let t = tree(&a, &id);
    let why = find(&t, "t1-why").unwrap()["props"]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(why.contains("Start a new conversation"), "{why}");
    assert!(find(&t, "t1-retry").is_none());
    a.shutdown();
}

#[test]
fn past_the_live_limit_a_message_waits_for_room() {
    let w = world("room");
    let sc = scenario(vec![vec![chunk("Working on it."), Step::Stall]]);
    let mut a = app(
        &w,
        "sc",
        &sc,
        Some(Lifecycle::new(Duration::from_secs(600), 1)),
    );
    let first = send_new(&mut a, &w, "One");
    until(&mut a, "the first reply", |a| {
        !reply(a, &first, 0).is_empty()
    });
    let second = send_new(&mut a, &w, "Two");
    // No room: it waits and says so, with Stop.
    assert!(!a.is_live(&second));
    assert_eq!(
        status(&a, &second),
        "3 conversations are working. Your message is kept; it sends when one of them finishes, \
         or press Stop in one of them."
    );
    // Waiting for room isn't working: the row has no mark until it starts.
    assert_eq!(mark(&a, &second), None);
    assert!(find(&tree(&a, &second), "wb-stop").is_some());
    // The first stops: the second starts (the first's idle engine closes for it).
    hub(&mut a, event(&first, "wb-stop", "click", Value::Null));
    until(&mut a, "the second's start", |a| {
        !reply(a, &second, 0).is_empty()
    });
    assert!(a.is_live(&second));
    assert!(!a.is_live(&first));
    hub(&mut a, event(&second, "wb-stop", "click", Value::Null));
    until(&mut a, "the second's stop", |a| turn_ended(a, &second, 0));
    a.shutdown();
}

#[test]
fn the_reservation_closes_idle_engines_and_says_so_on_the_workbench_page() {
    let w = world("gaming");
    let sc = scenario(vec![vec![chunk("Done.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert!(a.is_live(&id));
    let out = hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "facts.changed",
               "params": {"subscription": 1, "key": "gpu.reserved", "value": true}}),
    );
    assert!(!a.is_live(&id), "an idle engine closes for the game");
    assert_eq!(phase(&a, &id), Some(Phase::Closed));
    let reg = out.iter().find(|m| m["method"] == "ui.register").unwrap();
    let page = &reg["params"]["panels"][0]["tree"];
    assert!(find(page, "wb-engine-reserved").is_some());
    assert!(find(page, "wb-heading").is_some());
    // What the route loaded is unloaded; nothing else.
    assert!(w.machine.wait_for("unload"));
    let unloads: Vec<Vec<String>> = w
        .machine
        .runs()
        .into_iter()
        .filter(|r| r[0] == "unload")
        .collect();
    let loads: Vec<Vec<String>> = w
        .machine
        .runs()
        .into_iter()
        .filter(|r| r[0] == "load")
        .collect();
    assert_eq!(unloads.len(), 1);
    let at = loads[0].iter().position(|a| a == "--identifier").unwrap();
    assert_eq!(unloads[0][1], loads[0][at + 1]);
    a.shutdown();
}

#[test]
fn the_a0_turns_read_back_from_the_transcript_as_they_were_drawn_live() {
    let w = world("a0");
    let mut sc = from_transcript(A0_S1).remove(0);
    sc.resume = true;
    sc.load = true;
    let turns = sc.turns.len();
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "prompt 0");
    for n in 0..turns {
        if n > 0 {
            send(&mut a, &id, &format!("prompt {n}"));
        }
        until(&mut a, "an A0 turn", |a| turn_ended(a, &id, n));
    }
    let live = a.conversation(&id).unwrap().thread.clone();
    assert_eq!(live.turns.len(), turns);
    a.shutdown();
    drop(a);
    let mut a = app(&w, "sc", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert_eq!(a.conversation(&id).unwrap().thread, live);
    // Every line is one JSON object with a direction; no line is the engine's stderr.
    for l in lines(&a, &id) {
        assert!(l["dir"] == "in" || l["dir"] == "out", "{l}");
        assert!(l["at"].is_u64(), "{l}");
    }
}

#[test]
fn a_card_pressed_after_stop_records_nothing_and_reads_stopped() {
    let w = world("stopcard");
    let sc = scenario(vec![vec![edit_card(&w.den.join("a.txt"))]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Edit a");
    until(&mut a, "the card", |a| waiting(a, &id));
    let out = hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    // At once, before the engine's end: the card reads no, its buttons are gone.
    let t = &of_set(&out).expect("the page at once");
    assert_eq!(
        find(t, "t0-0-answer").unwrap()["props"]["text"],
        "Stopped before you answered."
    );
    assert!(find(t, "t0-0-o0").is_none());
    // A press that was on its way is refused with the next step; nothing is recorded.
    let out = hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    assert_eq!(
        answer(&out)["error"]["data"]["reason"],
        service::words::STOPPED_CARD
    );
    until(&mut a, "the stop", |a| turn_ended(a, &id, 0));
    let l = lines(&a, &id);
    let answers: Vec<&Value> = l.iter().filter(|l| l["kind"] == "answer").collect();
    assert_eq!(answers.len(), 1);
    assert!(answers[0]["option"].is_null(), "{answers:?}");
    a.shutdown();
    drop(a);
    // Read back: the same words.
    let mut a = app(&w, "sc", &sc, None);
    let out = hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert_eq!(
        find(&answer(&out)["result"]["tree"], "t0-0-answer").unwrap()["props"]["text"],
        "Stopped before you answered."
    );
}

#[test]
fn a_card_pressed_after_its_time_ran_out_records_nothing() {
    let w = world("expired");
    let sc = scenario(vec![vec![edit_card(&w.den.join("a.txt"))]]);
    let mut a = app_with(&w, "sc", &sc, None, |s| {
        s.limits.permission = Duration::from_millis(200)
    });
    let id = send_new(&mut a, &w, "Edit a");
    until(&mut a, "the card", |a| waiting(a, &id));
    // Its time runs out in the engine's client; the page hasn't heard yet.
    std::thread::sleep(Duration::from_millis(800));
    let out = hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    let why = answer(&out)["error"]["data"]["reason"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(why.starts_with("No answer in "), "{why}");
    assert!(why.contains("Send your message again"), "{why}");
    assert!(!lines(&a, &id).iter().any(|l| l["kind"] == "answer"));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert!(reply(&a, &id, 0).contains("answer: cancelled"));
    a.shutdown();
}

#[test]
fn a_load_keeps_only_what_the_transcript_lacks() {
    let w = world("tail");
    let mut sc = scenario(vec![vec![chunk("One.")], vec![chunk("Two.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "First");
    until(&mut a, "the first reply", |a| turn_ended(a, &id, 0));
    a.shutdown();
    drop(a);
    // The engine kept a tail the file lost; its replay comes in other chunks.
    sc.resume = false;
    sc.turns = vec![vec![chunk("Two.")]];
    sc.replay = vec![
        json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "First"}}),
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "One."}}),
        json!({"sessionUpdate": "agent_message_chunk",
               "content": {"type": "text", "text": " And the tail."}}),
        json!({"sessionUpdate": "tool_call", "toolCallId": "lost-1", "title": "Read notes.txt",
               "kind": "read", "status": "completed"}),
    ];
    let mut a = app(&w, "sc2", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    send(&mut a, &id, "Second");
    until(&mut a, "the reply after a load", |a| turn_ended(a, &id, 1));
    assert_eq!(reply(&a, &id, 0), "One. And the tail.");
    assert_eq!(reply(&a, &id, 1), "Two.");
    let recovered = lines(&a, &id)
        .into_iter()
        .filter(|l| l["kind"] == "recovered")
        .count();
    assert_eq!(recovered, 2);
    let live = a.conversation(&id).unwrap().thread.clone();
    a.shutdown();
    drop(a);
    let mut a = app(&w, "sc2", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    assert_eq!(a.conversation(&id).unwrap().thread, live);
}

/// (#2015) A start that fails on the engine's files: the turn's failure keeps which check
/// failed (not one word for all of them), nothing loads, and the page line says what to do.
fn refused_with(name: &str, change: impl FnOnce(&World, &mut Setup)) -> (World, Failure) {
    let w = world(name);
    let sc = scenario(vec![vec![chunk("One.")]]);
    let mut a = app_with(&w, "sc", &sc, None, |s| change(&w, s));
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the refusal", |a| turn_ended(a, &id, 0));
    let end = a.conversation(&id).unwrap().thread.turns[0].end.clone();
    match end {
        Some(TurnEnd::Failed(f)) => (w, f),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_bad_install_refuses_before_anything_loads() {
    let (w, f) = refused_with("noinstall", |w, s| {
        let empty = w.root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        s.install = Some(empty);
    });
    assert_eq!(f, Failure::EngineFiles(EngineFilesWhy::NoProgram));
    assert!(w.machine.runs().is_empty(), "nothing loaded");
}

#[test]
fn no_folder_to_look_in_is_told_apart_from_a_missing_program() {
    let (w, f) = refused_with("nofolder", |_, s| s.install = None);
    assert_eq!(f, Failure::EngineFiles(EngineFilesWhy::NoFolder));
    assert!(w.machine.runs().is_empty(), "nothing loaded");
}

#[test]
fn a_changed_engine_file_names_the_file_and_the_page_says_put_back_the_matching_one() {
    // The program is there, but its bytes are not the pinned ones: `Engine::start` refuses it.
    let (_, f) = refused_with("changed", |w, s| {
        let other = w.root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let mut bytes = std::fs::read(w.install.join(FAKE)).unwrap();
        bytes.push(0);
        std::fs::write(other.join(FAKE), bytes).unwrap();
        s.install = Some(other);
    });
    assert_eq!(
        f,
        Failure::EngineFiles(EngineFilesWhy::Changed { file: FAKE.into() })
    );
    let words = hideout_workbench::page::failure_words(&f, "Claude");
    // A reinstall of Hideout doesn't bring the engine's files: the page doesn't send the user
    // there.
    assert!(!words.to_lowercase().contains("reinstall"), "{words}");
    assert!(words.contains("matching files"), "{words}");
    assert!(words.contains("press Retry"), "{words}");
    assert!(!words.contains(FAKE), "no file name on the page: {words}");
}

/// (#2015) The app's start, as the binary does it: the engine's folder comes from
/// `engine_lookup` over the data folder the app opened. A lab hub's file written in the old
/// folder is not read, so the engine isn't found; one in the opened folder is.
fn hosted_end(w: &World, name: &str, hub: &Path, local: Option<&Path>) -> Option<TurnEnd> {
    let sc = scenario(vec![vec![chunk("One.")]]);
    let lookup = hideout_workbench::settings::engine_lookup(&w.data, Some(hub), local, &w.spec);
    let mut a = app_with(w, name, &sc, None, |s| {
        s.install = lookup.folder.clone();
        s.lookup = Some(lookup);
    });
    let id = send_new(&mut a, w, "Hi");
    until(&mut a, "the turn's end", |a| turn_ended(a, &id, 0));
    a.conversation(&id).unwrap().thread.turns[0].end.clone()
}

#[test]
fn a_hosted_start_reads_the_setting_from_the_folder_the_app_opened() {
    let w = world("hosted");
    let hub = w.root.join("hub");
    let old = hub.join("workbench");
    std::fs::create_dir_all(&old).unwrap();
    let setting = format!("engine_install = '{}'\n", w.install.display());
    // On-call's file: in the old folder, while the app opened `w.data`.
    std::fs::write(old.join("workbench.toml"), &setting).unwrap();
    assert_eq!(
        hosted_end(&w, "a", &hub, None),
        Some(TurnEnd::Failed(Failure::EngineFiles(
            EngineFilesWhy::NoProgram
        ))),
        "the old folder's file is not the one read"
    );
    std::fs::write(w.data.join("workbench.toml"), &setting).unwrap();
    assert_eq!(
        hosted_end(&w, "b", &hub, None),
        Some(TurnEnd::Stopped("end_turn".into())),
        "the opened folder's file is"
    );
}

#[test]
fn a_lab_hub_with_no_engine_starts_the_users_installed_one() {
    let w = world("labfallback");
    let (lab, local) = (w.root.join("lab"), w.root.join("local"));
    std::fs::create_dir_all(&lab).unwrap();
    let user =
        hideout_workbench::settings::runtime_folder(Some(&local.join("Hideout")), &w.spec).unwrap();
    std::fs::create_dir_all(&user).unwrap();
    std::fs::copy(w.install.join(FAKE), user.join(FAKE)).unwrap();
    assert_eq!(
        hosted_end(&w, "a", &lab, None),
        Some(TurnEnd::Failed(Failure::EngineFiles(
            EngineFilesWhy::NoProgram
        ))),
        "no local folder known: nothing to fall back to"
    );
    assert_eq!(
        hosted_end(&w, "b", &lab, Some(&local)),
        Some(TurnEnd::Stopped("end_turn".into()))
    );
    // Its pins still hold in the user's folder: a changed file there is refused, and nothing
    // in the user's folder was written by the start.
    std::fs::OpenOptions::new()
        .append(true)
        .open(user.join(FAKE))
        .unwrap()
        .write_all(&[0])
        .unwrap();
    assert_eq!(
        hosted_end(&w, "c", &lab, Some(&local)),
        Some(TurnEnd::Failed(Failure::EngineFiles(
            EngineFilesWhy::Changed { file: FAKE.into() }
        )))
    );
}

/// The `module.log` lines the app sent the hub after the last flush.
fn hub_logs(app: &mut Service) -> Vec<String> {
    let mut s = Session::new(io::empty(), Vec::new());
    app.flush(&mut s).unwrap();
    sent(s.writer_mut())
        .into_iter()
        .filter(|m| m["method"] == "module.log")
        .map(|m| m["params"]["line"].as_str().unwrap().to_string())
        .collect()
}

/// The PC's case (17 Dec): the engine is only in a folder of its own that nothing names (and that
/// is even on PATH), the hub's runtime folder and the user's don't exist. Send refuses as "not
/// set up", the page doesn't send the user to reinstall Hideout, and the hub's log gets one line
/// with every place looked in, what each look found, and the variables the app saw.
#[test]
fn an_engine_nothing_points_at_is_not_set_up_and_the_hubs_log_says_where_it_looked() {
    let w = world("realpc");
    // Neither exists, and they are only looked at. Short on purpose: the hub line names them more
    // than once and is capped, so a deep checkout would cut it (#2114).
    let nowhere = PathBuf::from(r"C:\hideout-test-nowhere");
    let (hub, local) = (nowhere.join("hub"), nowhere.join("local"));
    // The only copy: its own folder, on PATH, which the lookup never reads.
    let elsewhere = w.root.join("third-party");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::copy(w.install.join(FAKE), elsewhere.join(FAKE)).unwrap();
    let lookup =
        hideout_workbench::settings::engine_lookup(&w.data, Some(&hub), Some(&local), &w.spec);
    let sc = scenario(vec![vec![chunk("One.")]]);
    let env: BTreeMap<String, OsString> = [
        ("PATH", elsewhere.clone().into_os_string()),
        ("LOCALAPPDATA", local.clone().into_os_string()),
        ("HIDEOUT_PIPE", OsString::from(r"\\.\pipe\hideout-someone")),
        ("ANTHROPIC_API_KEY", OsString::from(CANARY)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let mut a = app_with(&w, "a", &sc, None, |s| {
        s.install = lookup.folder.clone();
        s.lookup = Some(lookup.clone());
        s.parent = Some(Arc::new(move |n: &str| env.get(n).cloned()));
    });
    let id = send_new(&mut a, &w, "a prompt that must not be logged");
    until(&mut a, "the turn's end", |a| turn_ended(a, &id, 0));
    let f = Failure::EngineFiles(EngineFilesWhy::NoProgram);
    assert_eq!(
        a.conversation(&id).unwrap().thread.turns[0].end,
        Some(TurnEnd::Failed(f.clone()))
    );
    assert!(w.machine.runs().is_empty(), "nothing loaded");
    let words = hideout_workbench::page::failure_words(&f, "Claude");
    assert!(
        words.contains("helper program isn't installed on this PC"),
        "{words}"
    );
    assert!(!words.to_lowercase().contains("reinstall"), "{words}");
    assert!(words.ends_with("press Retry."), "{words}");
    let logs = hub_logs(&mut a);
    assert_eq!(logs.len(), 1, "{logs:?}");
    let line = &logs[0];
    let runtime = hideout_workbench::settings::runtime_folder(Some(&hub), &w.spec).unwrap();
    let user =
        hideout_workbench::settings::runtime_folder(Some(&local.join("Hideout")), &w.spec).unwrap();
    for want in [
        format!("engine {} {} ({FAKE})", w.spec.id, w.spec.version),
        format!(
            "no engine_install in {}",
            w.data.join("workbench.toml").display()
        ),
        format!(
            "the hub's runtime folder {}: folder missing",
            runtime.display()
        ),
        format!(
            "the user's runtime folder {}: folder missing",
            user.display()
        ),
        "PATH entries 1 (not used to find the engine)".to_string(),
        "LOCALAPPDATA set".into(),
        "HIDEOUT_CONFIG_DIR unset".into(),
        "HIDEOUT_PIPE the user's hub".into(),
    ] {
        assert!(line.contains(&want), "{want:?} not in {line}");
    }
    for never in [CANARY, "a prompt", &*elsewhere.display().to_string()] {
        assert!(!line.contains(never), "{never:?} in {line}");
    }
    assert!(!line.contains('\n') && line.chars().count() <= hideout_workbench::diag::HUB_LINE);
    a.shutdown();
}

/// `engine_install` names a folder that no longer holds the program: the page says the saved
/// folder lost it, not "not set up", and the line names the setting's folder.
#[test]
fn a_saved_folder_without_the_program_is_told_apart() {
    let w = world("savedgone");
    let gone = w.root.join("moved away");
    std::fs::write(
        w.data.join("workbench.toml"),
        format!("engine_install = '{}'\n", gone.display()),
    )
    .unwrap();
    let lookup = hideout_workbench::settings::engine_lookup(&w.data, None, None, &w.spec);
    let sc = scenario(vec![vec![chunk("One.")]]);
    let mut a = app_with(&w, "a", &sc, None, |s| {
        s.install = lookup.folder.clone();
        s.lookup = Some(lookup.clone());
    });
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the turn's end", |a| turn_ended(a, &id, 0));
    let f = Failure::EngineFiles(EngineFilesWhy::SavedGone);
    assert_eq!(
        a.conversation(&id).unwrap().thread.turns[0].end,
        Some(TurnEnd::Failed(f.clone()))
    );
    let words = hideout_workbench::page::failure_words(&f, "Claude");
    assert!(words.contains("The folder set for"), "{words}");
    let logs = hub_logs(&mut a);
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(
        logs[0].contains(&format!("names {}: folder missing", gone.display())),
        "{}",
        logs[0]
    );
    assert!(
        logs[0].contains("the user's runtime folder: LOCALAPPDATA not seen"),
        "{}",
        logs[0]
    );
    a.shutdown();
}

/// (Review 2051 M6) An `engine_install` on a network or device path is never looked at: no
/// look reaches another machine. Send and Test say the set folder can't be used, and the log
/// says it wasn't looked at.
#[test]
fn a_network_engine_folder_is_never_looked_at() {
    use hideout_workbench::settings::{look, not_local, Found};
    for p in [
        r"\\server\share\claude",
        r"\\?\UNC\server\share\claude",
        r"\\.\pipe\x",
        r"\\?\GLOBALROOT\Device\x",
        "//server/share",
    ] {
        assert!(not_local(std::path::Path::new(p)), "{p}");
        assert_eq!(
            look(std::path::Path::new(p), "x.exe"),
            Found::NotLooked,
            "{p}"
        );
    }
    for p in [r"C:\Hideout", r"\\?\C:\Hideout"] {
        assert!(!not_local(std::path::Path::new(p)), "{p}");
    }
    let w = world("unc");
    std::fs::write(
        w.data.join("workbench.toml"),
        "engine_install = '\\\\server\\share\\claude'\n",
    )
    .unwrap();
    let lookup = hideout_workbench::settings::engine_lookup(&w.data, None, None, &w.spec);
    let sc = scenario(vec![vec![chunk("One.")]]);
    let mut a = app_with(&w, "a", &sc, None, |s| {
        s.install = lookup.folder.clone();
        s.lookup = Some(lookup.clone());
    });
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the turn's end", |a| turn_ended(a, &id, 0));
    assert_eq!(
        a.conversation(&id).unwrap().thread.turns[0].end,
        Some(TurnEnd::Failed(Failure::EngineFiles(
            EngineFilesWhy::SavedGone
        )))
    );
    let logs = hub_logs(&mut a);
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(logs[0].contains("not looked at"), "{}", logs[0]);
    a.shutdown();
    let mut s = setup_for(&w, "t", &scenario(vec![]));
    s.install = lookup.folder.clone();
    s.lookup = Some(lookup);
    let (why, cause) = live::test_check(&s).expect("not usable");
    assert_eq!(why, EngineFilesWhy::SavedGone);
    assert!(cause.contains("not looked at"), "{cause}");
}

/// Test that finds the engine missing tells the hub's log too; one that finds it says nothing.
#[test]
fn the_test_button_tells_the_hubs_log_where_it_looked() {
    let w = world("testhub");
    let mut s = setup_for(&w, "t", &scenario(vec![]));
    assert_eq!(live::test_hub_line(&s), None);
    let hub = w.root.join("hub");
    let lookup = hideout_workbench::settings::engine_lookup(&w.data, Some(&hub), None, &w.spec);
    s.install = lookup.folder.clone();
    s.lookup = Some(lookup);
    let line = live::test_hub_line(&s).unwrap();
    assert!(line.contains("can't be used: Test: "), "{line}");
    assert!(line.contains("the hub's runtime folder"), "{line}");
    assert!(line.contains("env: PATH entries"), "{line}");
}

#[test]
fn an_extra_file_in_the_fallback_folder_is_refused_as_changed() {
    let w = world("labextra");
    let (lab, local) = (w.root.join("lab"), w.root.join("local"));
    std::fs::create_dir_all(&lab).unwrap();
    let user =
        hideout_workbench::settings::runtime_folder(Some(&local.join("Hideout")), &w.spec).unwrap();
    std::fs::create_dir_all(&user).unwrap();
    std::fs::copy(w.install.join(FAKE), user.join(FAKE)).unwrap();
    std::fs::write(user.join("extra.dll"), b"x").unwrap();
    match hosted_end(&w, "a", &lab, Some(&local)) {
        Some(TurnEnd::Failed(Failure::EngineFiles(EngineFilesWhy::Changed { file }))) => {
            assert_eq!(file, "extra.dll")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_long_engine_install_with_line_breaks_is_one_bounded_log_line() {
    use hideout_workbench::diag;
    let w = world("longline");
    // TOML escapes: the file holds `\n` and `\r\n` as text, the value gets real line breaks.
    let value = format!("C:\\\\x\\nworkbench: fake line\\r\\n{}", "a".repeat(2000));
    std::fs::write(
        w.data.join("workbench.toml"),
        format!("engine_install = \"{value}\"\n"),
    )
    .unwrap();
    let lookup = hideout_workbench::settings::engine_lookup(&w.data, None, None, &w.spec);
    assert!(lookup
        .folder
        .as_ref()
        .unwrap()
        .to_string_lossy()
        .contains('\n'));
    let line = live::engine_line(&lookup);
    assert!(!line.contains('\n') && !line.contains('\r'), "{line:?}");
    assert!(line.starts_with("workbench: engine: "), "{line:?}");
    assert!(line.chars().count() <= diag::START_LINE, "{}", line.len());
    // The start failure's line is bounded the same way.
    let mut s = setup_for(&w, "t", &scenario(vec![]));
    s.install = lookup.folder.clone();
    s.lookup = Some(lookup);
    let t = live::test_line(&s).unwrap();
    assert!(
        !t.contains('\n') && t.chars().count() <= diag::START_LINE,
        "{t:?}"
    );
}

#[test]
fn the_test_button_logs_which_check_failed_and_where() {
    let w = world("testline");
    let mut s = setup_for(&w, "t", &scenario(vec![]));
    assert_eq!(
        live::test_line(&s),
        None,
        "an engine that matches its pins says nothing"
    );
    let empty = w.root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    s.install = Some(empty.clone());
    s.lookup = Some(hideout_workbench::settings::engine_lookup(
        &w.data,
        Some(&w.root.join("hub")),
        None,
        &w.spec,
    ));
    let line = live::test_line(&s).unwrap();
    assert!(
        line.starts_with("workbench: the engine didn't start: Test: "),
        "{line}"
    );
    assert!(line.contains("looked in"), "{line}");
    // The line is cut at `diag::START_LINE` characters and the scratch folder's name is as long
    // as the build's target folder, so the settings file's path is whole in it only when the
    // whole line fits: what the test pins is that the line is the full one, cut where it is cut.
    let (_, cause) = live::test_check(&s).unwrap();
    let full = format!(
        "{}the engine didn't start: {cause}; {}",
        hideout_workbench::diag::PREFIX,
        s.lookup.as_ref().unwrap().describe()
    );
    let want = if full.chars().count() <= hideout_workbench::diag::START_LINE {
        assert!(
            line.contains(&w.data.join("workbench.toml").display().to_string()),
            "{line}"
        );
        full
    } else {
        let mut cut: String = full
            .chars()
            .take(hideout_workbench::diag::START_LINE - 1)
            .collect();
        cut.push('\u{2026}');
        cut
    };
    assert_eq!(line, want);
    s.install = None;
    assert!(live::test_line(&s).unwrap().contains("no folder"));
}

#[test]
fn the_log_line_names_the_folder_the_source_and_the_failed_pin() {
    use hideout_workbench::settings::{Lookup, Via};
    let file = PathBuf::from(r"C:\hub\lab-app-data\hideout.workbench\workbench.toml");
    let lookup = Lookup {
        folder: Some(r"C:\engine\x64".into()),
        via: Via::Setting(file.clone()),
        hub: Some(r"C:\hub".into()),
        file,
        user_hub: None,
    };
    let line = hideout_workbench::live::start_line(
        "engine file differs from its pin: claude.exe",
        Some(&lookup),
    );
    assert!(!line.contains('\n'));
    assert!(line.starts_with("workbench: "), "{line}");
    for want in [
        r"C:\engine\x64",
        r"set by engine_install in C:\hub\lab-app-data\hideout.workbench\workbench.toml",
        "differs from its pin: claude.exe",
    ] {
        assert!(line.contains(want), "{want} not in {line}");
    }
    let none = hideout_workbench::live::start_line("x", None);
    assert!(none.contains("not known"), "{none}");
}

#[test]
fn the_page_says_which_model_runs() {
    let w = world("model");
    let sc = scenario(vec![vec![chunk("One.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    let t = tree(&a, &id);
    let m = find(&t, "wb-model").unwrap();
    let said = m["props"]["text"]
        .as_str()
        .or(m["props"]["value"].as_str())
        .unwrap_or_default();
    assert!(said.starts_with("Model: ") || m["type"] == "choice", "{m}");
    a.shutdown();
}

/// The tree of the last `ui.child.set` in `out`.
fn of_set(out: &[Value]) -> Option<Value> {
    out.iter()
        .rev()
        .find(|m| m["method"] == "ui.child.set")
        .map(|m| m["params"]["tree"].clone())
}

/// (A3 S2b with S3) Send uses the page's warm-up: the engine's start waits for it on its own
/// thread (`Warm::for_turn`) and loads nothing again; a turn is counted on the model while it
/// runs, a later turn on the live engine too, and idle counts from when each ends.
#[test]
fn send_uses_the_warm_up_and_idle_counts_only_between_turns() {
    use hideout_workbench::live::Input;
    use hideout_workbench::route_local::warm::{Alarm, Warm, Warmth};

    let w = world("warm");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![
        vec![edit_card(&file), chunk("one")],
        vec![edit_card(&file), chunk("two")],
    ]);
    let mut route = None;
    let a = app_with(&w, "sc", &sc, None, |s| route = Some(s.route.clone()));
    let tx = a.sender();
    let warm = Warm::shared(
        route.unwrap(),
        w.machine.clone(),
        Arc::new(move || {
            let _ = tx.send(Input::Wake);
        }),
        Arc::new(Instant::now),
    );
    let mut a = a.with_local(warm.clone(), Alarm::default());
    let loads = |w: &World| w.machine.runs().iter().filter(|r| r[0] == "load").count();

    // The page in sight starts nothing (#1946); a wake does. The server answers, so the hub is asked nothing.
    let out = hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "ui.visibility",
               "params": {"panel": PANEL, "state": "visible"}}),
    );
    assert!(
        !out.iter().any(|m| m["method"] == "local.service.start"),
        "{out:?}"
    );
    assert!(warm.begin()); // (#1946) the page in sight starts none: the user's wake does
    until(&mut a, "the warm-up", |_| {
        matches!(warm.warmth(), Warmth::Ready { .. })
    });
    assert_eq!(loads(&w), 1);
    assert!(
        warm.deadline().is_some(),
        "warm and idle: the one deadline counts"
    );

    // Send: the start takes what the warm-up got ready; nothing loads again.
    let id = send_new(&mut a, &w, "Create hello.txt");
    until(&mut a, "the card", |a| waiting(a, &id));
    assert_eq!(
        loads(&w),
        1,
        "the start loaded again: {:?}",
        w.machine.runs()
    );
    assert_eq!(
        a.conversation(&id).unwrap().model_name.as_deref(),
        Some(MODEL)
    );
    assert!(warm.deadline().is_none(), "a turn runs: idle doesn't count");
    hub(&mut a, event(&id, "t0-0-o0", "click", Value::Null));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert!(
        warm.deadline().is_some(),
        "the turn ended: idle counts from now"
    );

    // A second turn on the live engine is counted too.
    send(&mut a, &id, "Again");
    until(&mut a, "the second card", |a| waiting(a, &id));
    assert!(warm.deadline().is_none(), "the second turn runs");
    hub(&mut a, event(&id, "t1-0-o0", "click", Value::Null));
    until(&mut a, "the second reply", |a| turn_ended(a, &id, 1));
    assert!(warm.deadline().is_some());
    assert_eq!(loads(&w), 1);
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// Context settings (plan C1): what the engine's environment gets from `workbench.toml`.

const CONTEXT_VARS: [&str; 6] = [
    "DISABLE_AUTO_COMPACT",
    "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
    "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS",
    "ANTHROPIC_API_KEY",
];

/// The shipped route without its own two window lines (`CLAUDE_CODE_MAX_CONTEXT_TOKENS`,
/// `CLAUDE_CODE_SUBAGENT_MODEL`): with them the route sets the same variables from the same
/// preparation, and a test could not tell whether the context settings did. Without them only
/// the context step can set them.
fn route_without_window_lines() -> LocalSpec {
    let text: String = hideout_workbench::route_local::LOCAL_TOML
        .lines()
        .filter(|l| {
            !l.starts_with("CLAUDE_CODE_MAX_CONTEXT_TOKENS")
                && !l.starts_with("CLAUDE_CODE_SUBAGENT_MODEL")
        })
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(!text.contains("CLAUDE_CODE_MAX_CONTEXT_TOKENS"));
    LocalSpec::parse(&text).unwrap()
}

/// One conversation on the local route with `workbench.toml` = `file` (none: no file), the
/// server reporting `loaded` as the loaded context; what the fake agent says its environment is,
/// as a map (`-` is a variable that isn't set). The route sets neither window variable itself.
fn engine_env(name: &str, file: Option<&[u8]>, loaded: u64) -> BTreeMap<String, String> {
    let w = world(name);
    w.machine
        .loaded_context
        .store(loaded, std::sync::atomic::Ordering::SeqCst);
    if let Some(f) = file {
        std::fs::write(w.data.join("workbench.toml"), f).unwrap();
    }
    let sc = scenario(vec![vec![Step::EchoEnv(
        CONTEXT_VARS.iter().map(|s| s.to_string()).collect(),
    )]]);
    let mut a = app_with(&w, "sc", &sc, None, |setup| {
        setup.route = Arc::new(Mutex::new(LocalRoute::new(route_without_window_lines())));
    });
    let id = send_new(&mut a, &w, "env");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    let text = reply(&a, &id, 0);
    a.shutdown();
    text.strip_prefix("env: ")
        .unwrap_or_else(|| panic!("no env line: {text:?}"))
        .split(' ')
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap();
            (k.to_string(), v.to_string())
        })
        .collect()
}

#[test]
fn with_no_settings_a_local_engine_gets_the_loaded_window_and_one_helper() {
    // 98304 is not what the load asks for (262144): only the context step sets the window.
    let e = engine_env("ctx-default", None, 98_304);
    assert_eq!(e["DISABLE_AUTO_COMPACT"], "-", "auto-compaction stays on");
    assert_eq!(e["CLAUDE_AUTOCOMPACT_PCT_OVERRIDE"], "-");
    assert_eq!(e["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "98304");
    assert_eq!(e["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"], "1");
    let helper = &e["CLAUDE_CODE_SUBAGENT_MODEL"];
    assert!(helper.starts_with("hideout-"), "our own load: {helper}");
    assert_eq!(e["ANTHROPIC_API_KEY"], "(hidden)");
}

#[test]
fn the_window_is_what_the_server_reports_loaded_not_what_the_load_asked_for() {
    // The load asks for 262144; the server says it loaded 131072 (a shorter memory).
    let e = engine_env("ctx-loaded", None, 131_072);
    assert_eq!(e["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "131072");
}

#[test]
fn every_setting_reaches_the_local_engine() {
    let toml = b"[context.claude-agent]\nauto_compact = false\ncompact_pct = 65\n\
                 subagent_model = \"claude-haiku-4-5\"\nmax_subagents = 2\n";
    let e = engine_env("ctx-all", Some(toml), 262_144);
    assert_eq!(e["DISABLE_AUTO_COMPACT"], "1");
    assert_eq!(e["CLAUDE_AUTOCOMPACT_PCT_OVERRIDE"], "65");
    assert_eq!(e["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"], "2");
    assert_eq!(e["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "262144");
    assert!(
        e["CLAUDE_CODE_SUBAGENT_MODEL"].starts_with("hideout-"),
        "the loaded model, not the API helper's"
    );
}

#[test]
fn auto_compact_on_in_the_file_sets_nothing() {
    // Read at all (the percentage arrives), and `true` adds no variable.
    let toml = b"[context.claude-agent]\nauto_compact = true\ncompact_pct = 80\n";
    let e = engine_env("ctx-on", Some(toml), 262_144);
    assert_eq!(e["CLAUDE_AUTOCOMPACT_PCT_OVERRIDE"], "80");
    assert_eq!(e["DISABLE_AUTO_COMPACT"], "-");
}

#[test]
fn a_damaged_settings_file_is_the_defaults_and_the_engine_still_starts() {
    // The file is read at all: the same helper with a good record gives its setting.
    let good = b"[context.claude-agent]\nauto_compact = false\n";
    let e = engine_env("ctx-good", Some(good), 262_144);
    assert_eq!(e["DISABLE_AUTO_COMPACT"], "1");
    let mut big = good.to_vec();
    big.resize(200 * 1024, b'#');
    let bad: [&[u8]; 4] = [
        b"[context.claude-agent",
        b"\xff\xfe\x00binary",
        b"context = 5\n",
        &big,
    ];
    for (i, bad) in bad.into_iter().enumerate() {
        let e = engine_env(&format!("ctx-bad{i}"), Some(bad), 98_304);
        assert_eq!(e["DISABLE_AUTO_COMPACT"], "-", "case {i}");
        assert_eq!(e["CLAUDE_AUTOCOMPACT_PCT_OVERRIDE"], "-", "case {i}");
        assert_eq!(
            e["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "98304",
            "the engine started: {i}"
        );
        assert_eq!(e["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"], "1", "case {i}");
    }
}

#[test]
fn one_wrong_field_keeps_the_rest_of_the_record() {
    let toml = b"[context.claude-agent]\nauto_compact = false\ncompact_pct = 900\n";
    let e = engine_env("ctx-field", Some(toml), 262_144);
    assert_eq!(e["DISABLE_AUTO_COMPACT"], "1", "the valid choice stays");
    assert_eq!(
        e["CLAUDE_AUTOCOMPACT_PCT_OVERRIDE"], "-",
        "the wrong one is the default"
    );
}

// ---------------------------------------------------------------------------------------------
// C5: project search. The engine is given the tool server for its folder; Gaming mode and the
// reservation write the pause file the tool watches.

/// Writes `settings` as `<w.root>\wb-data\workbench.toml` (the program is a file in `w`'s
/// scratch root) and returns the app's search handle over that folder: it reads the file at each
/// engine start.
fn search_for(w: &World, settings: SearchSettings) -> Search {
    let exe = w.root.join("thicket.exe");
    std::fs::write(&exe, b"x").unwrap();
    let data = w.root.join("wb-data");
    write_search_settings(&data, &settings, &exe);
    Search::new(&data, None, None)
}

fn write_search_settings(data: &std::path::Path, s: &SearchSettings, exe: &std::path::Path) {
    std::fs::create_dir_all(data).unwrap();
    let mut t = toml::Table::new();
    t.insert("project_search".into(), s.enabled.into());
    t.insert(
        "project_search_off".into(),
        toml::Value::Array(s.off_folders.iter().map(|f| f.as_str().into()).collect()),
    );
    t.insert("search_max_files".into(), (s.max_files as i64).into());
    t.insert("search_max_text_mb".into(), (s.max_text_mb as i64).into());
    t.insert(
        "search_command".into(),
        exe.to_string_lossy().as_ref().into(),
    );
    std::fs::write(data.join("workbench.toml"), toml::to_string(&t).unwrap()).unwrap();
}

/// What `session/new` carried as `mcpServers` for a start in `w.den`, as the fake agent echoed it.
fn mcp_servers_of_a_start(w: &World, name: &str, search: Option<Search>) -> Value {
    let sc = Scenario {
        echo_request: true,
        ..scenario(vec![])
    };
    let mut setup = setup_for(w, name, &sc);
    setup.search = search;
    mcp_servers_via(w, Arc::new(setup))
}

/// One engine start through `setup` (kept by the caller, so a later start reads the settings
/// again through the same setup), as [`mcp_servers_of_a_start`].
fn mcp_servers_via(w: &World, setup: Arc<Setup>) -> Value {
    let (tx, rx) = mpsc::channel();
    live::start(
        setup,
        StartJob {
            id: "a".repeat(32),
            gen: 1,
            folder: w.den.clone(),
            session: None,
            reserved: false,
            stop: Arc::new(AtomicBool::new(false)),
            memory: Default::default(),
            role: None,
            unload: None,
            warm: None,
            key: false,
        },
        tx,
    );
    let end = Instant::now() + WAIT;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left).expect("the start ended") {
            Input::Started { result, .. } => {
                let started = result.unwrap_or_else(|_| panic!("the engine started"));
                let req = started.opened.raw["_meta"]["request"].clone();
                drop(started);
                return req["mcpServers"].clone();
            }
            _ => continue,
        }
    }
}

#[test]
fn the_engine_is_given_the_search_tool_for_its_folder_and_only_when_search_is_offered() {
    let w = world("search-mcp");
    let search = search_for(&w, SearchSettings::default());
    let data = search.data();
    let got = mcp_servers_of_a_start(&w, "on", Some(search));
    let one = &got[0];
    assert_eq!(got.as_array().map(Vec::len), Some(1), "{got}");
    assert_eq!(one["name"], "project-search");
    assert_eq!(one["command"], json!(w.root.join("thicket.exe")));
    let args: Vec<String> = serde_json::from_value(one["args"].clone()).unwrap();
    assert_eq!(
        args[..3],
        ["search-mcp", "--folder", &w.den.display().to_string()]
    );
    assert_eq!(
        args[3..5],
        ["--data".to_string(), data.display().to_string()]
    );
    assert_eq!(
        one["env"],
        json!([]),
        "no variable of Hideout's goes to the tool"
    );
    // The key the app never gives away is not in what the engine was told.
    assert!(!got.to_string().contains(CANARY));

    // Off for this folder, off everywhere, or no program: no tool, as before.
    let off_here = SearchSettings {
        off_folders: vec![w.den.display().to_string().to_uppercase()],
        ..SearchSettings::default()
    };
    assert_eq!(
        mcp_servers_of_a_start(&w, "off-here", Some(search_for(&w, off_here))),
        json!([])
    );
    assert_eq!(mcp_servers_of_a_start(&w, "none", None), json!([]));
    let off = SearchSettings {
        enabled: false,
        ..SearchSettings::default()
    };
    assert!(SearchSetup::new(&w.root, off, None).is_none());
}

#[test]
fn gaming_and_the_reservation_write_the_pause_file_the_tool_watches() {
    let w = world("search-pause");
    let search = search_for(&w, SearchSettings::default());
    let file = search.data().join("pause.json");
    let sc = scenario(vec![]);
    let mut a = app_with(&w, "sc", &sc, None, |s| s.search = Some(search));
    let read = || std::fs::read_to_string(&file).unwrap();
    let fact = |a: &mut Service, key: &str, on: bool| {
        hub(
            a,
            json!({"jsonrpc": "2.0", "method": "facts.changed",
                   "params": {"subscription": 1, "key": key, "value": on}}),
        );
    };
    // Starting says nothing is held, whatever an earlier run left.
    assert_eq!(read(), r#"{"paused":false,"why":""}"#);
    fact(&mut a, "hub.gaming", true);
    assert_eq!(read(), r#"{"paused":true,"why":"gaming"}"#);
    fact(&mut a, "gpu.reserved", true);
    assert_eq!(read(), r#"{"paused":true,"why":"gaming"}"#);
    // Gaming mode off while the reservation is still on: still paused, and says why.
    fact(&mut a, "hub.gaming", false);
    assert_eq!(read(), r#"{"paused":true,"why":"reserved"}"#);
    fact(&mut a, "gpu.reserved", false);
    assert_eq!(read(), r#"{"paused":false,"why":""}"#);
    // A value that isn't `true` is not gaming (an older hub, a null).
    fact(&mut a, "hub.gaming", true);
    hub(
        &mut a,
        json!({"jsonrpc": "2.0", "method": "facts.changed",
               "params": {"subscription": 1, "key": "hub.gaming", "value": null}}),
    );
    assert_eq!(read(), r#"{"paused":false,"why":""}"#);
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// C4a: the Long conversations section. The page reads `workbench.toml` when it is drawn, a press
// is saved at once, and the next engine start reads the file again: no restart.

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

fn ids_of(tree: &Value, out: &mut Vec<String>) {
    out.extend(tree["id"].as_str().map(str::to_string));
    for c in tree["children"].as_array().into_iter().flatten() {
        ids_of(c, out);
    }
}

/// The Long conversations section's node ids, top to bottom.
fn long_ids(a: &Service) -> Vec<String> {
    let page = a.page_tree();
    let mut ids = Vec::new();
    ids_of(find_node(&page, "wb-lc").expect("the section"), &mut ids);
    ids
}

/// A control of the Workbench page itself.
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

fn long_prop(a: &Service, id: &str, prop: &str) -> Value {
    find_node(&a.page_tree(), id).map_or(Value::Null, |n| n["props"][prop].clone())
}

fn toml_of(w: &World) -> toml::Table {
    toml::from_str(&std::fs::read_to_string(w.data.join("workbench.toml")).unwrap()).unwrap()
}

fn fact(a: &mut Service, key: &str, on: bool) {
    hub(
        a,
        json!({"jsonrpc": "2.0", "method": "facts.changed",
               "params": {"subscription": 1, "key": key, "value": on}}),
    );
}

#[test]
fn the_page_shows_the_section_as_the_file_says_at_first_run_and_after_a_hand_edit() {
    let w = world("lc-first");
    // The search program is where Thicket installs it, so no line about it.
    let lad = w.root.join("local-app-data");
    let exe = hideout_workbench::search::default_command(&lad);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"x").unwrap();
    let search = Search::new(&w.data, Some(lad), None);
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search)
    });
    // First run: no file, everything on, the defaults, the keyboard order the plan gives.
    assert!(!w.data.join("workbench.toml").exists());
    let ids = long_ids(&a);
    assert_eq!(
        ids,
        [
            "wb-lc",
            "wb-lc-title",
            "wb-lc-summarize",
            "wb-lc-summarize-note",
            "wb-lc-history",
            "wb-lc-history-note",
            "wb-lc-search",
            "wb-lc-search-note",
            "wb-lc-max-files",
            "wb-lc-max-text",
            "wb-lc-limits-note",
            "wb-lc-applies"
        ]
    );
    // It is the last child of the page, under Engines.
    let page = a.page_tree();
    let kids: Vec<&str> = page["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert_eq!(kids[kids.len() - 2..], ["wb-engines", "wb-lc"]);
    assert_eq!(long_prop(&a, "wb-lc-summarize", "value"), json!(true));
    assert_eq!(long_prop(&a, "wb-lc-search", "value"), json!(true));
    assert_eq!(long_prop(&a, "wb-lc-max-files", "value"), json!("20,000"));
    assert_eq!(long_prop(&a, "wb-lc-max-text", "value"), json!("200 MB"));
    assert_eq!(
        long_prop(&a, "wb-lc-max-text", "options"),
        json!(["50 MB", "200 MB", "500 MB"]),
        "the page offers up to 500 MB"
    );
    // The page reads the file each time it is drawn: a hand edit shows with no restart, a
    // value that isn't an option is an option, and search off hides its rows.
    std::fs::write(
        w.data.join("workbench.toml"),
        "search_max_files = 35000\nsearch_max_text_mb = 1024\n[context.claude-agent]\nauto_compact = false\n",
    )
    .unwrap();
    assert_eq!(long_prop(&a, "wb-lc-summarize", "value"), json!(false));
    assert_eq!(
        long_prop(&a, "wb-lc-summarize-note", "text"),
        json!(hideout_workbench::long::SUMMARIZE_OFF)
    );
    assert_eq!(long_prop(&a, "wb-lc-max-files", "value"), json!("35,000"));
    assert_eq!(
        long_prop(&a, "wb-lc-max-files", "options"),
        json!(["5,000", "20,000", "35,000", "50,000", "100,000"])
    );
    assert_eq!(long_prop(&a, "wb-lc-max-text", "value"), json!("1 GB"));
    std::fs::write(w.data.join("workbench.toml"), "project_search = false\n").unwrap();
    let ids = long_ids(&a);
    for gone in ["wb-lc-max-files", "wb-lc-max-text", "wb-lc-limits-note"] {
        assert!(!ids.iter().any(|i| i == gone), "{gone}: {ids:?}");
    }
    assert_eq!(
        long_prop(&a, "wb-lc-search-note", "text"),
        json!(hideout_workbench::long::SEARCH_OFF)
    );
    a.shutdown();
}

#[test]
fn the_search_line_says_gaming_then_the_reservation_then_a_missing_program() {
    use hideout_workbench::long::{NO_PROGRAM, PAUSED_GAMING, PAUSED_RESERVED};
    let w = world("lc-hold");
    let exe = w.root.join("thicket.exe");
    std::fs::write(&exe, b"x").unwrap();
    let search = Search::new(&w.data, None, None);
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search)
    });
    let line = |a: &Service| long_prop(a, "wb-lc-search-state", "text");
    // No program on this PC: the page says so, with the next step; the caps stay.
    assert_eq!(line(&a), json!(NO_PROGRAM));
    assert!(NO_PROGRAM.contains("Thicket, the AI app"));
    assert!(long_ids(&a).iter().any(|i| i == "wb-lc-max-files"));
    // The program is there (the file names it): no line, with no restart of the app.
    std::fs::write(
        w.data.join("workbench.toml"),
        format!("search_command = '{}'\n", exe.display()),
    )
    .unwrap();
    assert_eq!(line(&a), Value::Null);
    // Reservation, then Gaming mode on top of it (its words win), then back down.
    fact(&mut a, "gpu.reserved", true);
    assert_eq!(line(&a), json!(PAUSED_RESERVED));
    fact(&mut a, "hub.gaming", true);
    assert_eq!(line(&a), json!(PAUSED_GAMING));
    fact(&mut a, "hub.gaming", false);
    assert_eq!(line(&a), json!(PAUSED_RESERVED));
    fact(&mut a, "gpu.reserved", false);
    assert_eq!(line(&a), Value::Null);
    // Search off: no state line at all, even with Gaming mode on.
    fact(&mut a, "hub.gaming", true);
    std::fs::write(
        w.data.join("workbench.toml"),
        format!(
            "project_search = false\nsearch_command = '{}'\n",
            exe.display()
        ),
    )
    .unwrap();
    assert_eq!(line(&a), Value::Null);
    a.shutdown();
}

#[test]
fn a_damaged_file_or_setting_is_said_on_the_page_and_a_save_clears_it() {
    use hideout_workbench::long::{DAMAGED_FIELD, DAMAGED_FILE};
    let w = world("lc-damaged");
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |_| {});
    let line = |a: &Service| long_prop(a, "wb-lc-damaged", "text");
    assert_eq!(line(&a), Value::Null);
    // A wrong field, in the engine's record or at the top: defaults for it, the rest is used.
    std::fs::write(
        w.data.join("workbench.toml"),
        "search_max_files = 'lots'\n[context.claude-agent]\nauto_compact = false\n",
    )
    .unwrap();
    assert_eq!(line(&a), json!(DAMAGED_FIELD));
    assert_eq!(long_prop(&a, "wb-lc-summarize", "value"), json!(false));
    assert_eq!(long_prop(&a, "wb-lc-max-files", "value"), json!("20,000"));
    let answer = page_event(&mut a, "wb-lc-max-files", json!("50,000"));
    assert!(answer.get("error").is_none(), "{answer}");
    assert_eq!(line(&a), Value::Null, "the save wrote the set cleanly");
    let t = toml_of(&w);
    assert_eq!(t["search_max_files"].as_integer(), Some(50_000));
    assert_eq!(
        t["context"]["claude-agent"]["auto_compact"].as_bool(),
        Some(false)
    );
    // A file that isn't TOML: all defaults, the line says the old file is kept; a save sets it
    // aside and starts a new one.
    std::fs::write(w.data.join("workbench.toml"), "engine_install = [\n").unwrap();
    assert_eq!(line(&a), json!(DAMAGED_FILE));
    assert_eq!(long_prop(&a, "wb-lc-summarize", "value"), json!(true));
    let answer = page_event(&mut a, "wb-lc-summarize", json!(false));
    assert!(answer.get("error").is_none(), "{answer}");
    assert_eq!(line(&a), Value::Null);
    let aside: Vec<_> = std::fs::read_dir(&w.data)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("unreadable"))
        .collect();
    assert_eq!(aside.len(), 1);
    // The page keeps saying where the old file went.
    let said = long_prop(&a, "wb-lc-aside", "text");
    assert!(said.as_str().unwrap().contains("unreadable-"), "{said}");
    assert_eq!(
        std::fs::read(aside[0].path()).unwrap(),
        b"engine_install = [\n"
    );
    a.shutdown();
}

#[test]
fn a_press_is_saved_and_refused_values_and_unsaved_presses_say_so() {
    use hideout_workbench::long::{save_locked_words, SAVE_FAILED, STALE};
    let w = world("lc-press");
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |_| {});
    // Each control saves its own key.
    for (node, value) in [
        ("wb-lc-summarize", json!(false)),
        ("wb-lc-search", json!(false)),
        ("wb-lc-search", json!(true)),
        ("wb-lc-max-files", json!("100,000")),
        ("wb-lc-max-text", json!("500 MB")),
    ] {
        let r = page_event(&mut a, node, value);
        assert!(r.get("error").is_none(), "{node}: {r}");
    }
    let t = toml_of(&w);
    assert_eq!(
        t["context"]["claude-agent"]["auto_compact"].as_bool(),
        Some(false)
    );
    assert_eq!(t["project_search"].as_bool(), Some(true));
    assert_eq!(t["search_max_files"].as_integer(), Some(100_000));
    assert_eq!(t["search_max_text_mb"].as_integer(), Some(500));
    assert_eq!(long_prop(&a, "wb-lc-max-files", "value"), json!("100,000"));
    // A value the box doesn't offer, and a toggle given words, are not saved.
    for (node, value) in [
        ("wb-lc-max-files", json!("7")),
        ("wb-lc-max-text", json!("2 GB")),
        ("wb-lc-search", json!("on")),
    ] {
        let r = page_event(&mut a, node, value);
        assert_eq!(r["error"]["data"]["reason"], STALE, "{node}: {r}");
    }
    let r = page_event(&mut a, "wb-lc-nothing", json!(true));
    assert!(r.get("error").is_some(), "{r}");
    assert_eq!(toml_of(&w)["search_max_text_mb"].as_integer(), Some(500));
    // A target that can't be replaced: refused with the page's line, which says what to do, the
    // file as it was.
    let file = w.data.join("workbench.toml");
    let before = std::fs::read_to_string(&file).unwrap();
    let writable = std::fs::metadata(&file).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(&file, locked).unwrap();
    let r = page_event(&mut a, "wb-lc-summarize", json!(true));
    std::fs::set_permissions(&file, writable).unwrap();
    let reason = r["error"]["data"]["reason"].as_str().unwrap_or_default();
    // Read-only: the next step is to clear it, and the path says where.
    assert_eq!(reason, save_locked_words(&file), "{r}");
    assert!(reason.contains("Read-only") && reason.contains("workbench.toml"));
    assert!(SAVE_FAILED.contains("try again") && !reason.contains("drive has space"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    assert_eq!(long_prop(&a, "wb-lc-summarize", "value"), json!(false));
    a.shutdown();
}

/// What one conversation's engine says `DISABLE_AUTO_COMPACT` is: `1` or `-` (not set).
fn compaction_var(a: &mut Service, w: &World) -> String {
    let id = send_new(a, w, "env");
    until(a, "the reply", |a| turn_ended(a, &id, 0));
    let text = reply(a, &id, 0);
    text.split(' ')
        .find_map(|kv| kv.strip_prefix("DISABLE_AUTO_COMPACT="))
        .unwrap_or_else(|| panic!("no variable in {text:?}"))
        .to_string()
}

#[test]
fn a_summarize_press_reaches_the_next_engine_start_in_the_same_run() {
    let w = world("lc-summarize");
    let sc = scenario(vec![vec![Step::EchoEnv(vec![
        "DISABLE_AUTO_COMPACT".to_string()
    ])]]);
    let mut a = app_with(&w, "sc", &sc, None, |_| {});
    assert_eq!(compaction_var(&mut a, &w), "-", "on at first run");
    let r = page_event(&mut a, "wb-lc-summarize", json!(false));
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(compaction_var(&mut a, &w), "1", "off: the next start");
    let r = page_event(&mut a, "wb-lc-summarize", json!(true));
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(compaction_var(&mut a, &w), "-", "on again, no restart");
    a.shutdown();
}

#[test]
fn turning_search_on_or_off_reaches_the_next_engine_start_without_a_restart() {
    let w = world("lc-search");
    let exe = w.root.join("thicket.exe");
    std::fs::write(&exe, b"x").unwrap();
    std::fs::write(
        w.data.join("workbench.toml"),
        format!(
            "project_search = false\nsearch_command = '{}'\n",
            exe.display()
        ),
    )
    .unwrap();
    let sc = Scenario {
        echo_request: true,
        ..scenario(vec![])
    };
    // One setup for the whole run: the search handle is made once, as the app does at start.
    let mut setup = setup_for(&w, "sc", &sc);
    setup.search = Some(Search::new(&w.data, None, None));
    let setup = Arc::new(setup);
    let pause = w.data.join("search").join("pause.json");
    assert_eq!(
        mcp_servers_via(&w, setup.clone()),
        json!([]),
        "off at start"
    );
    assert!(pause.exists(), "the pause file is written with search off");

    // The page turns it on (another app over the same folder stands for the page's press).
    let mut page = app_with(&w, "sc2", &sc, None, |_| {});
    let r = page_event(&mut page, "wb-lc-search", json!(true));
    assert!(r.get("error").is_none(), "{r}");
    page.shutdown();
    let got = mcp_servers_via(&w, setup.clone());
    assert_eq!(got.as_array().map(Vec::len), Some(1), "{got}");
    assert_eq!(got[0]["name"], "project-search");
    // The caps the page saved are the ones the tool is told.
    let mut page = app_with(&w, "sc3", &sc, None, |_| {});
    page_event(&mut page, "wb-lc-max-files", json!("5,000"));
    page_event(&mut page, "wb-lc-max-text", json!("50 MB"));
    page.shutdown();
    let got = mcp_servers_via(&w, setup.clone());
    let args: Vec<String> = serde_json::from_value(got[0]["args"].clone()).unwrap();
    let after = |flag: &str| {
        let at = args.iter().position(|a| a == flag).unwrap();
        args[at + 1].clone()
    };
    assert_eq!(after("--max-files"), "5000");
    assert_eq!(after("--max-text-mb"), "50");
    // And off again.
    let mut page = app_with(&w, "sc4", &sc, None, |_| {});
    page_event(&mut page, "wb-lc-search", json!(false));
    page.shutdown();
    assert_eq!(mcp_servers_via(&w, setup), json!([]), "off again");
    // Every other key the file had is still there.
    assert_eq!(
        toml_of(&w)["search_command"].as_str(),
        Some(exe.to_string_lossy().as_ref())
    );
}

#[test]
fn a_settings_file_that_cannot_be_read_means_search_off_at_engine_start() {
    let w = world("lc-unreadable");
    // The program is where Thicket installs it, so only the file decides.
    let lad = w.root.join("local-app-data");
    let exe = hideout_workbench::search::default_command(&lad);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"x").unwrap();
    let sc = Scenario {
        echo_request: true,
        ..scenario(vec![])
    };
    let mut setup = setup_for(&w, "sc", &sc);
    setup.search = Some(Search::new(&w.data, Some(lad), None));
    let setup = Arc::new(setup);
    let file = w.data.join("workbench.toml");
    let on = |s: &Arc<Setup>| mcp_servers_via(&w, s.clone()).as_array().map(Vec::len);
    assert_eq!(on(&setup), Some(1), "no file: on");
    std::fs::write(
        &file,
        "project_search = false
",
    )
    .unwrap();
    assert_eq!(on(&setup), Some(0), "set off: off");
    std::fs::write(
        &file,
        "project_search = [
",
    )
    .unwrap();
    assert_eq!(on(&setup), Some(0), "broken: off, not on");
    std::fs::write(&file, "#".repeat(70 * 1024)).unwrap();
    assert_eq!(on(&setup), Some(0), "over the cap: off");
    std::fs::write(
        &file,
        "search_max_files = 'many'
",
    )
    .unwrap();
    assert_eq!(on(&setup), Some(1), "one wrong key: the rest is used");
}

// ---------------------------------------------------------------------------------------------
// C4b: a toggle for each conversation folder, and each folder's state.

/// Puts one conversation in each of `folders` (the last one most recently active) into the
/// store at `w.data`, so the page lists them.
fn conversations_in(w: &World, folders: &[String]) {
    let (mut store, _) = Store::open(&w.data);
    for (n, folder) in folders.iter().enumerate() {
        store
            .put(hideout_workbench::store::Entry {
                id: format!("{:032x}", n + 1),
                title: format!("Chat {n}"),
                title_from: hideout_workbench::store::TitleFrom::Message,
                folder: folder.clone(),
                route: "local".into(),
                engine: "claude-agent".into(),
                engine_version: "1".into(),
                model: hideout_workbench::store::ModelPin {
                    pin: None,
                    name: "Qwen".into(),
                },
                session: None,
                user_mode: None,
                created: 1_000 + n as u64,
                last_active: 1_000 + n as u64,
                memory: Default::default(),
                role: None,
                ws: None,
            })
            .unwrap();
    }
}

/// The search program, where Thicket installs it, for a `Setup` that lives through the test.
fn search_in(w: &World) -> Search {
    let lad = w.root.join("local-app-data");
    let exe = hideout_workbench::search::default_command(&lad);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"x").unwrap();
    Search::new(&w.data, Some(lad), None)
}

/// The folder toggles on the page: `(id, label, value)`, top to bottom.
fn folder_toggles(a: &Service) -> Vec<(String, String, bool)> {
    fn walk(n: &Value, out: &mut Vec<(String, String, bool)>) {
        let id = n["id"].as_str().unwrap_or_default();
        if id.starts_with("wb-lc-f-") && n["type"] == "toggle" {
            out.push((
                id.into(),
                n["props"]["label"].as_str().unwrap().into(),
                n["props"]["value"].as_bool().unwrap(),
            ));
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(&a.page_tree(), &mut out);
    out
}

fn folder_id(folder: &str) -> String {
    format!("wb-lc-f-{}", hideout_workbench::folders::folder_key(folder))
}

fn write_status(w: &World, folder: &str, status: Value) {
    let dir = w
        .data
        .join("search")
        .join("index")
        .join(hideout_workbench::folders::folder_key(folder));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("status.json"), status.to_string()).unwrap();
}

#[test]
fn each_folder_has_a_toggle_that_saves_project_search_off_and_reaches_the_next_start() {
    let w = world("c4b-toggle");
    let den = w.den.display().to_string();
    let other = w.root.join("other project").display().to_string();
    let third = w.root.join("third").display().to_string();
    conversations_in(&w, &[third.clone(), other.clone(), den.clone()]);
    let sc = Scenario {
        echo_request: true,
        ..scenario(vec![])
    };
    // One setup for the whole run, as the app has: later starts read the file again.
    let mut setup = setup_for(&w, "sc", &sc);
    setup.search = Some(search_in(&w));
    let setup = Arc::new(setup);
    let mut a = app_with(&w, "sc-page", &sc, None, |s| s.search = Some(search_in(&w)));

    // Most recently active first; every folder on; each toggle named by its folder.
    let t = folder_toggles(&a);
    let want: Vec<(String, bool)> = [&den, &other, &third]
        .iter()
        .map(|f| (hideout_workbench::folders::label(f), true))
        .collect();
    assert_eq!(
        t.iter()
            .map(|(_, l, v)| (l.clone(), *v))
            .collect::<Vec<_>>(),
        want
    );
    let got = mcp_servers_via(&w, setup.clone());
    assert_eq!(
        got.as_array().map(Vec::len),
        Some(1),
        "search on for the folder"
    );

    // Off for the folder the next start is in: saved by its full path, other keys kept.
    std::fs::write(
        w.data.join("workbench.toml"),
        "search_max_files = 35000\nengine_install = 'keep me'\n",
    )
    .unwrap();
    let r = page_event(&mut a, &folder_id(&den), json!(false));
    assert!(r.get("error").is_none(), "{r}");
    let t = toml_of(&w);
    assert_eq!(t["project_search_off"].as_array().unwrap().len(), 1);
    assert_eq!(t["project_search_off"][0].as_str(), Some(den.as_str()));
    assert_eq!(t["search_max_files"].as_integer(), Some(35_000));
    assert_eq!(t["engine_install"].as_str(), Some("keep me"));
    assert_eq!(
        folder_toggles(&a).iter().map(|t| t.2).collect::<Vec<_>>(),
        [false, true, true]
    );
    assert_eq!(
        mcp_servers_via(&w, setup.clone()),
        json!([]),
        "no restart: this folder gets no search at its next start"
    );
    // Pressing it again changes nothing; another folder off leaves this one as it is.
    let r = page_event(&mut a, &folder_id(&other), json!(false));
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        toml_of(&w)["project_search_off"].as_array().unwrap().len(),
        2
    );
    // On again, however the file spelled it by hand.
    std::fs::write(
        w.data.join("workbench.toml"),
        format!(
            "project_search_off = [{:?}, {:?}]\n",
            den.to_uppercase().replace('\\', "/") + "/",
            "Z:\\Elsewhere"
        ),
    )
    .unwrap();
    assert!(
        !folder_toggles(&a)[0].2,
        "a hand spelling is the same folder"
    );
    let r = page_event(&mut a, &folder_id(&den), json!(true));
    assert!(r.get("error").is_none(), "{r}");
    let t = toml_of(&w);
    assert_eq!(
        t["project_search_off"].as_array().unwrap(),
        &[toml::Value::String("Z:\\Elsewhere".into())],
        "only this folder's entries went"
    );
    assert_eq!(
        mcp_servers_via(&w, setup).as_array().map(Vec::len),
        Some(1),
        "on again at the next start, no restart"
    );
    a.shutdown();
}

#[test]
fn a_stale_press_on_a_folder_redraws_and_says_pick_again() {
    use hideout_workbench::long::{LIST_CHANGED, STALE};
    let w = world("c4b-stale");
    let (a_dir, drive) = (w.root.join("a").display().to_string(), "D:\\".to_string());
    conversations_in(&w, &[drive.clone(), a_dir.clone()]);
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search_in(&w))
    });
    // A drive is never searched: no toggle for it, so a press on its id is stale.
    let ids: Vec<_> = folder_toggles(&a).into_iter().map(|t| t.0).collect();
    assert_eq!(ids, [folder_id(&a_dir)]);
    for node in [
        folder_id(&drive),
        folder_id("C:\\not\\a\\conversation"),
        "wb-lc-f-more".into(),
    ] {
        let r = page_event(&mut a, &node, json!(false));
        assert_eq!(r["error"]["data"]["reason"], LIST_CHANGED, "{node}: {r}");
    }
    // A press that isn't a switch is not saved either.
    let r = page_event(&mut a, &folder_id(&a_dir), json!("off"));
    assert_eq!(r["error"]["data"]["reason"], STALE, "{r}");
    assert!(
        !w.data.join("workbench.toml").exists(),
        "nothing was written"
    );
    a.shutdown();
}

#[test]
fn a_locked_file_refuses_a_folder_press_with_the_locked_words_and_puts_it_back() {
    use hideout_workbench::long::save_locked_words;
    let w = world("c4b-locked");
    let dir = w.root.join("proj").display().to_string();
    conversations_in(&w, std::slice::from_ref(&dir));
    std::fs::write(w.data.join("workbench.toml"), "search_max_files = 9000\n").unwrap();
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search_in(&w))
    });
    let file = w.data.join("workbench.toml");
    let writable = std::fs::metadata(&file).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(&file, locked).unwrap();
    let r = page_event(&mut a, &folder_id(&dir), json!(false));
    std::fs::set_permissions(&file, writable).unwrap();
    assert_eq!(
        r["error"]["data"]["reason"],
        save_locked_words(&file).as_str(),
        "{r}"
    );
    assert!(!std::fs::read_to_string(&file)
        .unwrap()
        .contains("project_search_off"));
    assert!(
        folder_toggles(&a)[0].2,
        "still on: the page draws what the file says"
    );
    a.shutdown();
}

#[test]
fn a_folders_state_is_read_when_the_page_is_drawn_and_untrusted_words_are_cleaned() {
    use hideout_workbench::long::{FOLDER_ERROR, FOLDER_READING};
    let w = world("c4b-status");
    let names: Vec<String> = [
        "ready", "files", "text", "broad", "reading", "error", "older", "paused", "evil",
    ]
    .iter()
    .map(|n| w.root.join(n).display().to_string())
    .collect();
    let evil = format!("{}\\<i>x</i>\u{202E}\u{7}**", w.root.join("evil").display());
    let mut folders = names.clone();
    folders[8] = evil.clone();
    conversations_in(&w, &folders);
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search_in(&w))
    });
    let line = |a: &Service, f: &str| long_prop(a, &format!("{}-line", folder_id(f)), "text");
    // No status files: nothing under any folder.
    for f in &folders {
        assert_eq!(line(&a, f), Value::Null, "{f}");
    }
    let st = |state: &str, why: &str, limit: u64, line: &str, f: &str| json!({"state": state, "why": why, "limit": limit, "line": line, "folder": f});
    write_status(&w, &folders[0], st("ready", "", 0, "", &folders[0]));
    write_status(
        &w,
        &folders[1],
        st("off", "files", 20_000, "own words", &folders[1]),
    );
    write_status(
        &w,
        &folders[2],
        st("off", "text", 200, "own words", &folders[2]),
    );
    write_status(&w, &folders[4], st("building", "", 0, "", &folders[4]));
    write_status(
        &w,
        &folders[5],
        st("error", "", 0, "own words", &folders[5]),
    );
    write_status(
        &w,
        &folders[6],
        st("off", "", 0, "Older program words.", &folders[6]),
    );
    write_status(
        &w,
        &folders[7],
        st("paused", "", 0, "Search is paused", &folders[7]),
    );
    // A hostile program line and a status that belongs to another folder.
    write_status(
        &w,
        &evil,
        st(
            "off",
            "",
            0,
            &format!("<b>{}</b>\u{0}\u{202E}", "x".repeat(500)),
            &evil,
        ),
    );
    write_status(
        &w,
        &folders[3],
        st("off", "files", 20_000, "x", "C:\\somewhere\\else"),
    );
    assert_eq!(line(&a, &folders[0]), Value::Null);
    assert_eq!(
        line(&a, &folders[1]),
        json!(hideout_workbench::long::over_files_words(20_000))
    );
    assert_eq!(
        line(&a, &folders[2]),
        json!(hideout_workbench::long::over_text_words(200))
    );
    assert_eq!(
        line(&a, &folders[3]),
        Value::Null,
        "not this folder's status"
    );
    assert_eq!(line(&a, &folders[4]), json!(FOLDER_READING));
    assert_eq!(line(&a, &folders[5]), json!(FOLDER_ERROR));
    // An older program (no reason given): the app's words, not the program's.
    assert_eq!(
        line(&a, &folders[6]),
        json!(hideout_workbench::long::OFF_NO_REASON)
    );
    assert_eq!(line(&a, &folders[7]), Value::Null);
    // The hostile line never reaches the page.
    assert_eq!(
        line(&a, &evil),
        json!(hideout_workbench::long::OFF_NO_REASON)
    );
    let labels: Vec<String> = folder_toggles(&a).into_iter().map(|t| t.1).collect();
    assert!(
        labels
            .iter()
            .all(|l| !l.chars().any(|c| c.is_control() || c == '\u{202E}')),
        "{labels:?}"
    );
    assert!(labels.iter().all(|l| l.chars().count() <= 70), "{labels:?}");
    // Raising the limit makes the old "raise it" line go (the next start reads the new one).
    let r = page_event(&mut a, "wb-lc-max-files", json!("50,000"));
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(line(&a, &folders[1]), Value::Null);
    assert_eq!(
        line(&a, &folders[2]),
        json!(hideout_workbench::long::over_text_words(200))
    );
    // A folder turned off shows no line; turning search off hides the folders altogether.
    let r = page_event(&mut a, &folder_id(&folders[5]), json!(false));
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(line(&a, &folders[5]), Value::Null);
    let r = page_event(&mut a, "wb-lc-search", json!(false));
    assert!(r.get("error").is_none(), "{r}");
    assert!(folder_toggles(&a).is_empty());
    assert!(!long_ids(&a).iter().any(|i| i == "wb-lc-folders-title"));
    a.shutdown();
}

#[test]
fn twelve_folders_show_ten_and_the_rest_keep_their_own_setting() {
    let w = world("c4b-twelve");
    let folders: Vec<String> = (0..12)
        .map(|i| w.root.join(format!("p{i:02}")).display().to_string())
        .collect();
    conversations_in(&w, &folders);
    // The two oldest conversations' folders are off by the file.
    let off = [&folders[0], &folders[1]];
    std::fs::write(
        w.data.join("workbench.toml"),
        format!("project_search_off = [{:?}, {:?}]\n", off[0], off[1]),
    )
    .unwrap();
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search_in(&w))
    });
    let t = folder_toggles(&a);
    assert_eq!(t.len(), 10);
    assert!(t[0].1.chars().count() <= 70);
    assert!(t[0].1.ends_with("p11") && t[9].1.ends_with("p02"), "{t:?}");
    assert_eq!(
        long_prop(&a, "wb-lc-f-more", "text"),
        json!("2 more folders, used less recently, keep their own setting. Start a conversation in one to list it here.")
    );
    let r = page_event(&mut a, &t[0].0, json!(false));
    assert!(r.get("error").is_none(), "{r}");
    let saved = toml_of(&w);
    let list: Vec<&str> = saved["project_search_off"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        list,
        [
            folders[0].as_str(),
            folders[1].as_str(),
            folders[11].as_str()
        ],
        "the unshown two are kept"
    );
    a.shutdown();
}

#[test]
fn folders_that_differ_only_in_case_are_one_row_and_a_hand_entry_in_another_case_turns_search_off()
{
    let w = world("c4b-case");
    let (upper, lower) = ("C:\\Ärger", "c:\\ärger");
    // Two conversations in what NTFS holds as one folder: one row, one id.
    conversations_in(&w, &[upper.to_string(), lower.to_string()]);
    // A hand-written entry in yet another case matches it, for the toggle and for the engine.
    std::fs::write(
        w.data.join("workbench.toml"),
        "project_search_off = ['C:\\ÄRGER\\']\n",
    )
    .unwrap();
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search_in(&w))
    });
    let t = folder_toggles(&a);
    assert_eq!(t.len(), 1, "{t:?}");
    assert!(!t[0].2, "off by the hand entry");
    let r = page_event(&mut a, &t[0].0, json!(true));
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        toml_of(&w)["project_search_off"].as_array().map(Vec::len),
        Some(0),
        "the hand spelling went"
    );
    // The same rule in the setup the engine start uses.
    let off = hideout_workbench::search::SearchSettings {
        off_folders: vec!["C:\\ÄRGER".into()],
        ..Default::default()
    };
    let setup = search_for(&w, off).setup().expect("search is offered");
    assert!(setup.server_for(std::path::Path::new(lower)).is_none());
    a.shutdown();
}

#[test]
fn damaged_status_files_never_stop_the_page_or_an_engine_start() {
    let w = world("c4b-damaged-status");
    let den = w.den.display().to_string();
    let others: Vec<String> = (0..9)
        .map(|i| w.root.join(format!("f{i}")).display().to_string())
        .collect();
    let mut folders = vec![den.clone()];
    folders.extend(others.clone());
    conversations_in(&w, &folders);
    let status_path = |f: &str| {
        let dir = w
            .data
            .join("search")
            .join("index")
            .join(hideout_workbench::folders::folder_key(f));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("status.json")
    };
    let good = |f: &str| json!({"state": "off", "why": "files", "limit": 20_000, "folder": f});
    let big = format!("{}{}", good(&others[0]), " ".repeat(70 * 1024));
    let long_line = json!({"state": "off", "line": "x".repeat(1 << 20), "folder": others[3]});
    let wrong_types =
        json!({"state": 5, "why": ["a"], "limit": "20000", "line": 7, "folder": others[4]});
    let negative = json!({"state": "off", "why": "files", "limit": -1, "folder": others[5]});
    let fraction = json!({"state": "off", "why": "text", "limit": 1.5, "folder": others[6]});
    for (f, bytes) in [
        (&others[0], big.into_bytes()),
        (&others[1], b"{ not json".to_vec()),
        (&others[2], b"[1, 2]".to_vec()),
        (&others[3], long_line.to_string().into_bytes()),
        (&others[4], wrong_types.to_string().into_bytes()),
        (&others[5], negative.to_string().into_bytes()),
        (&others[6], fraction.to_string().into_bytes()),
        (&den, good("C:\\Elsewhere").to_string().into_bytes()),
    ] {
        std::fs::write(status_path(f), bytes).unwrap();
    }
    // A link where a status file should be (skipped when this PC won't make one).
    let target = w.root.join("elsewhere.json");
    std::fs::write(&target, good(&others[7]).to_string()).unwrap();
    let link = status_path(&others[7]);
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_file(&target, &link);
    let sc = Scenario {
        echo_request: true,
        ..scenario(vec![])
    };
    let mut a = app_with(&w, "sc-page", &sc, None, |s| s.search = Some(search_in(&w)));
    // The page draws every folder; none of them says more than the app's own words.
    let t = folder_toggles(&a);
    assert_eq!(t.len(), 10, "{t:?}");
    for f in &folders {
        let said = long_prop(&a, &format!("{}-line", folder_id(f)), "text");
        if let Some(s) = said.as_str() {
            assert!(
                [
                    hideout_workbench::long::OFF_NO_REASON,
                    hideout_workbench::long::FOLDER_ERROR,
                    hideout_workbench::long::FOLDER_READING
                ]
                .contains(&s)
                    || s.starts_with("More than "),
                "{f}: {s:?}"
            );
        }
    }
    // Over 64 KiB, torn, not an object and a foreign folder say nothing.
    for f in [&others[0], &others[1], &others[2], &den] {
        assert_eq!(
            long_prop(&a, &format!("{}-line", folder_id(f)), "text"),
            Value::Null,
            "{f}"
        );
    }
    // An engine still starts, with the search tool, beside all of them.
    let mut setup = setup_for(&w, "sc", &sc);
    setup.search = Some(search_in(&w));
    let got = mcp_servers_via(&w, Arc::new(setup));
    assert_eq!(got.as_array().map(Vec::len), Some(1), "{got}");
    a.shutdown();
}

fn count_nodes(n: &Value, id: &str) -> usize {
    let own = usize::from(n["id"] == id);
    own + n["children"]
        .as_array()
        .map(|c| c.iter().map(|k| count_nodes(k, id)).sum())
        .unwrap_or(0)
}

#[test]
fn a_shorter_memory_than_everyday_shows_one_attention_line_through_the_app() {
    // The server loads 131072 where 262144 was asked (the fake's one fixed reading).
    let w = world("short-line");
    w.machine
        .loaded_context
        .store(131_072, std::sync::atomic::Ordering::SeqCst);
    let sc = scenario(vec![vec![chunk("One.")], vec![chunk("Two.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    let t = tree(&a, &id);
    let line = find(&t, "wb-memory-short").expect("the line");
    let words = line["props"]["text"].as_str().unwrap();
    assert!(
        words.starts_with("Started with a shorter memory, 131K,")
            && words.contains("To get 262K, close games")
            && words.contains("send your next message here"),
        "{words}"
    );
    assert_eq!(line["props"]["tone"], "attention");
    assert_eq!(count_nodes(&t, "wb-memory-short"), 1, "shown once");
    // A second message on the same engine starts nothing: still one line, the same words.
    send(&mut a, &id, "Again");
    until(&mut a, "the second reply", |a| turn_ended(a, &id, 1));
    let t = tree(&a, &id);
    assert_eq!(count_nodes(&t, "wb-memory-short"), 1);
    assert_eq!(
        find(&t, "wb-memory-short").unwrap()["props"]["text"].as_str(),
        Some(words)
    );
    a.shutdown();

    // At the everyday size there is no line.
    let w = world("no-short-line");
    let sc = scenario(vec![vec![chunk("One.")]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Hi");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    assert_eq!(count_nodes(&tree(&a, &id), "wb-memory-short"), 0);
    a.shutdown();
}

#[test]
fn the_search_line_names_the_game_or_the_toggle_and_keeps_today_s_words_without_the_reads() {
    use hideout_workbench::long::PAUSED_GAMING;
    let w = world("lc-say");
    let exe = w.root.join("thicket.exe");
    std::fs::write(&exe, b"x").unwrap();
    std::fs::write(
        w.data.join("workbench.toml"),
        format!("search_command = '{}'\n", exe.display()),
    )
    .unwrap();
    let search = Search::new(&w.data, None, None);
    let mut a = app_with(&w, "sc", &scenario(vec![]), None, |s| {
        s.search = Some(search)
    });
    let line = |a: &Service| long_prop(a, "wb-lc-search-state", "text");
    let told = |a: &mut Service, key: &str, value: Value| {
        hub(
            a,
            json!({"jsonrpc": "2.0", "method": "facts.changed",
                   "params": {"subscription": 1, "key": key, "value": value}}),
        );
    };
    let games = |a: &mut Service, check: &str, running: &[&str], aside: &[&str]| {
        told(
            a,
            "hub.gaming.games",
            json!({"check": check, "running": running, "set_aside": aside}),
        )
    };
    assert_eq!(line(&a), Value::Null);
    // Without a reading: today's words, and still held.
    fact(&mut a, "hub.gaming", true);
    assert_eq!(line(&a), json!(PAUSED_GAMING));
    // A game holds.
    told(&mut a, "hub.gaming.why", json!("game"));
    games(&mut a, "ok", &["Escape from Tarkov"], &[]);
    assert_eq!(
        line(&a),
        json!("Search is paused while Escape from Tarkov is running. It carries on by itself when the game closes, or choose \"I'm not gaming\" in the tray menu.")
    );
    games(&mut a, "ok", &["Escape from Tarkov", "Rust"], &[]);
    assert_eq!(
        line(&a),
        json!("Search is paused while Escape from Tarkov and Rust are running. It carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu.")
    );
    games(
        &mut a,
        "ok",
        &["Escape from Tarkov", "Rust", "Arc Raiders"],
        &[],
    );
    assert_eq!(
        line(&a),
        json!("Search is paused while Escape from Tarkov and 2 other games are running. It carries on by itself when the games close, or choose \"I'm not gaming\" in the tray menu.")
    );
    // The toggle holds.
    told(&mut a, "hub.gaming.why", json!("toggle"));
    assert_eq!(
        line(&a),
        json!("Search is paused because you turned on Gaming mode. It carries on by itself when you turn it off in the tray menu.")
    );
    // Not held (the user set the game aside, or the check can't say): no search line at all.
    fact(&mut a, "hub.gaming", false);
    told(&mut a, "hub.gaming.why", json!("not_gaming"));
    games(&mut a, "ok", &[], &["Escape from Tarkov"]);
    assert_eq!(line(&a), Value::Null);
    for check in ["checking", "unavailable"] {
        games(&mut a, check, &[], &[]);
        assert_eq!(line(&a), Value::Null, "{check} holds nothing");
    }
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// (#2117 slices 1 and 2) What waits, and a step that was running when Hideout closed.

fn tool_update(id: &str, title: &str, kind: &str, status: &str, extra: Value) -> Step {
    let mut u = json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "title": title,
                       "kind": kind, "status": status});
    for (k, v) in extra.as_object().into_iter().flatten() {
        u[k] = v.clone();
    }
    Step::Update(u)
}

fn diff_of(path: &Path) -> Value {
    json!({"content": [{"type": "diff", "path": path.display().to_string(), "oldText": null,
                        "newText": "hello\n"}]})
}

fn text_of(t: &Value, id: &str) -> String {
    let p = &find(t, id).unwrap_or_else(|| panic!("no node {id} in {t:#}"))["props"];
    p["text"]
        .as_str()
        .or_else(|| p["value"].as_str())
        .or_else(|| p["label"].as_str())
        .unwrap()
        .to_string()
}

fn walk<'a>(n: &'a Value, out: &mut Vec<&'a Value>) {
    out.push(n);
    for c in n["children"].as_array().into_iter().flatten() {
        walk(c, out);
    }
}

fn allow(a: &mut Service, id: &str, card: &str) {
    hub(a, event(id, &format!("{card}-o0"), "click", Value::Null));
}

fn running(a: &Service, id: &str, tool: &str) -> bool {
    a.conversation(id)
        .and_then(|c| c.thread.tool(tool).map(|t| t.running()))
        .unwrap_or(false)
}

/// Words nobody reads in an app for one person's PC.
const NEVER: [&str; 13] = [
    "module",
    "plugin",
    "hash",
    "grant",
    "provider",
    "runner",
    "vendor",
    "token",
    "sdk",
    "acp",
    "hub",
    "lm studio",
    "vram",
];

fn clean(text: &str) {
    let lower = text.to_lowercase();
    for w in NEVER {
        assert!(!lower.contains(w), "{w:?} in {text:?}");
    }
}

#[test]
fn the_row_says_what_waits_and_how_many() {
    let w = world("waits");
    let cmd = |id: &str, c: &str| {
        Step::Permission(json!({
            "toolCall": {"toolCallId": id, "title": format!("Run {c}"), "kind": "execute",
                         "rawInput": {"command": c}},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]}))
    };
    let plain = |id: &str, kind: &str, title: &str, path: &Path| {
        Step::Permission(json!({
            "toolCall": {"toolCallId": id, "title": title, "kind": kind,
                         "locations": [{"path": path.display().to_string()}]},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]}))
    };
    let other = Step::Permission(json!({
        "toolCall": {"toolCallId": "t-plan", "title": "Ready to code?", "kind": "switch_mode"},
        "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]}));
    let long = "echo ".to_string() + &"x".repeat(200);
    let one = |steps: Vec<Step>, name: &str| {
        let sc = scenario(vec![steps]);
        let mut a = app(&w, name, &sc, None);
        let id = send_new(&mut a, &w, "Go");
        until(&mut a, "the card", |a| waiting(a, &id));
        let said = mark(&a, &id);
        a.shutdown();
        said
    };
    assert_eq!(
        one(vec![edit_card(&w.den.join("hello.txt"))], "e").as_deref(),
        Some("Waits for you: change hello.txt")
    );
    assert_eq!(
        one(
            vec![plain("t-m", "move", "Move a.txt", &w.den.join("a.txt"))],
            "m"
        )
        .as_deref(),
        Some("Waits for you: move a.txt")
    );
    assert_eq!(
        one(
            vec![plain("t-d", "delete", "Delete a.txt", &w.den.join("a.txt"))],
            "d"
        )
        .as_deref(),
        Some("Waits for you: delete a.txt")
    );
    assert_eq!(
        one(vec![cmd("t-c", "npm test")], "c").as_deref(),
        Some("Waits for you: run npm test")
    );
    assert_eq!(
        one(vec![other], "p").as_deref(),
        Some("Waits for you: answer Claude")
    );
    // Cut to what the row can say, with an ellipsis, and it is still one line.
    let said = one(vec![cmd("t-c", &long)], "long").unwrap();
    assert!(said.starts_with("Waits for you: run echo xxx"), "{said}");
    assert!(said.ends_with('\u{2026}'), "{said}");
    assert!(said.chars().count() <= hideout_contract::children::SAID_CHARS);
    let sc = scenario(vec![vec![edit_card(&w.den.join("hello.txt"))]]);
    let mut a = app(&w, "two", &sc, None);
    let id = send_new(&mut a, &w, "Go");
    until(&mut a, "the card", |a| waiting(a, &id));
    // Stopping answers the card: the row has no words and no mark.
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| turn_ended(a, &id, 0));
    assert_eq!(mark(&a, &id), None);
    a.shutdown();
}

#[test]
fn a_file_card_says_where_the_change_goes_and_an_outside_path_is_attention() {
    let w = world("where");
    let sc = scenario(vec![vec![
        Step::Permission(json!({
            "toolCall": {"toolCallId": "t-in", "title": "Write", "kind": "edit",
                "content": [
                    {"type": "diff", "path": w.den.join("src").join("hello.txt").display().to_string(),
                     "oldText": null, "newText": "a"},
                    {"type": "diff", "path": w.den.join("src").join("a.txt").display().to_string(),
                     "oldText": null, "newText": "a"},
                    {"type": "diff", "path": w.den.join("b.txt").display().to_string(),
                     "oldText": null, "newText": "a"}]},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
        Step::Permission(json!({
            "toolCall": {"toolCallId": "t-out", "title": "Write", "kind": "edit",
                "content": [{"type": "diff", "path": "C:\\other\\x.txt", "oldText": null,
                             "newText": "a"}]},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
        Step::Permission(json!({
            "toolCall": {"toolCallId": "t-hid", "title": "Write", "kind": "edit",
                "content": [{"type": "diff", "path": w.den.join("a\u{202E}txt.exe").display().to_string(),
                             "oldText": null, "newText": "a"}]},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Go");
    until(&mut a, "the card", |a| waiting(a, &id));
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-0-where"),
        "In fox den \u{b7} src\\hello.txt and 2 more files"
    );
    allow(&mut a, &id, "t0-0");
    until(&mut a, "the second card", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.thread.waiting() > 0 && c.thread.turns[0].items.len() > 2)
    });
    let t = tree(&a, &id);
    let n = (0..6)
        .find(|n| {
            find(&t, &format!("t0-{n}-where"))
                .is_some_and(|w| w["props"]["text"].as_str().unwrap().starts_with("Outside"))
        })
        .expect("an outside card");
    assert_eq!(
        text_of(&t, &format!("t0-{n}-where")),
        "Outside fox den \u{b7} C:\\other\\x.txt"
    );
    assert_eq!(
        find(&t, &format!("t0-{n}-where")).unwrap()["props"]["tone"],
        "attention"
    );
    assert_eq!(
        mark(&a, &id).as_deref(),
        Some("Waits for you: change x.txt")
    );
    allow(&mut a, &id, &format!("t0-{n}"));
    until(&mut a, "the third card", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.thread.waiting() > 0 && c.thread.turns[0].items.len() > 4)
    });
    let t = tree(&a, &id);
    let m = (n + 1..10)
        .find(|m| find(&t, &format!("t0-{m}-where")).is_some())
        .expect("the third card");
    let said = text_of(&t, &format!("t0-{m}-where"));
    assert!(
        said.starts_with("In fox den \u{b7} a\\u{202E}txt.exe"),
        "{said}"
    );
    a.shutdown();
}

/// A reply with an Allowed step that never ended, Hideout closed, opened again.
fn open_step_world(name: &str, ask: impl Fn(&World) -> Vec<Step>) -> (World, Service, String) {
    open_step_after(name, ask, |_| {})
}

/// [`open_step_world`], with `after_close` run between the close and the reopening (what happens
/// to the files while Hideout closed), and the file check's result waited for.
fn open_step_after(
    name: &str,
    ask: impl Fn(&World) -> Vec<Step>,
    after_close: impl Fn(&World),
) -> (World, Service, String) {
    let (w, a, id, _) = open_step_full(name, ask, after_close);
    (w, a, id)
}

/// [`open_step_after`], and the scenario the engine plays (for a second reopening).
fn open_step_full(
    name: &str,
    ask: impl Fn(&World) -> Vec<Step>,
    after_close: impl Fn(&World),
) -> (World, Service, String, Scenario) {
    let w = world(name);
    let sc = scenario(vec![ask(&w)]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Do it");
    until(&mut a, "the card", |a| waiting(a, &id));
    allow(&mut a, &id, "t0-0");
    until(&mut a, "the step running", |a| running(a, &id, "t-write"));
    // The app stops without a word.
    drop(a);
    after_close(&w);
    let a = reopen(&w, &sc, &id);
    (w, a, id, sc)
}

/// The app again on `w`'s store, the conversation `id` opened, and the file check's result
/// waited for when the step is one it reads.
fn reopen(w: &World, sc: &Scenario, id: &str) -> Service {
    let mut a = app(w, "sc", sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    if find(&tree(&a, id), "t0-2-o-show").is_some() {
        until(&mut a, "the check", |a| {
            a.conversation(id)
                .is_some_and(|c| c.outcomes.contains_key("t-write"))
        });
    }
    a
}

fn file_steps(w: &World) -> Vec<Step> {
    let file = w.den.join("hello.txt");
    vec![
        edit_card(&file),
        tool_update(
            "t-write",
            "Write hello.txt",
            "edit",
            "in_progress",
            diff_of(&file),
        ),
        Step::Stall,
    ]
}

#[test]
fn a_change_running_at_the_close_reads_may_not_have_finished_with_show_file() {
    // The file is there, and is neither the change nor how it was before (it was not there).
    let (w, mut a, id) = open_step_after("open-file", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "something else").unwrap()
    });
    let t = tree(&a, &id);
    // Cards: 0 the card, 1 "answer: a1", 2 the step's line.
    assert_eq!(
        text_of(&t, "t0-2"),
        "May not have finished: Changes to hello.txt"
    );
    assert_eq!(find(&t, "t0-2").unwrap()["props"]["tone"], "attention");
    for bad in ["(failed)", "Done", "Didn't happen"] {
        assert!(!text_of(&t, "t0-2").contains(bad));
    }
    assert!(!text_of(&t, "t0-2").trim().is_empty());
    // Show file and Check again, no Undo.
    let show = find(&t, "t0-2-o-show").expect("Show file");
    assert_eq!(show["type"], "button");
    assert_eq!(show["props"]["label"], "Show file");
    assert_eq!(
        find(&t, "t0-2-o-check").unwrap()["props"]["label"],
        "Check again"
    );
    for no in ["t0-2-o-undo", "t0-2-u-undo", "t0-2-o-folder"] {
        assert!(find(&t, no).is_none(), "{no}");
    }
    // The card keeps what it was: Allow was chosen.
    assert_eq!(text_of(&t, "t0-0-answer"), "You chose Allow.");
    assert_eq!(text_of(&t, "t0-0-title"), "Write hello.txt");
    // The turn's line.
    assert_eq!(
        text_of(&t, "t0-closed"),
        "Hideout closed during this reply, while a change was running, so it may not have \
         finished. Send a message to continue. The conversation is kept."
    );
    // Nothing ran: the file is as it was left and the engine isn't back. The list shows no
    // mark for this step yet: that mark is later work (plan section 1.9), not decided absent.
    let kept = || std::fs::read_to_string(w.den.join("hello.txt")).unwrap();
    assert_eq!(kept(), "something else");
    assert_eq!(phase(&a, &id), Some(Phase::Closed));
    assert_eq!(mark(&a, &id), None);

    // Show file opens Explorer on the file and says nothing more.
    let seen = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let log = seen.clone();
    a.set_reveal(Arc::new(move |p: &Path| {
        log.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    let out = hub(&mut a, event(&id, "t0-2-o-show", "click", Value::Null));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    until(&mut a, "Show file", |_| !seen.lock().unwrap().is_empty());
    assert_eq!(*seen.lock().unwrap(), vec![w.den.join("hello.txt")]);
    // The line that says what to do next stays.
    assert_eq!(
        text_of(&tree(&a, &id), "t0-2-o-line"),
        "Hideout closed while this change was running, and hello.txt matches neither how it \
         was before nor the change. Press Show file to check it."
    );
    // When Explorer won't open, the line says what to open by hand: live, attention.
    a.set_reveal(Arc::new(|_: &Path| Err(io::Error::other("no"))));
    hub(&mut a, event(&id, "t0-2-o-show", "click", Value::Null));
    until(&mut a, "the failure line", |a| {
        text_of(&tree(a, &id), "t0-2-o-line").starts_with("Couldn't")
    });
    let t = tree(&a, &id);
    let line = find(&t, "t0-2-o-line").expect("the line");
    assert_eq!(
        line["props"]["value"],
        format!(
            "Couldn't open File Explorer. Open {} yourself to check it.",
            // The line cuts a long path in the middle; the scratch path's length varies.
            hideout_workbench::outcome::shown_path(&w.den.join("hello.txt"))
        )
    );
    assert_eq!(line["props"]["live"], true);
    assert_eq!(line["props"]["tone"], "attention");
    assert_eq!(
        find(&t, "t0-2-o-show").unwrap()["props"]["focus_after"],
        "t0-2-o-line"
    );

    // Opened again, twice: nothing runs, nothing is written (R6).
    let before = lines(&a, &id).len();
    for _ in 0..2 {
        hub(
            &mut a,
            json!({"jsonrpc": "2.0", "method": "ui.visibility",
                           "params": {"panel": format!("{PANEL}.{id}"), "state": "closed"}}),
        );
        hub(
            &mut a,
            call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
        );
    }
    assert_eq!(lines(&a, &id).len(), before, "opening writes nothing more");
    assert_eq!(
        lines(&a, &id)
            .iter()
            .filter(|l| l["kind"] == "turn_end")
            .count(),
        1
    );
    assert_eq!(phase(&a, &id), Some(Phase::Closed));
    assert_eq!(kept(), "something else");
    assert_eq!(
        text_of(&tree(&a, &id), "t0-2"),
        "May not have finished: Changes to hello.txt"
    );
}

#[test]
fn a_command_running_at_the_close_reads_may_not_have_finished_with_show_folder() {
    let (w, a, id) = open_step_world("open-cmd", |_| {
        vec![
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t-write", "title": "Run npm test", "kind": "execute",
                             "rawInput": {"command": "npm test"}},
                "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
            tool_update(
                "t-write",
                "Run npm test",
                "execute",
                "in_progress",
                json!({}),
            ),
            Step::Stall,
        ]
    });
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "May not have finished: Run npm test");
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this command was running in fox den, so it may not have \
         finished. Hideout can't check what a command changed. Press Show folder to look."
    );
    // Nothing was pressed: the line is read, not announced.
    assert_eq!(find(&t, "t0-2-o-line").unwrap()["props"]["live"], false);
    assert_eq!(
        find(&t, "t0-2-o-folder").unwrap()["props"]["label"],
        "Show folder"
    );
    assert!(find(&t, "t0-2-o-show").is_none());
    assert!(find(&t, "t0-2-o-check").is_none());
    assert_eq!(
        text_of(&t, "t0-closed"),
        "Hideout closed during this reply, while a change was running, so it may not have \
         finished. Send a message to continue. The conversation is kept."
    );
    // Show folder asks for the conversation's folder, off the page's thread.
    let seen = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let log = seen.clone();
    let mut a = a.with_show_folder(Arc::new(move |p: &Path| {
        log.lock().unwrap().push(p.to_path_buf());
        hideout_workbench::service::Shown::Opened
    }));
    hub(&mut a, event(&id, "t0-2-o-folder", "click", Value::Null));
    until(&mut a, "Show folder", |_| !seen.lock().unwrap().is_empty());
    assert_eq!(*seen.lock().unwrap(), vec![w.den.clone()]);
}

#[test]
fn a_read_only_step_running_at_the_close_stopped_quietly() {
    let (_w, a, id) = open_step_world("open-read", |w| {
        vec![
            edit_card(&w.den.join("hello.txt")),
            tool_update(
                "t-write",
                "Read notes.txt",
                "read",
                "in_progress",
                json!({}),
            ),
            Step::Stall,
        ]
    });
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2"),
        "Stopped when Hideout closed: Read notes.txt"
    );
    assert_eq!(find(&t, "t0-2").unwrap()["props"]["tone"], "off");
    let mut all = Vec::new();
    walk(&t, &mut all);
    assert!(all
        .iter()
        .all(|n| !n["id"].as_str().unwrap_or_default().contains("-o-")));
    // Nothing that changes anything was open: today's words.
    assert_eq!(text_of(&t, "t0-closed"), INTERRUPTED_WORDS);
}

#[test]
fn two_open_changes_are_counted_and_an_unanswered_card_is_not_open() {
    let w = world("open-two");
    let (f, g) = (w.den.join("a.txt"), w.den.join("b.txt"));
    let sc = scenario(vec![vec![
        tool_update("t-1", "Write a.txt", "edit", "in_progress", diff_of(&f)),
        tool_update("t-2", "Write b.txt", "edit", "pending", diff_of(&g)),
        Step::Permission(json!({
            "toolCall": {"toolCallId": "t-3", "title": "Write c.txt", "kind": "edit",
                         "content": [{"type": "diff", "path": w.den.join("c.txt").display().to_string(),
                                      "oldText": null, "newText": "c"}]},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Do it");
    until(&mut a, "the card", |a| waiting(a, &id));
    drop(a);
    let mut a = app(&w, "sc", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-0"),
        "May not have finished: Changes to a.txt"
    );
    assert_eq!(
        text_of(&t, "t0-1"),
        "May not have finished: Changes to b.txt"
    );
    assert!(find(&t, "t0-0-o-show").is_some() && find(&t, "t0-1-o-show").is_some());
    assert_eq!(
        text_of(&t, "t0-closed"),
        "Hideout closed during this reply, while 2 changes were running, so they may not have \
         finished. Send a message to continue. The conversation is kept."
    );
    // The card nobody answered: Claude was told no, its words stay and it has no rows.
    assert_eq!(text_of(&t, "t0-2-title"), "Write c.txt");
    assert_eq!(text_of(&t, "t0-2-answer"), closed_before_answer("Claude"));
    assert!(find(&t, "t0-2-o-show").is_none());
}

#[test]
fn the_open_step_page_has_names_equal_to_what_is_shown_and_no_banned_words() {
    let (_w, a, id) = open_step_after("open-names", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "something else").unwrap()
    });
    let t = tree(&a, &id);
    let mut all = Vec::new();
    walk(&t, &mut all);
    let mut buttons = 0;
    for n in &all {
        let p = &n["props"];
        match n["type"].as_str().unwrap() {
            "button" => {
                buttons += 1;
                // The words on the button are its name: no other name is given.
                let label = p["label"].as_str().expect("a button has words");
                assert!(!label.trim().is_empty());
                for other in ["name", "aria_label", "accessible_name", "title"] {
                    assert!(p.get(other).is_none(), "{} has {other}", n["id"]);
                }
                clean(label);
            }
            "label" | "value" => {
                let text = p["text"].as_str().or_else(|| p["value"].as_str());
                if n["id"].as_str().unwrap().contains("-o-")
                    || n["id"] == "t0-2"
                    || n["id"] == "t0-closed"
                {
                    let text = text.expect("words");
                    assert!(!text.trim().is_empty(), "{}", n["id"]);
                    clean(text);
                }
            }
            _ => {}
        }
    }
    assert!(buttons > 0);
    // Words only a step with no "done" reading can have: never blank, never done.
    let title = text_of(&t, "t0-2");
    assert!(title.starts_with("May not have finished: "));
    assert!(!title.contains("(failed)") && !title.contains("Done"));
    // The state the page shows is the same one the transcript holds: no step end was invented.
    let l = lines(&a, &id);
    assert!(l.iter().all(|l| l["status"] != "completed"));
}

/// The open step's Show file press on `a`, until its line says something other than `was`.
fn press_show(a: &mut Service, id: &str, was: &str) -> String {
    hub(a, event(id, "t0-2-o-show", "click", Value::Null));
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        a.pump(Duration::from_millis(50));
        let said = text_of(&tree(a, id), "t0-2-o-line");
        if said != was || Instant::now() > end {
            return said;
        }
    }
}

/// A recorder for Show file.
fn recorder(a: &mut Service) -> Arc<Mutex<Vec<PathBuf>>> {
    let seen = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let log = seen.clone();
    a.set_reveal(Arc::new(move |p: &Path| {
        log.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    seen
}

fn edit_at(raw: &str) -> impl Fn(&World) -> Vec<Step> + '_ {
    move |_| {
        vec![
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t-write", "title": "Write", "kind": "edit",
                    "content": [{"type": "diff", "path": raw, "oldText": null, "newText": "x"}]},
                "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
            tool_update(
                "t-write",
                "Write",
                "edit",
                "in_progress",
                json!({"content": [{"type": "diff", "path": raw, "oldText": null, "newText": "x"}]}),
            ),
            Step::Stall,
        ]
    }
}

#[test]
fn show_file_refuses_network_and_device_paths_and_reads_nothing_of_them() {
    let nothing =
        "isn't on a drive of this PC, so Hideout won't open it. Open it yourself to check it.";
    for (name, raw) in [
        ("open-unc", r"\\server\share\x.txt"),
        ("open-dev", r"\\.\C:\x.txt"),
        ("open-rooted", r"\x.txt"),
    ] {
        let (_w, mut a, id) = open_step_world(name, edit_at(raw));
        let seen = recorder(&mut a);
        let said = press_show(&mut a, &id, "");
        assert!(said.ends_with(nothing), "{raw}: {said}");
        assert!(said.starts_with(raw), "{said}");
        assert!(seen.lock().unwrap().is_empty(), "{raw} was opened");
    }
}

#[test]
fn show_file_takes_a_relative_path_below_the_conversations_folder() {
    let (w, mut a, id) = open_step_world("open-rel", edit_at(r"src\x.txt"));
    std::fs::create_dir_all(w.den.join("src")).unwrap();
    std::fs::write(w.den.join("src").join("x.txt"), "x").unwrap();
    let seen = recorder(&mut a);
    hub(&mut a, event(&id, "t0-2-o-show", "click", Value::Null));
    until(&mut a, "Show file", |_| !seen.lock().unwrap().is_empty());
    assert_eq!(*seen.lock().unwrap(), vec![w.den.join("src").join("x.txt")]);
    // A path outside the project, on a drive of this PC, is still shown.
    let (w, mut a, id) = open_step_world("open-out", |w| {
        edit_at(&w.root.join("elsewhere.txt").display().to_string())(w)
    });
    std::fs::write(w.root.join("elsewhere.txt"), "x").unwrap();
    let seen = recorder(&mut a);
    hub(&mut a, event(&id, "t0-2-o-show", "click", Value::Null));
    until(&mut a, "Show file", |_| !seen.lock().unwrap().is_empty());
    assert_eq!(*seen.lock().unwrap(), vec![w.root.join("elsewhere.txt")]);
}

#[test]
fn show_file_says_when_the_file_and_its_folder_are_gone() {
    let (w, mut a, id) = open_step_world("open-gone", |w| {
        edit_at(
            &w.den
                .join("no")
                .join("such")
                .join("x.txt")
                .display()
                .to_string(),
        )(w)
    });
    let seen = recorder(&mut a);
    let was = text_of(&tree(&a, &id), "t0-2-o-line");
    let said = press_show(&mut a, &id, &was);
    assert_eq!(
        said,
        "x.txt isn't there now, and neither is its folder. Ask Claude to make it again if you need it."
    );
    assert!(seen.lock().unwrap().is_empty(), "Explorer was not tried");
    assert!(w.den.exists());
}

#[test]
fn a_move_shows_where_it_went_if_it_is_there_else_where_it_was() {
    let steps = |w: &World| {
        let (a, b) = (w.den.join("a.txt"), w.den.join("b.txt"));
        let locs = json!([{"path": a.display().to_string()}, {"path": b.display().to_string()}]);
        vec![
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t-write", "title": "Move a.txt to b.txt", "kind": "move",
                             "locations": locs},
                "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
            tool_update(
                "t-write",
                "Move a.txt to b.txt",
                "move",
                "in_progress",
                json!({"locations": locs}),
            ),
            Step::Stall,
        ]
    };
    let (w, mut a, id) = open_step_world("open-move", steps);
    assert_eq!(
        text_of(&tree(&a, &id), "t0-2"),
        "May not have finished: Move a.txt to b.txt"
    );
    std::fs::write(w.den.join("a.txt"), "x").unwrap();
    let seen = recorder(&mut a);
    hub(&mut a, event(&id, "t0-2-o-show", "click", Value::Null));
    until(&mut a, "Show file", |_| seen.lock().unwrap().len() == 1);
    assert_eq!(
        seen.lock().unwrap()[0],
        w.den.join("a.txt"),
        "only a is there"
    );
    std::fs::write(w.den.join("b.txt"), "x").unwrap();
    hub(&mut a, event(&id, "t0-2-o-show", "click", Value::Null));
    until(&mut a, "Show file", |_| seen.lock().unwrap().len() == 2);
    assert_eq!(seen.lock().unwrap()[1], w.den.join("b.txt"), "b is there");
}

#[test]
fn show_folder_failing_or_finding_nothing_says_so_with_the_next_step() {
    let cmd = |_: &World| {
        vec![
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t-write", "title": "Run npm test", "kind": "execute",
                             "rawInput": {"command": "npm test"}},
                "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
            tool_update(
                "t-write",
                "Run npm test",
                "execute",
                "in_progress",
                json!({}),
            ),
            Step::Stall,
        ]
    };
    for (name, shown, want) in [
        (
            "open-sf",
            hideout_workbench::service::Shown::Failed,
            "Couldn't open File Explorer. Open ",
        ),
        (
            "open-sg",
            hideout_workbench::service::Shown::Gone,
            "fox den isn't there now.",
        ),
    ] {
        let (_w, a, id) = open_step_world(name, cmd);
        let mut a = a.with_show_folder(Arc::new(move |_: &Path| shown));
        let was = text_of(&tree(&a, &id), "t0-2-o-line");
        hub(&mut a, event(&id, "t0-2-o-folder", "click", Value::Null));
        until(&mut a, "the line", |a| {
            text_of(&tree(a, &id), "t0-2-o-line") != was
        });
        let said = text_of(&tree(&a, &id), "t0-2-o-line");
        assert!(said.starts_with(want), "{said}");
        if name == "open-sf" {
            assert!(said.ends_with(" yourself to check it."), "{said}");
        }
    }
}

#[test]
fn the_row_note_never_splits_a_hidden_character_and_says_files_when_names_do_not_fit() {
    use hideout_workbench::outcome::{cut_middle, cut_safe};
    let s = format!("Waits for you: run {}\\u{{202E}}tail", "x".repeat(20));
    // Every cut length lands outside the written-out character.
    for max in 10..s.chars().count() {
        let cut = cut_safe(&s, max);
        assert!(cut.chars().count() <= max, "{cut}");
        assert!(
            !cut.contains("\\u{20") || cut.contains("\\u{202E}"),
            "{cut}"
        );
        assert!(!cut.ends_with("\\u") && !cut.ends_with("\\u{"), "{cut}");
    }
    let long = format!("C:\\dev\\{}\\keep-me.txt", "d".repeat(200));
    let cut = cut_middle(&long, 60);
    assert!(
        cut.chars().count() <= 60 && cut.ends_with("keep-me.txt") && cut.contains('\u{2026}'),
        "{cut}"
    );
}

// ---------------------------------------------------------------------------------------------
// (#2117 slice 3) The file check: what the page says once Hideout has read the target.

const DONE_LINE: &str = "Hideout closed while this change was running. It checked hello.txt \
                         afterwards: the change is there; Claude is told not to make it again.";
const UNKNOWN_LINE: &str = "Hideout closed while this change was running, and hello.txt matches \
                            neither how it was before nor the change. Press Show file to check it.";

/// The words, names and buttons of the open step's rows: no word the user doesn't know, every
/// button's name its visible text, no empty line.
fn sweep_open(t: &Value) {
    let mut all = Vec::new();
    walk(t, &mut all);
    for n in &all {
        let (id, p) = (n["id"].as_str().unwrap_or_default(), &n["props"]);
        match n["type"].as_str().unwrap_or_default() {
            "button" if id.contains("-o-") || id.contains("-u-") => {
                let label = p["label"].as_str().expect("a button has words");
                assert!(!label.trim().is_empty());
                for other in ["name", "aria_label", "accessible_name", "title"] {
                    assert!(p.get(other).is_none(), "{id} has {other}");
                }
                clean(label);
            }
            "label" | "value" if id.contains("-o-") || id == "t0-2" || id == "t0-closed" => {
                let text = p["text"].as_str().or_else(|| p["value"].as_str());
                let text = text.expect("words");
                assert!(!text.trim().is_empty(), "{id}");
                clean(text);
            }
            _ => {}
        }
    }
}

fn outcome_lines(a: &Service, id: &str) -> Vec<Value> {
    lines(a, id)
        .into_iter()
        .filter(|l| l["kind"] == "outcome")
        .collect()
}

fn order_of(t: &Value, id: &str) -> usize {
    let mut ids = Vec::new();
    ids_of(t, &mut ids);
    ids.iter()
        .position(|i| i == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

#[test]
fn a_change_that_is_there_says_done_offers_undo_and_undo_puts_the_file_back() {
    let (w, mut a, id) = open_step_after("chk-done", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap()
    });
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Changes to hello.txt");
    assert_eq!(find(&t, "t0-2").unwrap()["props"]["tone"], "off");
    let line = find(&t, "t0-2-o-line").unwrap();
    assert_eq!(line["props"]["value"], DONE_LINE);
    assert_eq!(line["props"]["tone"], "off");
    // Read on opening, not announced.
    assert_eq!(line["props"]["live"], false);
    assert_eq!(
        text_of(&t, "t0-closed"),
        "Hideout closed during this reply, while a change was running. The step below says \
         whether it finished. Send a message to continue. The conversation is kept."
    );
    // Show file, then Undo; no Check again.
    assert_eq!(text_of(&t, "t0-2-o-show"), "Show file");
    assert_eq!(text_of(&t, "t0-2-u-undo"), "Undo");
    assert!(find(&t, "t0-2-o-check").is_none());
    assert!(order_of(&t, "t0-2-o-show") < order_of(&t, "t0-2-u-undo"));
    sweep_open(&t);
    // One line in the transcript says what was found.
    let found = outcome_lines(&a, &id);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["state"], "done");
    assert_eq!(found[0]["dir"], "out");
    // Undo: the file was not there before, so it goes.
    hub(&mut a, event(&id, "t0-2-u-undo", "click", Value::Null));
    assert!(!w.den.join("hello.txt").exists());
    assert!(lines(&a, &id).iter().any(|l| l["kind"] == "undo"));
    assert_eq!(phase(&a, &id), Some(Phase::Closed));
}

#[test]
fn a_change_that_was_not_made_says_it_didnt_happen_with_show_file_only() {
    let (w, a, id) = open_step_world("chk-not", file_steps);
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Didn't happen: Changes to hello.txt");
    assert_eq!(find(&t, "t0-2").unwrap()["props"]["tone"], "off");
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed before this change was made. hello.txt is as it was before."
    );
    assert_eq!(find(&t, "t0-2-o-line").unwrap()["props"]["tone"], "off");
    assert_eq!(text_of(&t, "t0-2-o-show"), "Show file");
    for no in ["t0-2-o-check", "t0-2-u-undo", "t0-2-o-folder"] {
        assert!(find(&t, no).is_none(), "{no}");
    }
    sweep_open(&t);
    assert_eq!(outcome_lines(&a, &id)[0]["state"], "not_done");
    assert!(!w.den.join("hello.txt").exists());
}

#[test]
fn check_again_says_the_result_and_marks_a_repeat_and_done_brings_undo() {
    let (w, mut a, id) = open_step_after("chk-again", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "something else").unwrap()
    });
    assert_eq!(text_of(&tree(&a, &id), "t0-2-o-line"), UNKNOWN_LINE);
    assert!(find(&tree(&a, &id), "t0-2-u-undo").is_none());
    let was = lines(&a, &id).len();
    // Nothing changed: the line is replaced by the same words and a note, and announced.
    // On opening nothing is announced; the press says it is checking, and announces it.
    assert_eq!(
        find(&tree(&a, &id), "t0-2-o-line").unwrap()["props"]["live"],
        false
    );
    hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2-o-line"), "Checking hello.txt\u{2026}");
    assert_eq!(find(&t, "t0-2-o-line").unwrap()["props"]["live"], true);
    assert!(
        find(&t, "t0-2-o-check").is_none(),
        "no second press meanwhile"
    );
    let want = format!("{UNKNOWN_LINE} (checked again just now)");
    until(&mut a, "the line", |a| {
        text_of(&tree(a, &id), "t0-2-o-line") == want
    });
    let t = tree(&a, &id);
    assert_eq!(find(&t, "t0-2-o-line").unwrap()["props"]["live"], true);
    assert_eq!(
        find(&t, "t0-2-o-check").unwrap()["props"]["focus_after"],
        "t0-2-o-line"
    );
    assert_eq!(
        lines(&a, &id).len(),
        was,
        "an unchanged result writes nothing"
    );
    // The file is now the change: done, Undo is there, Check again is not.
    std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap();
    hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    until(&mut a, "done", |a| {
        text_of(&tree(a, &id), "t0-2-o-line") == DONE_LINE
    });
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Changes to hello.txt");
    assert_eq!(text_of(&t, "t0-2-u-undo"), "Undo");
    assert!(find(&t, "t0-2-o-check").is_none());
    // (#2117 slice 5) The result, and the line that ends the asking again about the step.
    assert_eq!(
        lines(&a, &id).len(),
        was + 2,
        "a changed result is one line, and the one that ends the asking again"
    );
    assert_eq!(
        guard_clears(&a, &id),
        [("t-write".to_string(), "done".to_string())]
    );
    let states: Vec<_> = outcome_lines(&a, &id)
        .iter()
        .map(|l| l["state"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(states, ["unknown", "done"]);
    sweep_open(&t);
    // A stale press of the button that went is refused, and nothing runs.
    let out = hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    assert!(answer(&out).get("error").is_some(), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(w.den.join("hello.txt")).unwrap(),
        "hello\n"
    );
}

#[test]
fn a_result_is_kept_and_reopening_runs_no_step_and_writes_nothing() {
    let (w, a, id, sc) = open_step_full("chk-parity", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap()
    });
    assert_eq!(text_of(&tree(&a, &id), "t0-2"), "Changes to hello.txt");
    drop(a);
    // The file goes while Hideout is closed again: the kept result is read, not made again.
    std::fs::remove_file(w.den.join("hello.txt")).unwrap();
    let mut a = reopen(&w, &sc, &id);
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Changes to hello.txt");
    assert_eq!(text_of(&t, "t0-2-o-line"), DONE_LINE);
    assert_eq!(outcome_lines(&a, &id).len(), 1);
    assert!(a.conversation(&id).unwrap().checking.is_empty());
    // Reopened twice more: nothing is written, nothing runs (R6).
    let before = lines(&a, &id).len();
    for _ in 0..2 {
        hub(
            &mut a,
            json!({"jsonrpc": "2.0", "method": "ui.visibility",
                   "params": {"panel": format!("{PANEL}.{id}"), "state": "closed"}}),
        );
        hub(
            &mut a,
            call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
        );
        a.pump(Duration::from_millis(100));
    }
    assert_eq!(lines(&a, &id).len(), before);
    assert_eq!(
        lines(&a, &id)
            .iter()
            .filter(|l| l["kind"] == "turn_end")
            .count(),
        1
    );
    assert_eq!(
        lines(&a, &id)
            .iter()
            .filter(|l| l["kind"] == "prompt")
            .count(),
        1
    );
    assert_eq!(phase(&a, &id), Some(Phase::Closed));
    assert!(!w.den.join("hello.txt").exists(), "nothing wrote the file");
}

fn move_steps(w: &World) -> Vec<Step> {
    let (a, b) = (w.den.join("a.txt"), w.den.join("b.txt"));
    let locs = json!([{"path": a.display().to_string()}, {"path": b.display().to_string()}]);
    vec![
        Step::Permission(json!({
            "toolCall": {"toolCallId": "t-write", "title": "Move a.txt to b.txt", "kind": "move",
                         "locations": locs},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
        tool_update(
            "t-write",
            "Move a.txt to b.txt",
            "move",
            "in_progress",
            json!({"locations": locs}),
        ),
        Step::Stall,
    ]
}

#[test]
fn a_move_is_checked_by_which_paths_exist() {
    // Done: a is gone, b is there.
    let (_w, a, id) = open_step_after("chk-mv-done", move_steps, |w| {
        std::fs::write(w.den.join("b.txt"), "x").unwrap()
    });
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Move a.txt to b.txt");
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this move was running. It checked afterwards: a.txt is now \
         b.txt; Claude is told not to move it again."
    );
    assert_eq!(text_of(&t, "t0-2-o-show"), "Show file");
    assert!(find(&t, "t0-2-o-check").is_none() && find(&t, "t0-2-u-undo").is_none());
    sweep_open(&t);
    // Not done: a is there, b is not.
    let (_w, a, id) = open_step_after("chk-mv-not", move_steps, |w| {
        std::fs::write(w.den.join("a.txt"), "x").unwrap()
    });
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Didn't happen: Move a.txt to b.txt");
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed before this move was made. a.txt is where it was."
    );
    assert!(find(&t, "t0-2-o-check").is_none());
    // Both there: unknown, with Show file and Check again.
    let (w, mut a, id) = open_step_after("chk-mv-both", move_steps, |w| {
        std::fs::write(w.den.join("a.txt"), "x").unwrap();
        std::fs::write(w.den.join("b.txt"), "x").unwrap();
    });
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2"),
        "May not have finished: Move a.txt to b.txt"
    );
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this move was running, and both a.txt and b.txt are there \
         now. Press Show file to check them."
    );
    assert_eq!(text_of(&t, "t0-2-o-check"), "Check again");
    sweep_open(&t);
    // The source goes: Check again now says done.
    std::fs::remove_file(w.den.join("a.txt")).unwrap();
    hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    until(&mut a, "done", |a| {
        text_of(&tree(a, &id), "t0-2").starts_with("Move a.txt")
    });
    assert!(w.den.join("b.txt").exists());
}

fn delete_steps(w: &World) -> Vec<Step> {
    let f = w.den.join("old.txt");
    std::fs::write(&f, "bye").unwrap();
    let locs = json!([{"path": f.display().to_string()}]);
    vec![
        Step::Permission(json!({
            "toolCall": {"toolCallId": "t-write", "title": "Delete old.txt", "kind": "delete",
                         "locations": locs},
            "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
        tool_update(
            "t-write",
            "Delete old.txt",
            "delete",
            "in_progress",
            json!({"locations": locs}),
        ),
        Step::Stall,
    ]
}

#[test]
fn a_delete_is_checked_by_whether_the_target_is_there() {
    // Done: gone. Undo is offered because a copy was kept, and puts it back.
    let (w, mut a, id) = open_step_after("chk-del-done", delete_steps, |w| {
        std::fs::remove_file(w.den.join("old.txt")).unwrap()
    });
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Delete old.txt");
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this was being deleted. It checked afterwards: old.txt is \
         gone; Claude is told not to delete it again."
    );
    assert!(find(&t, "t0-2-o-show").is_none() && find(&t, "t0-2-o-check").is_none());
    assert_eq!(text_of(&t, "t0-2-u-undo"), "Undo");
    sweep_open(&t);
    hub(&mut a, event(&id, "t0-2-u-undo", "click", Value::Null));
    assert_eq!(
        std::fs::read_to_string(w.den.join("old.txt")).unwrap(),
        "bye"
    );
    // Not done: still there, as it was.
    let (_w, a, id) = open_step_world("chk-del-not", delete_steps);
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Didn't happen: Delete old.txt");
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed before old.txt was deleted. It's still there."
    );
    assert_eq!(text_of(&t, "t0-2-o-show"), "Show file");
    assert!(find(&t, "t0-2-o-check").is_none() && find(&t, "t0-2-u-undo").is_none());
    // Unknown: there, but changed.
    let (_w, a, id) = open_step_after("chk-del-changed", delete_steps, |w| {
        std::fs::write(w.den.join("old.txt"), "someone's edit").unwrap()
    });
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "May not have finished: Delete old.txt");
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this was being deleted, and old.txt is there but has \
         changed. Press Show file to check it."
    );
    assert_eq!(text_of(&t, "t0-2-o-check"), "Check again");
    sweep_open(&t);
}

#[test]
fn a_command_is_never_checked() {
    let (_w, a, id) = open_step_world("chk-cmd", |_| {
        vec![
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t-write", "title": "Run npm test", "kind": "execute",
                             "rawInput": {"command": "npm test"}},
                "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
            tool_update(
                "t-write",
                "Run npm test",
                "execute",
                "in_progress",
                json!({}),
            ),
            Step::Stall,
        ]
    });
    // Give a check every chance to start: none does.
    let mut a = a;
    a.pump(Duration::from_millis(300));
    let t = tree(&a, &id);
    assert!(find(&t, "t0-2-o-check").is_none());
    assert_eq!(text_of(&t, "t0-2"), "May not have finished: Run npm test");
    assert!(a.conversation(&id).unwrap().outcomes.is_empty());
    assert!(a.conversation(&id).unwrap().checking.is_empty());
    assert!(outcome_lines(&a, &id).is_empty());
    // A press that names a check anyway is refused.
    let out = hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    assert!(answer(&out).get("error").is_some(), "{out:?}");
    assert!(outcome_lines(&a, &id).is_empty());
}

#[test]
fn a_path_off_this_pcs_drives_is_not_read_and_keeps_the_may_not_have_finished_words() {
    let (_w, a, id) = open_step_world("chk-unc", edit_at(r"\\server\share\x.txt"));
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2"),
        "May not have finished: Changes to x.txt"
    );
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this change was running, so it may not have finished. Press \
         Show file to check it."
    );
    // Nothing was read, so there is nothing to check again.
    assert!(find(&t, "t0-2-o-check").is_none());
}

/// A write over a file that was there (the copy from before is kept at the card).
fn overwrite_steps(w: &World) -> Vec<Step> {
    std::fs::write(w.den.join("hello.txt"), "old\n").unwrap();
    file_steps(w)
}

#[test]
fn a_file_that_is_gone_or_held_by_another_app_says_what_to_do_with_check_again() {
    // Gone: it was there before, it is not now. Check again only.
    let (w, mut a, id) = open_step_after("chk-gone", overwrite_steps, |w| {
        std::fs::remove_file(w.den.join("hello.txt")).unwrap()
    });
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2"),
        "May not have finished: Changes to hello.txt"
    );
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this change was running, and hello.txt isn't there now. Ask \
         Claude to make it again if you need it."
    );
    assert_eq!(text_of(&t, "t0-2-o-check"), "Check again");
    assert!(find(&t, "t0-2-o-show").is_none() && find(&t, "t0-2-u-undo").is_none());
    sweep_open(&t);
    // It comes back as it was: not done.
    std::fs::write(w.den.join("hello.txt"), "old\n").unwrap();
    hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    until(&mut a, "not done", |a| {
        text_of(&tree(a, &id), "t0-2").starts_with("Didn't happen")
    });
    // Held by another app: the reason and what to do.
    use std::os::windows::fs::OpenOptionsExt;
    let held = Mutex::new(None);
    let (w, mut a, id) = open_step_after("chk-held", overwrite_steps, |w| {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(w.den.join("hello.txt"))
            .unwrap();
        *held.lock().unwrap() = Some(f);
    });
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2"),
        "May not have finished: Changes to hello.txt"
    );
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout couldn't read hello.txt to check it: another app has it open. Close that \
         app, then press Check again."
    );
    assert_eq!(text_of(&t, "t0-2-o-show"), "Show file");
    assert_eq!(text_of(&t, "t0-2-o-check"), "Check again");
    sweep_open(&t);
    // The app lets go: Check again reads it.
    *held.lock().unwrap() = None;
    hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    until(&mut a, "read", |a| {
        text_of(&tree(a, &id), "t0-2").starts_with("Didn't happen")
    });
    assert_eq!(
        std::fs::read_to_string(w.den.join("hello.txt")).unwrap(),
        "old\n"
    );
}

fn junction_at(at: &Path, to: &Path) {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("cmd")
        .creation_flags(0x0800_0000)
        .args(["/C", "mklink", "/J"])
        .arg(at)
        .arg(to)
        .output()
        .unwrap();
    assert!(out.status.success(), "no junction: {out:?}");
}

const CANT: &str = "Hideout closed while this change was running, so it may not have finished. \
                    Hideout can't check hello.txt: ";

#[test]
fn a_file_that_is_too_big_a_folder_or_a_link_is_not_read_and_says_why() {
    let (w, a, id) = open_step_after("chk-big", file_steps, |w| {
        let f = std::fs::File::create(w.den.join("hello.txt")).unwrap();
        f.set_len(16 * 1024 * 1024 + 1).unwrap();
    });
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        format!("{CANT}it's over 16 MB. Press Show file to check it.")
    );
    assert_eq!(text_of(&t, "t0-2-o-show"), "Show file");
    assert_eq!(text_of(&t, "t0-2-o-check"), "Check again");
    assert_eq!(
        text_of(&t, "t0-2"),
        "May not have finished: Changes to hello.txt"
    );
    sweep_open(&t);
    drop(w);
    let (_w, a, id) = open_step_after("chk-dir", file_steps, |w| {
        std::fs::create_dir_all(w.den.join("hello.txt")).unwrap()
    });
    assert_eq!(
        text_of(&tree(&a, &id), "t0-2-o-line"),
        format!("{CANT}it's a folder now. Press Show file to check it.")
    );
    // A link at the file inside the folder is not looked through: the words only say it may
    // not have finished, and there is nothing to check again.
    let (_w, a, id) = open_step_after("chk-link", file_steps, |w| {
        let behind = w.root.join("behind");
        std::fs::create_dir_all(&behind).unwrap();
        junction_at(&w.den.join("hello.txt"), &behind);
    });
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this change was running, so it may not have finished. Press \
         Show file to check it."
    );
    assert!(find(&t, "t0-2-o-check").is_none());
}

/// A path outside the project under a linked folder is never read.
#[test]
fn an_outside_file_under_a_linked_folder_is_not_read() {
    let (_w, a, id) = open_step_after(
        "chk-outlink",
        |w| {
            let real = w.root.join("behind");
            std::fs::create_dir_all(&real).unwrap();
            std::fs::write(real.join("x.txt"), "x").unwrap();
            let lnk = w.root.join("lnk");
            junction_at(&lnk, &real);
            edit_at(&lnk.join("x.txt").display().to_string())(w)
        },
        |_| {},
    );
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "t0-2-o-line"),
        "Hideout closed while this change was running, so it may not have finished. Press \
         Show file to check it."
    );
    assert!(find(&t, "t0-2-o-check").is_none());
}

#[test]
fn a_result_that_comes_after_a_reply_started_is_dropped_and_check_again_is_refused() {
    let w = world("chk-drop");
    let sc = scenario(vec![file_steps(&w)]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Do it");
    until(&mut a, "the card", |a| waiting(a, &id));
    allow(&mut a, &id, "t0-0");
    until(&mut a, "the step running", |a| running(a, &id, "t-write"));
    drop(a);
    std::fs::write(w.den.join("hello.txt"), "something else").unwrap();
    let mut a = app(&w, "sc", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    // The reply starts before the check's answer is read.
    send(&mut a, &id, "go on");
    let out = hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    assert!(
        answer(&out).get("error").is_some(),
        "refused while it runs: {out:?}"
    );
    // The reply runs (the engine starts again and stalls); the check's answer is read now.
    a.pump(Duration::from_millis(500));
    assert!(a.conversation(&id).unwrap().outcomes.is_empty());
    assert!(outcome_lines(&a, &id).is_empty());
    assert!(a.conversation(&id).unwrap().checking.is_empty());
    // The first turn is not the newest now: no Check again for it, and a press is refused.
    let t = tree(&a, &id);
    assert!(find(&t, "t0-2-o-check").is_none());
    let out = hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    assert!(answer(&out).get("error").is_some(), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(w.den.join("hello.txt")).unwrap(),
        "something else"
    );
}

/// Every file under `dir`, recursively.
fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn a_close_between_the_journal_mark_and_the_outcome_line_checks_again_without_a_second_mark() {
    let (w, a, id, sc) = open_step_full("chk-order", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap()
    });
    assert_eq!(outcome_lines(&a, &id).len(), 1);
    drop(a);
    let mut files = Vec::new();
    files_under(&w.data, &mut files);
    let marks = |files: &[PathBuf]| -> usize {
        files
            .iter()
            .filter(|f| f.file_name().is_some_and(|n| n == "journal.jsonl"))
            .map(|f| {
                std::fs::read_to_string(f)
                    .unwrap()
                    .matches("\"kind\":\"after\"")
                    .count()
            })
            .sum()
    };
    assert_eq!(marks(&files), 1, "the mark is on the disk with the line");
    // The line is the one a close could lose: take it out of the transcript.
    let mut cut = 0;
    for f in &files {
        if f.file_name().is_some_and(|n| n == "journal.jsonl") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        if text.contains("\"kind\":\"outcome\"") {
            let kept: Vec<&str> = text
                .lines()
                .filter(|l| !l.contains("\"kind\":\"outcome\""))
                .collect();
            cut += text.lines().count() - kept.len();
            std::fs::write(f, kept.join("\n") + "\n").unwrap();
        }
    }
    assert_eq!(cut, 1);
    let mut a = reopen(&w, &sc, &id);
    assert_eq!(
        outcome_lines(&a, &id).len(),
        1,
        "checked again, written once"
    );
    let mut files = Vec::new();
    files_under(&w.data, &mut files);
    assert_eq!(marks(&files), 1, "no second mark");
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2"), "Changes to hello.txt");
    hub(&mut a, event(&id, "t0-2-u-undo", "click", Value::Null));
    assert!(!w.den.join("hello.txt").exists(), "Undo works on the mark");
}

#[test]
fn after_undo_the_page_says_undone_only_and_a_refused_undo_keeps_one_show_file() {
    let (w, mut a, id) = open_step_after("chk-undo", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap()
    });
    hub(&mut a, event(&id, "t0-2-u-undo", "click", Value::Null));
    let t = tree(&a, &id);
    assert!(
        find(&t, "t0-2-o-line").is_none(),
        "the change is there is not said after Undo"
    );
    assert!(text_of(&t, "t0-2-u-line").starts_with("Undone"), "{t:#}");
    assert_eq!(text_of(&t, "t0-2"), "Changes to hello.txt");
    drop(w);
    // Undo refused: the file changed since. One Show file, in the Undo row.
    let (w, mut a, id) = open_step_after("chk-undo2", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap()
    });
    std::fs::write(w.den.join("hello.txt"), "edited by hand").unwrap();
    hub(&mut a, event(&id, "t0-2-u-undo", "click", Value::Null));
    let t = tree(&a, &id);
    let mut all = Vec::new();
    walk(&t, &mut all);
    let shows = all
        .iter()
        .filter(|n| n["type"] == "button" && n["props"]["label"] == "Show file")
        .count();
    assert_eq!(shows, 1, "{t:#}");
    assert!(find(&t, "t0-2-u-show").is_some());
    assert!(find(&t, "t0-2-o-line").is_none());
    assert_eq!(
        std::fs::read_to_string(w.den.join("hello.txt")).unwrap(),
        "edited by hand"
    );
}

// ---------------------------------------------------------------------------------------------
// (#2117 slice 4) The note that starts the next message to Claude after a step that was
// running when Hideout closed. The fake agent says back the prompt it got.

/// The app again on `w`'s store with an engine that says back each prompt, the conversation `id`
/// opened, and (`checked`) the file check's result waited for.
fn reopen_echo(w: &World, id: &str, name: &str, checked: bool) -> Service {
    let sc = scenario(vec![vec![Step::EchoPrompt]]);
    let mut a = app(w, name, &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    if checked {
        until(&mut a, "the check", |a| {
            a.conversation(id)
                .is_some_and(|c| c.outcomes.contains_key("t-write"))
        });
    }
    a
}

/// Sends `text` and waits for turn `n` to end: what Claude got.
fn got(a: &mut Service, id: &str, text: &str, n: usize) -> String {
    send(a, id, text);
    until(a, "the reply", |a| turn_ended(a, id, n));
    reply(a, id, n)
}

/// Notes in the transcript that told of open steps.
fn told_lines(a: &Service, id: &str) -> usize {
    lines(a, id)
        .iter()
        .filter(|l| l["kind"] == "note" && l["tools"].is_array())
        .count()
}

const MAY_NOTE: &str = "Note from Hideout: Hideout closed while your change to `hello.txt` was \
                        running, so it may not have finished. Read the file before changing it \
                        again.";
const DONE_NOTE: &str = "Note from Hideout: Hideout closed while your change to `hello.txt` was \
                         running; when Hideout opened again it checked `hello.txt` and the \
                         change was there. Don't make it again.";

#[test]
fn an_unknown_result_starts_the_next_message_with_one_note_and_the_one_after_has_none() {
    let (w, a, id) = open_step_after("note-unk", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "something else").unwrap()
    });
    drop(a);
    let mut a = reopen_echo(&w, &id, "echo", true);
    assert_eq!(
        got(&mut a, &id, "Next", 1),
        format!("prompt: {MAY_NOTE}\n\nNext")
    );
    assert_eq!(
        got(&mut a, &id, "Again", 2),
        "prompt: Again",
        "the note goes once"
    );
    assert_eq!(told_lines(&a, &id), 1);
    assert_eq!(
        lines(&a, &id)
            .iter()
            .filter(|l| l["kind"] == "note")
            .count(),
        1
    );
    // The page shows the user's own words only, and says nothing of the note as theirs.
    let c = a.conversation(&id).unwrap();
    assert_eq!(c.thread.turns[1].user, "Next");
    assert!(c.thread.turns.iter().all(|t| !t.user.contains("Note from")));
    a.shutdown();
    drop(a);
    // After another restart the note isn't said again.
    let mut a = reopen_echo(&w, &id, "echo2", false);
    assert_eq!(got(&mut a, &id, "Third", 3), "prompt: Third");
    assert_eq!(told_lines(&a, &id), 1);
    a.shutdown();
}

#[test]
fn a_result_found_before_a_restart_still_sends_its_note_once_and_a_done_one_says_it_is_there() {
    let (w, a, id) = open_step_after("note-done", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap()
    });
    // Hideout closes between the result and the message.
    drop(a);
    let a = reopen_echo(&w, &id, "echo", true);
    assert_eq!(told_lines(&a, &id), 0, "nothing is told by opening");
    drop(a);
    let mut a = reopen_echo(&w, &id, "echo2", true);
    assert_eq!(
        got(&mut a, &id, "Next", 1),
        format!("prompt: {DONE_NOTE}\n\nNext")
    );
    assert_eq!(told_lines(&a, &id), 1);
    a.shutdown();
    drop(a);
    let mut a = reopen_echo(&w, &id, "echo3", false);
    assert_eq!(got(&mut a, &id, "Again", 2), "prompt: Again");
    assert_eq!(told_lines(&a, &id), 1);
    // Deleting the conversation takes the saved note state with it.
    hub(
        &mut a,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    );
    until(&mut a, "the cleanup", |a| !a.cleaning());
    assert!(a.conversation(&id).is_none());
    assert!(a
        .store()
        .read_transcript(&id)
        .map_or(true, |l| l.is_empty()));
    a.shutdown();
}

#[test]
fn a_change_that_was_not_made_is_told_as_not_made() {
    let (w, a, id) = open_step_world("note-not", file_steps);
    drop(a);
    let mut a = reopen_echo(&w, &id, "echo", true);
    assert_eq!(
        got(&mut a, &id, "Next", 1),
        "prompt: Note from Hideout: Hideout closed before your change to `hello.txt` was made; \
         the file is as it was before.\n\nNext"
    );
    assert_eq!(got(&mut a, &id, "Again", 2), "prompt: Again");
    a.shutdown();
}

#[test]
fn a_command_that_was_never_checked_gets_the_may_not_have_finished_note() {
    let (w, a, id) = open_step_world("note-cmd", |_| {
        vec![
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t-write", "title": "Run npm test", "kind": "execute",
                             "rawInput": {"command": "npm test"}},
                "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
            tool_update(
                "t-write",
                "Run npm test",
                "execute",
                "in_progress",
                json!({}),
            ),
            Step::Stall,
        ]
    });
    drop(a);
    let mut a = reopen_echo(&w, &id, "echo", false);
    assert_eq!(
        got(&mut a, &id, "Next", 1),
        "prompt: Note from Hideout: Hideout closed while your command `npm test` was running in \
         `fox den`, so it may not have finished. Check its results before running it again.\n\nNext"
    );
    assert_eq!(got(&mut a, &id, "Again", 2), "prompt: Again");
    a.shutdown();
}

#[test]
fn a_read_only_step_or_no_open_step_sends_no_note() {
    let w = world("note-read");
    let sc = scenario(vec![vec![
        tool_update("t-read", "Read x.txt", "read", "in_progress", json!({})),
        Step::Stall,
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Do it");
    until(&mut a, "the step running", |a| running(a, &id, "t-read"));
    drop(a);
    let mut a = reopen_echo(&w, &id, "echo", false);
    assert_eq!(got(&mut a, &id, "Next", 1), "prompt: Next");
    assert_eq!(told_lines(&a, &id), 0);
    a.shutdown();
}

#[test]
fn an_undo_note_and_this_note_are_one_line_in_the_plans_order() {
    let w = world("note-both");
    let first = w.den.join("first.txt");
    let diff = json!({"type": "diff", "path": first.display().to_string(), "oldText": null,
                      "newText": "one\n"});
    let sc = scenario(vec![
        vec![
            Step::Permission(json!({
                "toolCall": {"toolCallId": "t-first", "title": "Edit first.txt", "kind": "edit",
                             "content": [diff.clone()]},
                "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]})),
            Step::WriteFile {
                path: "first.txt".into(),
                text: "one\n".into(),
            },
            tool_update(
                "t-first",
                "Edit first.txt",
                "edit",
                "completed",
                json!({"content": [diff],
                       "locations": [{"path": first.display().to_string()}]}),
            ),
        ],
        file_steps(&w),
    ]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Make first");
    until(&mut a, "the card", |a| waiting(a, &id));
    allow(&mut a, &id, "t0-0");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 0));
    // The second reply asks to change hello.txt and is running when Hideout closes.
    send(&mut a, &id, "Now hello");
    until(&mut a, "the card", |a| waiting(a, &id));
    allow(&mut a, &id, "t1-0");
    until(&mut a, "the step running", |a| running(a, &id, "t-write"));
    drop(a);
    std::fs::write(w.den.join("hello.txt"), "something else").unwrap();
    let mut a = reopen_echo(&w, &id, "echo", true);
    // The user undoes the first reply's edit before the next message.
    let mut ids = Vec::new();
    ids_of(&tree(&a, &id), &mut ids);
    let undo = ids.iter().find(|i| i.ends_with("-u-undo")).unwrap().clone();
    hub(&mut a, event(&id, &undo, "click", Value::Null));
    assert!(!first.exists());
    assert_eq!(
        got(&mut a, &id, "Third", 2),
        "prompt: Note from Hideout: the user undid your edit to `first.txt`. Also, Hideout \
             closed while your change to `hello.txt` was running, so it may not have finished. \
             Read the file before changing it again.\n\nThird"
    );
    assert_eq!(got(&mut a, &id, "Fourth", 3), "prompt: Fourth");
    assert_eq!(
        lines(&a, &id)
            .iter()
            .filter(|l| l["kind"] == "note")
            .count(),
        1
    );
    a.shutdown();
}

#[test]
fn a_step_the_user_undid_is_not_told_as_there() {
    let (w, mut a, id) = open_step_after("note-undone", file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "hello\n").unwrap()
    });
    hub(&mut a, event(&id, "t0-2-u-undo", "click", Value::Null));
    assert!(!w.den.join("hello.txt").exists());
    drop(a);
    let mut a = reopen_echo(&w, &id, "echo", true);
    let said = got(&mut a, &id, "Next", 1);
    assert!(
        said.starts_with("prompt: Note from Hideout: the user undid your edit to "),
        "{said}"
    );
    assert!(
        !said.contains("the change is there") && !said.contains("Also"),
        "{said}"
    );
    assert_eq!(got(&mut a, &id, "Again", 2), "prompt: Again");
    a.shutdown();
}

#[test]
fn a_stop_before_the_prompt_or_a_close_while_it_starts_keeps_the_note_due() {
    for (name, end) in [
        ("note-stop", json!({"Stopped": "cancelled"})),
        ("note-start", json!({"Stopped": "interrupted"})),
    ] {
        let (w, a, id) = open_step_after(name, file_steps, |w| {
            std::fs::write(w.den.join("hello.txt"), "something else").unwrap()
        });
        drop(a);
        // The next message was written, then the Stop (or the close) came before it went out:
        // its turn has nothing in it.
        {
            let store = Store::open(&w.data).0;
            store
                .append(
                    &id,
                    &json!({"dir": "out", "kind": "prompt", "text": "Lost"}),
                )
                .unwrap();
            store
                .append(&id, &json!({"dir": "in", "kind": "turn_end", "end": end}))
                .unwrap();
        }
        let mut a = reopen_echo(&w, &id, "echo", false);
        assert_eq!(
            got(&mut a, &id, "Next", 2),
            format!("prompt: {MAY_NOTE}\n\nNext"),
            "{name}"
        );
        assert_eq!(got(&mut a, &id, "Again", 3), "prompt: Again", "{name}");
        a.shutdown();
    }
}

#[test]
fn past_six_steps_the_rest_are_counted_and_the_page_says_told_only_of_those_named() {
    let w = world("note-many");
    let steps: Vec<Step> = (1..=7)
        .map(|i| {
            let f = w.den.join(format!("f{i}.txt"));
            tool_update(
                &format!("s{i}"),
                &format!("Write f{i}.txt"),
                "edit",
                "in_progress",
                diff_of(&f),
            )
        })
        .chain([Step::Stall])
        .collect();
    let sc = scenario(vec![steps]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Do it");
    until(&mut a, "the steps running", |a| running(a, &id, "s7"));
    drop(a);
    for i in 1..=7 {
        std::fs::write(w.den.join(format!("f{i}.txt")), "hello\n").unwrap();
    }
    let mut a = reopen_echo(&w, &id, "echo", false);
    until(&mut a, "the checks", |a| {
        a.conversation(&id)
            .is_some_and(|c| (1..=7).all(|i| c.outcomes.contains_key(&format!("s{i}"))))
    });
    let lines_of = |a: &Service| -> Vec<String> {
        let t = tree(a, &id);
        let mut ids = Vec::new();
        ids_of(&t, &mut ids);
        ids.iter()
            .filter(|i| i.ends_with("-o-line"))
            .map(|i| text_of(&t, i))
            .collect()
    };
    let said = lines_of(&a);
    assert_eq!(said.len(), 7);
    assert!(
        said[0].ends_with("Claude is told not to make it again."),
        "{}",
        said[0]
    );
    assert!(said[6].ends_with("the change is there."), "{}", said[6]);
    let prompt = got(&mut a, &id, "Next", 1);
    assert!(
        prompt.contains("`f6.txt`") && !prompt.contains("`f7.txt`"),
        "{prompt}"
    );
    assert!(
        prompt.contains(
            "Also, 1 more step was running; check it before changing anything again.\n\nNext"
        ),
        "{prompt}"
    );
    let said = lines_of(&a);
    assert!(said[5].ends_with("Claude is told not to make it again."));
    assert!(
        said[6].ends_with("the change is there."),
        "the counted step isn't named"
    );
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// (#2117 slice 5) A step that may not have finished is asked about again: the next message goes
// out in Manual, the card says what was asked last time and offers Allow and Deny only, and
// the user's Mode comes back once it is answered. The fake agent asks for the change whatever
// the Mode, as an engine with a rule it kept would not; Hideout never says yes by itself.

/// The app again on `w`'s store, the engine playing `turns`, the conversation `id` opened and
/// (`checked`) the file check's result waited for.
fn reopen_with(w: &World, id: &str, name: &str, turns: Vec<Vec<Step>>, checked: bool) -> Service {
    let sc = scenario(turns);
    let mut a = app(w, name, &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    if checked {
        until(&mut a, "the check", |a| {
            a.conversation(id)
                .is_some_and(|c| c.outcomes.contains_key("t-write"))
        });
    }
    a
}

fn pick_mode(a: &mut Service, id: &str, name: &str) {
    let out = hub(a, event(id, "wb-mode", "change", json!(name)));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
}

/// The node id (without its suffix) of the card that asks again on the page, if one is drawn.
fn again_card(a: &Service, id: &str) -> Option<String> {
    let mut ids = Vec::new();
    ids_of(&tree(a, id), &mut ids);
    ids.iter()
        .find_map(|i| i.strip_suffix("-again").map(str::to_string))
}

/// Every card that asks again on the page.
fn again_cards(a: &Service, id: &str) -> Vec<String> {
    let mut ids = Vec::new();
    ids_of(&tree(a, id), &mut ids);
    ids.iter()
        .filter_map(|i| i.strip_suffix("-again").map(str::to_string))
        .collect()
}

/// The labels of the buttons of card `card`.
fn card_buttons(a: &Service, id: &str, card: &str) -> Vec<String> {
    let t = tree(a, id);
    find(&t, &format!("{card}-buttons"))
        .map(|b| {
            b["children"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| c["props"]["label"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn mode_lines(a: &Service, id: &str) -> Vec<String> {
    lines(a, id)
        .iter()
        .filter(|l| l["kind"] == "mode")
        .map(|l| l["mode"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn guard_clears(a: &Service, id: &str) -> Vec<(String, String)> {
    lines(a, id)
        .iter()
        .filter(|l| l["kind"] == "guard_clear")
        .map(|l| {
            (
                l["tool"].as_str().unwrap_or_default().to_string(),
                l["why"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Every text of the nodes of `t` whose id ends with one of `suffixes`.
fn texts_ending(t: &Value, suffixes: &[&str]) -> Vec<String> {
    let mut all = Vec::new();
    walk(t, &mut all);
    all.iter()
        .filter(|n| {
            n["id"]
                .as_str()
                .is_some_and(|i| suffixes.iter().any(|s| i.ends_with(s)))
        })
        .filter_map(|n| {
            let p = &n["props"];
            p["text"]
                .as_str()
                .or_else(|| p["label"].as_str())
                .map(str::to_string)
        })
        .collect()
}

/// A reopened conversation whose step may not have finished (hello.txt matches neither), with
/// an engine that plays `turns`: after two messages the second one asks to write hello.txt.
fn asks_again_world(name: &str) -> (World, String) {
    let (w, a, id) = open_step_after(name, file_steps, |w| {
        std::fs::write(w.den.join("hello.txt"), "something else").unwrap()
    });
    drop(a);
    (w, id)
}

#[test]
fn after_an_unknown_change_the_next_message_goes_out_in_manual_and_the_mode_comes_back() {
    let (w, id) = asks_again_world("again-mode");
    let file = w.den.join("hello.txt");
    let mut a = reopen_with(
        &w,
        &id,
        "again",
        vec![
            vec![Step::EchoMode],
            vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
            vec![Step::EchoMode],
        ],
        true,
    );
    // The first message: the engine starts in Manual; nothing needs switching, nothing is said.
    assert_eq!(got(&mut a, &id, "Hi", 1), "mode: default");
    assert!(find(&tree(&a, &id), "wb-notice").is_none());
    // The user picks Accept edits: Claude would now change files without asking.
    pick_mode(&mut a, &id, "Accept edits");
    assert_eq!(
        a.store().get(&id).unwrap().user_mode.as_deref(),
        Some("acceptEdits")
    );
    let before = lines(&a, &id).len();
    send(&mut a, &id, "Again");
    // Manual is set before the prompt goes, and the Mode to give back is kept with the
    // conversation.
    until(&mut a, "the card", |a| waiting(a, &id));
    let l = lines(&a, &id);
    let first_new = l[before..]
        .iter()
        .map(|x| x["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        &first_new[..3],
        ["mode", "guard", "prompt"],
        "{first_new:?}"
    );
    assert_eq!(l[before]["mode"], "default");
    assert_eq!(l[before + 1]["back"], "acceptEdits");
    assert!(reply(&a, &id, 2).contains("mode: default"));
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "wb-notice"),
        "Claude asks before every change in this reply, because the last change to hello.txt \
         may not have finished. Mode goes back to Accept edits after you answer about hello.txt. \
         To stop being asked, press Don't ask about this again under the step."
    );
    assert_eq!(find(&t, "wb-notice").unwrap()["props"]["live"], true);
    // The card: three additions, and Allow and Deny only.
    let card = again_card(&a, &id).expect("a card that asks again");
    assert_eq!(
        text_of(&t, &format!("{card}-again")),
        "Asking again: Hideout closed while this change was running last time, and it can't \
         tell whether it finished."
    );
    assert_eq!(
        find(&t, &format!("{card}-again")).unwrap()["props"]["tone"],
        "attention"
    );
    assert_eq!(text_of(&t, &format!("{card}-last-label")), "Last time:");
    assert_eq!(
        text_of(&t, &format!("{card}-last-what")),
        "Changes to hello.txt in fox den (you chose Allow)"
    );
    assert!(
        find(&t, &format!("{card}-last-d0")).is_some(),
        "the original diff"
    );
    assert_eq!(
        text_of(&t, &format!("{card}-why")),
        "You chose Accept edits before. Hideout asks this once anyway, because this change \
         may already have happened."
    );
    assert_eq!(card_buttons(&a, &id, &card), ["Allow", "Deny"]);
    // The card's own title and where line are the ones of any card.
    assert_eq!(text_of(&t, &format!("{card}-title")), "Write hello.txt");
    assert_eq!(
        text_of(&t, &format!("{card}-where")),
        "In fox den \u{b7} hello.txt"
    );
    // The words are the user's own.
    for w in texts_ending(
        &t,
        &["-again", "-last-what", "-last-label", "-why", "wb-notice"],
    ) {
        clean(&w);
    }
    // The engine's "always" option is not a control of this card (a stale or forged press).
    let out = hub(
        &mut a,
        event(&id, &format!("{card}-o1"), "click", Value::Null),
    );
    assert!(answer(&out).get("error").is_some(), "{out:?}");
    assert!(waiting(&a, &id));
    assert!(guard_clears(&a, &id).is_empty());
    // Allow: goes ahead once, and the Mode comes back.
    hub(
        &mut a,
        event(&id, &format!("{card}-o0"), "click", Value::Null),
    );
    assert_eq!(
        guard_clears(&a, &id),
        [("t-write".to_string(), "answered".to_string())]
    );
    assert_eq!(
        mode_lines(&a, &id).last().map(String::as_str),
        Some("acceptEdits")
    );
    assert_eq!(
        a.store().get(&id).unwrap().user_mode.as_deref(),
        Some("acceptEdits")
    );
    assert_eq!(
        text_of(&tree(&a, &id), "wb-notice"),
        "Mode is back to Accept edits."
    );
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    assert!(reply(&a, &id, 2).contains("answer: a1"));
    // A stale press of the answered card's button records nothing and sends nothing.
    let n = lines(&a, &id).len();
    let out = hub(
        &mut a,
        event(&id, &format!("{card}-o0"), "click", Value::Null),
    );
    assert!(answer(&out).get("error").is_some(), "{out:?}");
    assert_eq!(lines(&a, &id).len(), n);
    // The card keeps what it said, and what was chosen.
    let t = tree(&a, &id);
    assert!(find(&t, &format!("{card}-again")).is_some());
    assert_eq!(text_of(&t, &format!("{card}-answer")), "You chose Allow.");
    assert!(find(&t, &format!("{card}-buttons")).is_none());
    // A third message goes as it is: nothing is asked about any more.
    let n = lines(&a, &id).len();
    assert_eq!(got(&mut a, &id, "Third", 3), "mode: acceptEdits");
    assert!(lines(&a, &id)[n..]
        .iter()
        .all(|l| l["kind"] != "guard" && l["kind"] != "mode"));
    // After a restart the same: asked once, answered, and nothing is asked about again.
    drop(a);
    let a = reopen_with(&w, &id, "again2", vec![vec![Step::EchoMode]], false);
    let c = a.conversation(&id).unwrap();
    assert!(hideout_workbench::outcome::guards(c).is_empty());
    assert_eq!(c.back, None);
    let t = tree(&a, &id);
    let card2 = again_card(&a, &id).expect("the card reads as it did");
    assert_eq!(card2, card);
    assert_eq!(
        text_of(&t, &format!("{card}-last-what")),
        "Changes to hello.txt in fox den (you chose Allow)"
    );
    drop(a);
}

#[test]
fn a_mode_saved_with_the_conversation_is_let_go_when_the_engine_opens_after_a_restart() {
    let (w, id) = asks_again_world("again-restart");
    let file = w.den.join("hello.txt");
    let mut a = reopen_with(
        &w,
        &id,
        "r1",
        vec![vec![Step::EchoMode], vec![Step::EchoMode, Step::Stall]],
        true,
    );
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    send(&mut a, &id, "Again");
    until(&mut a, "the reply", |a| {
        reply(a, &id, 2).contains("mode: default")
    });
    // Hideout closes in the middle of that reply.
    drop(a);
    let mut a = reopen_with(
        &w,
        &id,
        "r2",
        vec![vec![Step::EchoMode, edit_card(&file), Step::EchoMode]],
        false,
    );
    let c = a.conversation(&id).unwrap();
    assert_eq!(
        c.back.as_deref(),
        Some("acceptEdits"),
        "kept in the transcript"
    );
    assert_eq!(
        hideout_workbench::outcome::guards(c).len(),
        1,
        "and the step still asked about"
    );
    // Until the engine opens, the Mode and its name are shown as saved.
    assert_eq!(c.back_name.as_deref(), Some("Accept edits"));
    let before = mode_lines(&a, &id);
    send(&mut a, &id, "Once more");
    // The engine opens in Manual, as it does for every conversation: the Mode kept for the
    // engine that ran is not ours to bring back, and the transcript says so.
    until(&mut a, "the card", |a| waiting(a, &id));
    let c = a.conversation(&id).unwrap();
    assert_eq!(c.back, None);
    assert!(lines(&a, &id)
        .iter()
        .any(|l| l["kind"] == "guard" && l["back"].is_null()));
    let t = tree(&a, &id);
    assert!(find(&t, "wb-notice").is_none(), "no promise to give back");
    let card = again_card(&a, &id).unwrap();
    assert!(find(&t, &format!("{card}-why")).is_none());
    hub(
        &mut a,
        event(&id, &format!("{card}-o2"), "click", Value::Null),
    );
    assert_eq!(
        guard_clears(&a, &id),
        [("t-write".to_string(), "answered".to_string())],
        "Deny also ends the asking"
    );
    assert_eq!(mode_lines(&a, &id), before, "no Mode is written by Hideout");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 3));
    assert!(
        reply(&a, &id, 3).contains("answer: r1"),
        "Claude was told no"
    );
    a.shutdown();
}

#[test]
fn an_always_allow_before_still_asks_once_and_offers_no_always() {
    let w = world("again-always");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![file_steps(&w)]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Do it");
    until(&mut a, "the card", |a| waiting(a, &id));
    // The user chose the engine's always option.
    hub(&mut a, event(&id, "t0-0-o1", "click", Value::Null));
    until(&mut a, "the step running", |a| running(a, &id, "t-write"));
    drop(a);
    std::fs::write(&file, "something else").unwrap();
    let mut a = reopen_with(
        &w,
        &id,
        "ar",
        vec![vec![Step::EchoMode, edit_card(&file)]],
        true,
    );
    send(&mut a, &id, "Go on");
    until(&mut a, "the card", |a| waiting(a, &id));
    let t = tree(&a, &id);
    let card = again_card(&a, &id).unwrap();
    assert_eq!(
        text_of(&t, &format!("{card}-last-what")),
        "Changes to hello.txt in fox den (you chose Always allow edits in this folder)"
    );
    assert!(find(&t, &format!("{card}-why")).is_some());
    assert_eq!(card_buttons(&a, &id, &card), ["Allow", "Deny"]);
    // No notice about Manual: it was in Manual already, and there is no Mode to give back.
    assert!(find(&t, "wb-notice").is_none());
    for o in ["o1", "o3"] {
        let out = hub(
            &mut a,
            event(&id, &format!("{card}-{o}"), "click", Value::Null),
        );
        assert!(answer(&out).get("error").is_some(), "{o}: {out:?}");
    }
    assert!(waiting(&a, &id));
    hub(
        &mut a,
        event(&id, &format!("{card}-o0"), "click", Value::Null),
    );
    until(&mut a, "the reply", |a| turn_ended(a, &id, 1));
    // The answer that went to the engine is the once option, never the always one.
    let answers: Vec<String> = lines(&a, &id)
        .iter()
        .filter(|l| l["kind"] == "answer")
        .map(|l| l["option"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(answers, ["a2", "a1"]);
    a.shutdown();
}

#[test]
fn without_an_earlier_choice_or_mode_the_card_has_no_line_about_why() {
    let (w, id) = asks_again_world("again-plain");
    let file = w.den.join("hello.txt");
    let mut a = reopen_with(
        &w,
        &id,
        "ap",
        vec![vec![Step::EchoMode, edit_card(&file)]],
        true,
    );
    send(&mut a, &id, "Go on");
    until(&mut a, "the card", |a| waiting(a, &id));
    let t = tree(&a, &id);
    let card = again_card(&a, &id).unwrap();
    assert!(find(&t, &format!("{card}-why")).is_none());
    assert!(find(&t, &format!("{card}-last")).is_some());
    // Stop answers the card no without clearing anything: nothing was answered by the user.
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| turn_ended(a, &id, 1));
    assert!(guard_clears(&a, &id).is_empty());
    assert_eq!(
        hideout_workbench::outcome::guards(a.conversation(&id).unwrap()).len(),
        1
    );
    a.shutdown();
}

#[test]
fn a_card_for_another_file_is_plain_and_the_asking_stays_for_this_one() {
    let (w, id) = asks_again_world("again-other");
    let other = w.den.join("other.txt");
    let mut a = reopen_with(
        &w,
        &id,
        "ao",
        vec![
            vec![Step::EchoMode],
            vec![Step::EchoMode, edit_card(&other), Step::EchoMode],
        ],
        true,
    );
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    send(&mut a, &id, "Other");
    until(&mut a, "the card", |a| waiting(a, &id));
    assert!(again_card(&a, &id).is_none(), "another file: a plain card");
    let t = tree(&a, &id);
    let mut ids = Vec::new();
    ids_of(&t, &mut ids);
    let plain = ids
        .iter()
        .find(|i| i.ends_with("-buttons") && i.starts_with("t2-"))
        .unwrap();
    // The engine's own buttons, always included: this card is not about the step.
    assert_eq!(
        card_buttons(&a, &id, plain.strip_suffix("-buttons").unwrap()).len(),
        4
    );
    hub(
        &mut a,
        event(
            &id,
            &format!("{}-o0", plain.strip_suffix("-buttons").unwrap()),
            "click",
            Value::Null,
        ),
    );
    assert!(
        guard_clears(&a, &id).is_empty(),
        "another file's answer clears nothing"
    );
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    // The reply ended with hello.txt still asked about: the Mode is back at its end.
    assert_eq!(
        mode_lines(&a, &id).last().map(String::as_str),
        Some("acceptEdits")
    );
    assert_eq!(
        text_of(&tree(&a, &id), "wb-notice"),
        "Mode is back to Accept edits."
    );
    assert_eq!(
        hideout_workbench::outcome::guards(a.conversation(&id).unwrap()).len(),
        1
    );
    a.shutdown();
}

#[test]
fn a_command_is_never_checked_so_the_same_command_asks_again() {
    let (w, a, id) = open_step_world("again-cmd", |_| {
        vec![
            command_card("t-write", "npm test"),
            tool_update(
                "t-write",
                "Run npm test",
                "execute",
                "in_progress",
                json!({}),
            ),
            Step::Stall,
        ]
    });
    drop(a);
    let mut a = reopen_with(
        &w,
        &id,
        "ac",
        vec![vec![
            command_card("n1", "npm run build"),
            command_card("n2", "npm test"),
        ]],
        false,
    );
    send(&mut a, &id, "Again");
    until(&mut a, "the first card", |a| waiting(a, &id));
    // Another command: a plain card. (The engine's second card waits for the first.)
    assert!(again_card(&a, &id).is_none());
    let mut ids = Vec::new();
    ids_of(&tree(&a, &id), &mut ids);
    let first = ids
        .iter()
        .find(|i| i.ends_with("-command") && i.starts_with("t1-"))
        .unwrap();
    assert_eq!(text_of(&tree(&a, &id), first), "npm run build");
    hub(
        &mut a,
        event(
            &id,
            &format!("{}-o0", first.strip_suffix("-command").unwrap()),
            "click",
            Value::Null,
        ),
    );
    until(&mut a, "the second card", |a| {
        waiting(a, &id) && {
            let mut ids = Vec::new();
            ids_of(&tree(a, &id), &mut ids);
            ids.iter()
                .any(|i| i.starts_with("t1-") && i.ends_with("-buttons"))
                && ids
                    .iter()
                    .filter(|i| {
                        i.starts_with("t1-")
                            && i.ends_with("-command")
                            && !i.ends_with("-last-command")
                    })
                    .count()
                    == 2
        }
    });
    let t = tree(&a, &id);
    let card = again_card(&a, &id).expect("the same command asks again");
    assert_eq!(
        text_of(&t, &format!("{card}-again")),
        "Asking again: Hideout closed while this command was running last time, and it can't \
         tell what it did."
    );
    assert_eq!(text_of(&t, &format!("{card}-last-what")), "Run in fox den:");
    assert_eq!(text_of(&t, &format!("{card}-last-command")), "npm test");
    assert_eq!(card_buttons(&a, &id, &card), ["Allow", "Deny"]);
    a.shutdown();
}

fn command_card(id: &str, command: &str) -> Step {
    Step::Permission(json!({
        "toolCall": {"toolCallId": id, "title": format!("Run {command}"), "kind": "execute",
                     "rawInput": {"command": command}},
        "options": [{"optionId": "a1", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "a2", "name": "Always allow npm", "kind": "allow_always"},
                    {"optionId": "r1", "name": "Reject", "kind": "reject_once"}]}))
}

#[test]
fn the_check_before_the_message_goes_stops_the_asking_when_the_file_proves_the_change() {
    for (name, content, want, note) in [
        ("again-done", "hello\n", "done", "the change was there"),
        ("again-undone", "", "not_done", "before your change"),
    ] {
        let (w, id) = asks_again_world(name);
        let file = w.den.join("hello.txt");
        // The file changed between the opening and the message.
        let mut a = reopen_with(
            &w,
            &id,
            "ad",
            vec![vec![Step::EchoPrompt, edit_card(&file)]],
            true,
        );
        assert_eq!(
            a.conversation(&id).unwrap().outcomes["t-write"].verdict,
            hideout_workbench::outcome::Verdict::Unknown
        );
        if content.is_empty() {
            std::fs::remove_file(&file).unwrap();
        } else {
            std::fs::write(&file, content).unwrap();
        }
        send(&mut a, &id, "Go on");
        until(&mut a, "the card", |a| waiting(a, &id));
        // The step is settled by what the file says now: no asking again, a plain card.
        assert_eq!(
            guard_clears(&a, &id),
            [("t-write".to_string(), want.to_string())]
        );
        assert!(again_card(&a, &id).is_none(), "{name}");
        assert!(reply(&a, &id, 1).contains(note), "{}", reply(&a, &id, 1));
        assert!(hideout_workbench::outcome::guards(a.conversation(&id).unwrap()).is_empty());
        let outs: Vec<Value> = lines(&a, &id)
            .into_iter()
            .filter(|l| l["kind"] == "outcome")
            .collect();
        assert_eq!(outs.last().unwrap()["state"], want);
        a.shutdown();
    }
}

#[test]
fn when_the_file_cannot_be_checked_the_message_still_goes_asking_again_and_says_nothing_false() {
    let (w, id) = asks_again_world("again-unread");
    let file = w.den.join("hello.txt");
    let mut a = reopen_with(
        &w,
        &id,
        "au",
        vec![vec![Step::EchoPrompt, edit_card(&file)]],
        true,
    );
    // Another app holds the file: it can't be read, and that is all that is known.
    use std::os::windows::fs::OpenOptionsExt;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&file)
        .unwrap();
    send(&mut a, &id, "Go on");
    until(&mut a, "the card", |a| waiting(a, &id));
    drop(held);
    assert!(again_card(&a, &id).is_some());
    assert!(guard_clears(&a, &id).is_empty());
    a.shutdown();
}

#[test]
fn an_engine_that_will_not_switch_to_manual_gets_no_message_and_the_text_is_kept() {
    let (w, id) = asks_again_world("again-refuse");
    let mut sc = scenario(vec![vec![Step::EchoMode], vec![Step::EchoMode]]);
    // Opening switches once, the user's pick once; the next switch is refused.
    sc.set_mode_ok_calls = Some(2);
    sc.set_mode_error_later = Some(RpcError {
        code: -32603,
        message: "no".into(),
    });
    let mut a = app(&w, "refuse", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    let before = lines(&a, &id).len();
    let out = hub(
        &mut a,
        event(&id, "wb-composer", "submit", json!("Keep me")),
    );
    let e = answer(&out).get("error").expect("a refusal");
    assert_eq!(
        e["data"]["reason"],
        "Claude didn't switch to Manual. Press Send again."
    );
    // Nothing was written or sent.
    assert_eq!(lines(&a, &id).len(), before);
    assert_eq!(a.conversation(&id).unwrap().thread.turns.len(), 2);
    let t = tree(&a, &id);
    assert_eq!(
        text_of(&t, "wb-notice"),
        "Claude didn't switch to Manual, so this message wasn't sent: the last change to \
         hello.txt may not have finished, and Claude must ask before changing hello.txt again. \
         Press Send again; if it still isn't sent, pick Manual in Mode, then press Send."
    );
    assert_eq!(find(&t, "wb-notice").unwrap()["props"]["live"], true);
    clean(&text_of(&t, "wb-notice"));
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// (#2117 slice 5) Review fixes: Plan, the chip and Stop during the wait, the wait's end, the
// Mode that won't go back, two steps, dismissing, an older turn.

/// `sc` with a Plan Mode in the engine's list.
fn with_plan(mut sc: Scenario) -> Scenario {
    fn walk(v: &mut Value) {
        match v {
            Value::Array(a) => {
                let extra = a.iter().find_map(|o| {
                    let key = if o["id"] == "acceptEdits" {
                        "id"
                    } else if o["value"] == "acceptEdits" {
                        "value"
                    } else {
                        return None;
                    };
                    let mut p = o.clone();
                    p[key] = json!("plan");
                    p["name"] = json!("Plan");
                    Some(p)
                });
                if let Some(p) = extra {
                    a.push(p);
                }
                a.iter_mut().for_each(walk);
            }
            Value::Object(o) => o.values_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut sc.session);
    sc
}

/// The app on `w`'s store with scenario `sc`, conversation `id` opened.
fn reopen_sc(w: &World, id: &str, name: &str, sc: &Scenario) -> Service {
    let mut a = app(w, name, sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    until(&mut a, "the check", |a| {
        a.conversation(id)
            .is_some_and(|c| c.outcomes.contains_key("t-write"))
    });
    a
}

fn notice_text(a: &Service, id: &str) -> Option<String> {
    find(&tree(a, id), "wb-notice").map(|n| n["props"]["text"].as_str().unwrap_or("").to_string())
}

#[test]
fn planning_is_left_alone_and_the_message_goes_as_it_is() {
    let (w, id) = asks_again_world("again-plan");
    let file = w.den.join("hello.txt");
    let sc = with_plan(scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
    ]));
    let mut a = reopen_sc(&w, &id, "plan", &sc);
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Plan");
    let before = lines(&a, &id).len();
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    let l = lines(&a, &id);
    assert!(
        l[before..]
            .iter()
            .all(|x| x["kind"] != "mode" && x["kind"] != "guard"),
        "no Mode switched, nothing kept to give back"
    );
    assert!(
        reply(&a, &id, 2).contains("mode: plan"),
        "{}",
        reply(&a, &id, 2)
    );
    assert_eq!(a.conversation(&id).unwrap().back, None);
    assert!(notice_text(&a, &id).is_none());
    // The card still asks again, with no Always allow.
    let card = again_card(&a, &id).unwrap();
    assert!(card_buttons(&a, &id, &card)
        .iter()
        .all(|b| !b.contains("Always")));
    a.shutdown();
}

#[test]
fn a_pick_on_the_chip_during_the_reply_or_the_wait_clears_the_line_about_manual() {
    let (w, id) = asks_again_world("again-chip");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
        vec![Step::EchoMode],
    ]);
    let mut a = reopen_sc(&w, &id, "chip", &sc);
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    send(&mut a, &id, "Again");
    // During the wait: the files are being read, and the line says so quietly.
    assert!(a.conversation(&id).unwrap().send_checking.is_some());
    assert!(text_of(&tree(&a, &id), "wb-send-check").starts_with("Checking hello.txt"));
    assert!(notice_text(&a, &id).is_some());
    pick_mode(&mut a, &id, "Accept edits");
    assert!(notice_text(&a, &id).is_none(), "the pick replaces the line");
    assert_eq!(a.conversation(&id).unwrap().back, None);
    until(&mut a, "the card", |a| waiting(a, &id));
    assert!(find(&tree(&a, &id), "wb-send-check").is_none());
    assert!(
        notice_text(&a, &id).is_none(),
        "nothing says Manual any more"
    );
    // The user's own Mode is not given back by us: only their pick is written.
    let card = again_card(&a, &id).unwrap();
    hub(
        &mut a,
        event(&id, &format!("{card}-o0"), "click", Value::Null),
    );
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    assert_eq!(
        mode_lines(&a, &id).last().map(String::as_str),
        Some("acceptEdits")
    );
    a.shutdown();
}

#[test]
fn a_pick_during_the_reply_after_manual_was_set_clears_the_line_too() {
    let (w, id) = asks_again_world("again-chip2");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
    ]);
    let mut a = reopen_sc(&w, &id, "chip2", &sc);
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    assert!(notice_text(&a, &id).is_some_and(|t| t.contains("asks before every change")));
    pick_mode(&mut a, &id, "Accept edits");
    assert!(notice_text(&a, &id).is_none());
    assert_eq!(a.conversation(&id).unwrap().back, None);
    a.shutdown();
}

#[test]
fn stop_during_the_wait_gives_the_mode_back_and_clears_the_line() {
    let (w, id) = asks_again_world("again-stopwait");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
    ]);
    let mut a = reopen_sc(&w, &id, "sw", &sc);
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    send(&mut a, &id, "Again");
    assert!(a.conversation(&id).unwrap().send_checking.is_some());
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    let t = tree(&a, &id);
    assert!(
        !notice_text(&a, &id).is_some_and(|n| n.contains("in this reply")),
        "{:?}",
        notice_text(&a, &id)
    );
    assert!(find(&t, "wb-send-check").is_none());
    assert_eq!(
        mode_lines(&a, &id).last().map(String::as_str),
        Some("acceptEdits")
    );
    assert_eq!(a.conversation(&id).unwrap().back, None);
    a.shutdown();
}

#[test]
fn a_check_that_takes_too_long_lets_the_message_go_asking_again() {
    let (w, id) = asks_again_world("again-slow");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
    ]);
    let mut a = reopen_sc(&w, &id, "slow", &sc);
    got(&mut a, &id, "Hi", 1);
    a.set_send_check_limit(Duration::ZERO);
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    assert!(again_card(&a, &id).is_some(), "it goes, and asks again");
    assert!(guard_clears(&a, &id).is_empty());
    assert!(find(&tree(&a, &id), "wb-send-check").is_none());
    // The late answer changes nothing.
    let n = lines(&a, &id).len();
    a.pump(Duration::from_millis(300));
    assert_eq!(lines(&a, &id).len(), n);
    a.shutdown();
}

#[test]
fn a_delete_during_the_wait_leaves_nothing_behind() {
    let (w, id) = asks_again_world("again-delwait");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file)],
    ]);
    let mut a = reopen_sc(&w, &id, "dw", &sc);
    got(&mut a, &id, "Hi", 1);
    send(&mut a, &id, "Again");
    assert!(a.conversation(&id).unwrap().send_checking.is_some());
    hub(
        &mut a,
        call("ui.child.action", json!({"panel": format!("{PANEL}.{id}")})),
    );
    until(&mut a, "the delete", |a| {
        a.conversation(&id).is_none() && !a.cleaning()
    });
    // The check's answer comes after: nothing is written, nothing breaks.
    a.pump(Duration::from_millis(300));
    assert!(a.conversation(&id).is_none());
    a.shutdown();
}

#[test]
fn a_mode_that_will_not_go_back_is_said_once_and_the_asking_is_ended() {
    let (w, id) = asks_again_world("again-noback");
    let file = w.den.join("hello.txt");
    let mut sc = scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
    ]);
    // Opening, the pick and Manual before the message work; the one back refuses.
    sc.set_mode_ok_calls = Some(3);
    sc.set_mode_error_later = Some(RpcError {
        code: -32603,
        message: "no".into(),
    });
    let mut a = reopen_sc(&w, &id, "nb", &sc);
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    let card = again_card(&a, &id).unwrap();
    hub(
        &mut a,
        event(&id, &format!("{card}-o0"), "click", Value::Null),
    );
    until(&mut a, "the notice", |a| {
        notice_text(a, &id).is_some_and(|t| t.contains("Manual"))
            && a.conversation(&id).unwrap().back.is_none()
    });
    assert!(lines(&a, &id)
        .iter()
        .any(|l| l["kind"] == "guard" && l["back"].is_null()));
    a.shutdown();
}

/// A card for step `tool` writing `name` in the den.
fn card_for(tool: &str, path: &Path) -> Step {
    Step::Permission(json!({
    "toolCall": {"toolCallId": tool, "title": format!("Write {}", path.file_name().unwrap().to_string_lossy()),
        "kind": "edit",
        "content": [{"type": "diff", "path": path.display().to_string(), "oldText": null,
                     "newText": "hello\n"}]},
    "options": [
        {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"},
    ]}))
}

#[test]
fn the_mode_goes_back_only_after_both_interrupted_steps_are_answered() {
    let w = world("again-two");
    let (f1, f2) = (w.den.join("hello.txt"), w.den.join("two.txt"));
    let upd = |tool: &str, p: &Path| {
        tool_update(
            tool,
            &format!("Write {}", p.file_name().unwrap().to_string_lossy()),
            "edit",
            "in_progress",
            diff_of(p),
        )
    };
    let sc = scenario(vec![vec![
        card_for("t-a", &f1),
        upd("t-a", &f1),
        card_for("t-b", &f2),
        upd("t-b", &f2),
        Step::Stall,
    ]]);
    let mut a = app(&w, "sc", &sc, None);
    let id = send_new(&mut a, &w, "Do it");
    until(&mut a, "the card", |a| waiting(a, &id));
    allow(&mut a, &id, "t0-0");
    until(&mut a, "the first running", |a| running(a, &id, "t-a"));
    until(&mut a, "the second card", |a| waiting(a, &id));
    allow(&mut a, &id, "t0-3");
    until(&mut a, "both running", |a| {
        let c = a.conversation(&id).unwrap();
        c.thread.tool("t-b").is_some_and(|t| t.running())
    });
    drop(a);
    std::fs::write(&f1, "something else").unwrap();
    std::fs::write(&f2, "something else").unwrap();
    let sc = scenario(vec![
        vec![Step::EchoMode],
        vec![
            Step::EchoMode,
            card_for("t-a", &f1),
            card_for("t-b", &f2),
            Step::EchoMode,
        ],
    ]);
    let mut a = app(&w, "two", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    until(&mut a, "the checks", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.outcomes.contains_key("t-a") && c.outcomes.contains_key("t-b"))
    });
    assert_eq!(
        hideout_workbench::outcome::guards(a.conversation(&id).unwrap()).len(),
        2
    );
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    send(&mut a, &id, "Again");
    until(&mut a, "the first card", |a| waiting(a, &id));
    let card = again_card(&a, &id).unwrap();
    hub(
        &mut a,
        event(&id, &format!("{card}-o0"), "click", Value::Null),
    );
    until(&mut a, "the second card", |a| {
        waiting(a, &id) && again_cards(a, &id).iter().any(|c| *c != card)
    });
    assert_eq!(
        mode_lines(&a, &id).last().map(String::as_str),
        Some("default"),
        "one step is still asked about"
    );
    assert!(a.conversation(&id).unwrap().back.is_some());
    let card = again_cards(&a, &id)
        .into_iter()
        .find(|c| *c != card)
        .unwrap();
    hub(
        &mut a,
        event(&id, &format!("{card}-o0"), "click", Value::Null),
    );
    until(&mut a, "the Mode back", |a| {
        mode_lines(a, &id).last().map(String::as_str) == Some("acceptEdits")
    });
    a.shutdown();
}

#[test]
fn dont_ask_about_this_again_counts_as_an_answer_and_the_next_message_goes_plain() {
    let (w, id) = asks_again_world("again-dismiss");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![
        vec![Step::EchoMode],
        vec![Step::EchoMode, edit_card(&file), Step::EchoMode],
    ]);
    let mut a = reopen_sc(&w, &id, "dm", &sc);
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t0-2-o-dismiss"), "Don't ask about this again");
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    // It is there on an older turn too, with Check again.
    assert!(find(&tree(&a, &id), "t0-2-o-dismiss").is_some());
    assert!(find(&tree(&a, &id), "t0-2-o-check").is_some());
    let out = hub(&mut a, event(&id, "t0-2-o-dismiss", "click", Value::Null));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    assert_eq!(
        guard_clears(&a, &id),
        [("t-write".to_string(), "dismissed".to_string())]
    );
    assert!(find(&tree(&a, &id), "t0-2-o-dismiss").is_none());
    let before = lines(&a, &id).len();
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    assert!(lines(&a, &id)[before..]
        .iter()
        .all(|l| l["kind"] != "guard" && l["kind"] != "mode"));
    assert!(again_card(&a, &id).is_none(), "a plain card");
    a.shutdown();
}

#[test]
fn check_again_works_on_a_step_still_asked_about_in_an_older_turn() {
    let (w, id) = asks_again_world("again-older");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![vec![Step::EchoMode], vec![Step::EchoMode]]);
    let mut a = reopen_sc(&w, &id, "ol", &sc);
    got(&mut a, &id, "Hi", 1);
    // The file now holds the change: the older step is found done, and the asking ends.
    std::fs::write(&file, "hello\n").unwrap();
    let out = hub(&mut a, event(&id, "t0-2-o-check", "click", Value::Null));
    assert!(answer(&out).get("error").is_none(), "{out:?}");
    until(&mut a, "the result", |a| !guard_clears(a, &id).is_empty());
    assert_eq!(
        guard_clears(&a, &id),
        [("t-write".to_string(), "done".to_string())]
    );
    a.shutdown();
}

#[test]
fn a_send_time_check_that_finds_the_change_done_ends_the_line_and_gives_the_mode_back() {
    let (w, id) = asks_again_world("again-proved");
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![vec![Step::EchoMode], vec![Step::EchoMode]]);
    let _ = file.clone();
    let mut a = reopen_sc(&w, &id, "pr", &sc);
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    std::fs::write(&file, "hello\n").unwrap();
    send(&mut a, &id, "Again");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    assert_eq!(
        guard_clears(&a, &id),
        [("t-write".to_string(), "done".to_string())]
    );
    assert_eq!(
        mode_lines(&a, &id).last().map(String::as_str),
        Some("acceptEdits")
    );
    assert!(
        !notice_text(&a, &id).is_some_and(|t| t.contains("may not have finished")),
        "{:?}",
        notice_text(&a, &id)
    );
    a.shutdown();
}

// ---------------------------------------------------------------------------------------------
// (#2117 slice 6) The backstop Stop: Claude starts a step Hideout asks about again without
// asking (the helper kept a rule, or ignored the Mode), and Hideout stops the reply.

const STOPPED_LINE: &str = "Claude started changing hello.txt again without asking, so Hideout \
                            stopped this reply. Press Show file to check it, then send a message \
                            to go on.";

/// A card for step `tool` writing `path`.
fn edit_card_for(tool: &str, path: &Path) -> Step {
    Step::Permission(json!({
    "toolCall": {"toolCallId": tool, "title": "Write hello.txt", "kind": "edit",
        "content": [{"type": "diff", "path": path.display().to_string(), "oldText": null,
                     "newText": "hello\n"}]},
    "options": [
        {"optionId": "a1", "name": "Allow", "kind": "allow_once"},
        {"optionId": "r1", "name": "Reject", "kind": "reject_once"}
    ]}))
}

fn lines_of_kind(a: &Service, id: &str, kind: &str) -> Vec<Value> {
    lines(a, id)
        .into_iter()
        .filter(|l| l["kind"] == kind)
        .collect()
}

fn turn_stop(a: &Service, id: &str, n: usize) -> Option<TurnEnd> {
    a.conversation(id)
        .and_then(|c| c.thread.turns.get(n))
        .and_then(|t| t.end.clone())
}

/// A conversation asked about again (hello.txt is neither), the user's Mode Accept edits, and
/// the engine playing `second` for the message after "Hi".
fn backstop_app(name: &str, second: impl Fn(&Path) -> Vec<Step>) -> (World, String, Service) {
    let (w, id) = asks_again_world(name);
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![vec![Step::EchoMode], second(&file)]);
    let mut a = reopen_sc(&w, &id, "bs", &sc);
    got(&mut a, &id, "Hi", 1);
    pick_mode(&mut a, &id, "Accept edits");
    (w, id, a)
}

#[test]
fn a_step_started_without_asking_stops_the_reply_and_reads_as_one_hideout_stopped() {
    let (w, id, mut a) = backstop_app("bs-core", |f| {
        vec![
            Step::EchoMode,
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            // A second one, in the same reply: the stop is once.
            tool_update(
                "t-new2",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    until(&mut a, "the checks", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.outcomes.contains_key("t-new") && c.outcomes.contains_key("t-new2"))
    });
    // Stopped as Stop does it: one stop line, one marker, ended as a close would end it.
    assert_eq!(
        turn_stop(&a, &id, 2),
        Some(TurnEnd::Stopped(INTERRUPTED.into()))
    );
    let marks = lines_of_kind(&a, &id, "unasked");
    assert_eq!(marks.len(), 1, "once for one reply");
    assert_eq!(marks[0]["tool"], "t-new");
    assert_eq!(lines_of_kind(&a, &id, "stop").len(), 1);
    // The line, attention and live; the step the §1 rows with a fresh check.
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t2-closed"), STOPPED_LINE);
    assert_eq!(find(&t, "t2-closed").unwrap()["props"]["tone"], "attention");
    assert_eq!(find(&t, "t2-closed").unwrap()["props"]["live"], true);
    clean(&text_of(&t, "t2-closed"));
    let mut ids = Vec::new();
    ids_of(&t, &mut ids);
    let line = ids
        .iter()
        .find(|i| i.starts_with("t2-") && i.ends_with("-o-line"))
        .expect("the step's line")
        .clone();
    let step = line.trim_end_matches("-o-line").to_string();
    // The fresh check: the file is as it was before (the fake agent wrote nothing), so the
    // change was not made. The words are the stop's, never a close's.
    assert_eq!(text_of(&t, &step), "Didn't happen: Changes to hello.txt");
    assert!(find(&t, &format!("{step}-o-show")).is_some());
    let said = text_of(&t, &line);
    assert_eq!(
        said,
        "Hideout stopped this reply before this change was made. hello.txt is as it was before."
    );
    clean(&said);
    // The guard stays: the earlier step is still asked about, nothing cleared by this stop.
    let c = a.conversation(&id).unwrap();
    assert!(hideout_workbench::outcome::guards(c)
        .iter()
        .any(|g| g.open.tool.id == "t-write"));
    // Only the new step's own is settled by its check; the older one is not touched.
    let cleared = guard_clears(&a, &id);
    assert!(cleared
        .iter()
        .all(|(t, why)| t != "t-write" && why == "not_done"));
    assert!(cleared.iter().any(|(t, _)| t == "t-new"));
    // The Mode is given back as after a Stop.
    assert_eq!(
        mode_lines(&a, &id).last().map(String::as_str),
        Some("acceptEdits")
    );
    assert_eq!(c.back, None);
    assert_eq!(
        a.store().get(&id).unwrap().user_mode.as_deref(),
        Some("acceptEdits")
    );
    // No card is waiting, and nothing is said about a close.
    assert!(!waiting(&a, &id));
    assert!(!t.to_string().contains(INTERRUPTED_WORDS));
    // A restart keeps the same page: the line, the rows, nothing run again.
    let page = text_of(&t, "t2-closed");
    let n = lines(&a, &id).len();
    drop(a);
    let mut a = app(&w, "bs2", &scenario(vec![vec![Step::EchoMode]]), None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    a.pump(Duration::from_millis(500));
    let t = tree(&a, &id);
    assert_eq!(text_of(&t, "t2-closed"), page);
    assert!(find(&t, &format!("{step}-o-show")).is_some());
    assert_eq!(text_of(&t, &step), "Didn't happen: Changes to hello.txt");
    assert_eq!(lines_of_kind(&a, &id, "unasked").len(), 1);
    assert_eq!(
        kinds(&lines(&a, &id)[n..]),
        Vec::<String>::new(),
        "reading it again writes nothing"
    );
    a.shutdown();
}

#[test]
fn the_next_message_after_a_stop_asks_first_and_tells_claude_the_stop_not_a_close() {
    let (w, id, mut a) = backstop_app("bs-next", |f| {
        vec![
            Step::EchoMode,
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    until(&mut a, "the check", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.outcomes.contains_key("t-new"))
    });
    drop(a);
    let sc = scenario(vec![vec![Step::EchoPrompt, Step::EchoMode]]);
    let mut a = app(&w, "bs3", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    send(&mut a, &id, "Go on");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 3));
    let said = reply(&a, &id, 3);
    assert!(said.contains("Hideout stopped your reply"), "{said}");
    assert!(!said.contains("Hideout closed"), "{said}");
    assert!(said.contains("mode: default"), "asks first again: {said}");
    a.shutdown();
}

#[test]
fn a_step_that_waits_for_its_card_is_not_stopped_in_either_order() {
    // The card follows the announcement (what a Manual reply does): the card asks again.
    let (_w, id, mut a) = backstop_app("bs-card", |f| {
        vec![
            tool_update("t-new", "Write hello.txt", "edit", "pending", diff_of(f)),
            edit_card_for("t-new", f),
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            Step::EchoMode,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    assert!(again_card(&a, &id).is_some(), "the card asks again");
    assert!(lines_of_kind(&a, &id, "unasked").is_empty());
    hub(&mut a, event(&id, "t2-1-o0", "click", Value::Null));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    assert_eq!(
        turn_stop(&a, &id, 2),
        Some(TurnEnd::Stopped("end_turn".into()))
    );
    assert!(lines_of_kind(&a, &id, "unasked").is_empty());
    assert!(find(&tree(&a, &id), "t2-closed").is_none());
    a.shutdown();

    // The step goes ahead first and its card comes after: the step began without asking, so
    // the reply is stopped, and the card that follows is answered no, never waiting.
    let (_w, id, mut a) = backstop_app("bs-late", |f| {
        vec![
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            edit_card_for("t-new", f),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    assert_eq!(lines_of_kind(&a, &id, "unasked").len(), 1);
    assert!(!waiting(&a, &id));
    assert_eq!(text_of(&tree(&a, &id), "t2-closed"), STOPPED_LINE);
    a.shutdown();
}

#[test]
fn a_step_announced_pending_that_goes_ahead_with_no_card_is_stopped_when_it_does() {
    let (_w, id, mut a) = backstop_app("bs-pending", |f| {
        vec![
            tool_update("t-new", "Write hello.txt", "edit", "pending", diff_of(f)),
            chunk("working"),
            tool_update("t-new", "Write hello.txt", "edit", "completed", json!({})),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    assert_eq!(lines_of_kind(&a, &id, "unasked").len(), 1);
    assert_eq!(text_of(&tree(&a, &id), "t2-closed"), STOPPED_LINE);
    a.shutdown();
}

#[test]
fn a_read_another_file_or_a_card_answered_in_this_reply_is_never_stopped() {
    let (w, id, mut a) = backstop_app("bs-ctl", |f| {
        let other = f.with_file_name("other.txt");
        vec![
            tool_update(
                "t-read",
                "Read hello.txt",
                "read",
                "in_progress",
                json!({"locations": [{"path": f.display().to_string()}]}),
            ),
            tool_update(
                "t-other",
                "Write other.txt",
                "edit",
                "in_progress",
                diff_of(&other),
            ),
            chunk("done"),
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    assert_eq!(
        turn_stop(&a, &id, 2),
        Some(TurnEnd::Stopped("end_turn".into()))
    );
    assert!(lines_of_kind(&a, &id, "unasked").is_empty());
    assert!(lines_of_kind(&a, &id, "stop").is_empty());
    a.shutdown();

    // A card for the file, answered in this reply, then the step: the user decided.
    let file = w.den.join("hello.txt");
    let _ = file;
    let (_w, id, mut a) = backstop_app("bs-ans", |f| {
        vec![
            edit_card_for("t-a", f),
            tool_update("t-b", "Write hello.txt", "edit", "in_progress", diff_of(f)),
            chunk("done"),
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    hub(&mut a, event(&id, "t2-0-o0", "click", Value::Null));
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    assert_eq!(
        turn_stop(&a, &id, 2),
        Some(TurnEnd::Stopped("end_turn".into()))
    );
    assert!(lines_of_kind(&a, &id, "unasked").is_empty());
    a.shutdown();
}

#[test]
fn an_update_replayed_while_loading_the_history_is_never_a_step_started_without_asking() {
    let (w, id) = asks_again_world("bs-replay");
    let file = w.den.join("hello.txt");
    let mut sc = scenario(vec![vec![Step::EchoMode], vec![Step::EchoMode]]);
    sc.resume_only_error = Some(RpcError {
        code: -32603,
        message: "no resume here".into(),
    });
    sc.replay = vec![
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t-replayed",
        "title": "Write hello.txt", "kind": "edit", "status": "in_progress",
        "content": [{"type": "diff", "path": file.display().to_string(), "oldText": null,
                     "newText": "hello\n"}]}),
    ];
    let mut a = reopen_sc(&w, &id, "rp", &sc);
    got(&mut a, &id, "Hi", 1);
    assert_eq!(
        turn_stop(&a, &id, 1),
        Some(TurnEnd::Stopped("end_turn".into()))
    );
    assert!(lines_of_kind(&a, &id, "unasked").is_empty());
    assert!(lines_of_kind(&a, &id, "stop").is_empty());
    a.shutdown();
}

// (slice 6, review) What must not stop a reply, what must, and what a stop leaves behind.

#[test]
fn a_step_refused_before_it_was_asked_is_not_a_step_started_without_asking() {
    // Claude Code checks an edit (the file was not read, the text is not there) before it asks:
    // pending, then failed, with no card and nothing changed.
    let (_w, id, mut a) = backstop_app("bs-failed", |f| {
        vec![
            tool_update("t-new", "Write hello.txt", "edit", "pending", diff_of(f)),
            tool_update("t-new", "Write hello.txt", "edit", "failed", json!({})),
            chunk("sorry"),
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 2));
    assert_eq!(
        turn_stop(&a, &id, 2),
        Some(TurnEnd::Stopped("end_turn".into()))
    );
    assert!(lines_of_kind(&a, &id, "unasked").is_empty());
    a.shutdown();
}

#[test]
fn a_step_whose_first_word_is_that_it_is_done_still_stops_the_reply() {
    let (_w, id, mut a) = backstop_app("bs-first-done", |f| {
        vec![
            tool_update("t-new", "Write hello.txt", "edit", "completed", diff_of(f)),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    assert_eq!(lines_of_kind(&a, &id, "unasked").len(), 1);
    a.shutdown();
    // Announced pending with no file, then done carrying it.
    let (_w, id, mut a) = backstop_app("bs-late-diff", |f| {
        vec![
            tool_update("t-new", "Write", "edit", "pending", json!({})),
            tool_update("t-new", "Write hello.txt", "edit", "completed", diff_of(f)),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    assert_eq!(lines_of_kind(&a, &id, "unasked").len(), 1);
    a.shutdown();
}

#[test]
fn a_stop_the_user_pressed_first_is_not_taken_over_by_the_backstop() {
    let (_w, id, mut a) = backstop_app("bs-userstop", |f| {
        let other = f.with_file_name("other.txt");
        vec![
            edit_card_for("t-x", &other),
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the card", |a| waiting(a, &id));
    hub(&mut a, event(&id, "wb-stop", "click", Value::Null));
    until(&mut a, "the end", |a| turn_ended(a, &id, 2));
    assert!(lines_of_kind(&a, &id, "unasked").is_empty());
    assert_eq!(lines_of_kind(&a, &id, "stop").len(), 1);
    assert_eq!(
        turn_stop(&a, &id, 2),
        Some(TurnEnd::Stopped("cancelled".into()))
    );
    a.shutdown();
}

#[test]
fn a_reply_that_ends_another_way_after_the_stop_still_leaves_the_same_trace() {
    let (_w, id, mut a) = backstop_app("bs-crash", |f| {
        vec![
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            // The engine answers the prompt its own way, not as cancelled.
            Step::Stop("end_turn".into()),
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the end", |a| turn_ended(a, &id, 2));
    let all = kinds(&lines(&a, &id));
    assert_eq!(
        turn_stop(&a, &id, 2),
        Some(TurnEnd::Stopped(INTERRUPTED.into())),
        "{all:?}"
    );
    assert_eq!(lines_of_kind(&a, &id, "unasked").len(), 1);
    assert_eq!(text_of(&tree(&a, &id), "t2-closed"), STOPPED_LINE);
    until(&mut a, "the check", |a| {
        a.conversation(&id)
            .is_some_and(|c| c.outcomes.contains_key("t-new"))
    });
    a.shutdown();
}

#[test]
fn a_guard_stops_a_reply_once_the_next_one_is_asked_not_stopped_and_an_old_line_folds() {
    let (w, id, mut a) = backstop_app("bs-once", |f| {
        vec![
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            tool_update(
                "t-new2",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    let mark = &lines_of_kind(&a, &id, "unasked")[0];
    assert_eq!(mark["guards"], json!(["t-write"]));
    drop(a);
    // Reopened: the same file again in another reply. Manual, and not stopped again.
    let file = w.den.join("hello.txt");
    let sc = scenario(vec![vec![
        Step::EchoMode,
        tool_update(
            "t-n3",
            "Write hello.txt",
            "edit",
            "in_progress",
            diff_of(&file),
        ),
        chunk("done"),
    ]]);
    let mut a = app(&w, "bs-once2", &sc, None);
    hub(
        &mut a,
        call("ui.child.open", json!({"panel": format!("{PANEL}.{id}")})),
    );
    a.pump(Duration::from_millis(500));
    send(&mut a, &id, "Once more");
    until(&mut a, "the reply", |a| turn_ended(a, &id, 3));
    assert_eq!(
        turn_stop(&a, &id, 3),
        Some(TurnEnd::Stopped("end_turn".into()))
    );
    assert_eq!(lines_of_kind(&a, &id, "unasked").len(), 1);
    assert!(reply(&a, &id, 3).contains("mode: default"), "still Manual");
    a.shutdown();
    // A line from before the field folds, and stops nothing it did not name.
    let mut c =
        hideout_workbench::conversation::Conversation::new(w.den.clone(), "Claude", "default");
    hideout_workbench::transcript::fold(
        &mut c,
        &[json!({"dir": "out", "kind": "unasked", "tool": "t-old"})],
    );
    assert!(c.unasked.contains("t-old"));
    assert!(c.stopped_guards.is_empty());
}

#[test]
fn a_read_in_a_stopped_reply_says_stopped_with_it_and_the_card_after_a_stop_does_not_say_closed() {
    let (_w, id, mut a) = backstop_app("bs-words", |f| {
        vec![
            tool_update(
                "t-read",
                "Read a.txt",
                "read",
                "in_progress",
                json!({"locations": [{"path": f.display().to_string()}]}),
            ),
            tool_update(
                "t-new",
                "Write hello.txt",
                "edit",
                "in_progress",
                diff_of(f),
            ),
            Step::Stall,
        ]
    });
    send(&mut a, &id, "Again");
    until(&mut a, "the stop", |a| turn_ended(a, &id, 2));
    let t = tree(&a, &id);
    let mut all = Vec::new();
    walk(&t, &mut all);
    let texts: Vec<String> = all
        .iter()
        .filter_map(|n| {
            n["props"]["text"]
                .as_str()
                .or_else(|| n["props"]["label"].as_str())
                .map(str::to_string)
        })
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t == "Stopped with this reply: Read a.txt"),
        "{texts:?}"
    );
    assert!(!texts
        .iter()
        .any(|t| t.starts_with("Stopped when Hideout closed")));
    // The next message: the card that asks again names the stop, not a close.
    drop(a);
}
